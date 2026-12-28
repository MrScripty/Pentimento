//! Changes of the whole surface.
//!
//! An operation reads one surface and returns another, so it can run on a thread of
//! its own while the old surface stays on screen. [`crate::SculptingPipeline`]
//! installs the result as one undo step.

mod decimate;
mod deviation;
mod filter;
pub(crate) mod flow;
#[cfg(feature = "bevy")]
mod height;
mod nearest;
mod remesh;
mod subdivide;
mod symmetrize;

#[cfg(feature = "bevy")]
pub use height::bake_height;

use crate::chunking::{ChunkedMesh, SurfaceMesh};
use crate::levels::LevelChange;
use crate::normals::face_shares;
use crate::safety::validate_sculpt_surface;
use crate::trimesh::{NONE, TriMesh};
use crate::types::ChunkConfig;
use glam::{DVec3, Vec3};
use rayon::prelude::*;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

/// Tells a running operation that nobody wants its result any more.
#[derive(Debug, Clone, Default)]
pub struct Cancel(Arc<AtomicBool>);

impl Cancel {
    /// Share a cancellation signal with the host application.
    pub fn from_signal(signal: Arc<AtomicBool>) -> Self {
        Self(signal)
    }
    pub fn cancel(&self) {
        self.0.store(true, Ordering::Relaxed);
    }

    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }

    pub(crate) fn check(&self) -> Result<(), OperationError> {
        match self.is_cancelled() {
            true => Err(OperationError::Cancelled),
            false => Ok(()),
        }
    }
}

/// Three numbered corners per triangle. The last u32 is the missing-edge sentinel.
pub const MOST_FACES: usize = u32::MAX as usize / 3;

/// Memory for each face of a new surface while it is made: the working arrays, the
/// surface itself and its picture on the way to the graphics card.
pub(crate) const FACE_BYTES: u64 = 450;

/// Refuse to make a surface that is too large for the memory that is free.
pub fn room_for(faces: Option<usize>) -> Result<(), OperationError> {
    let faces = faces.filter(|faces| *faces <= MOST_FACES);
    let faces = faces.ok_or(OperationError::TooLarge)?;
    let needed = faces as u64 * FACE_BYTES;
    #[cfg(test)]
    if let Some(free) = FREE.get().filter(|free| needed > *free) {
        let shortage = painting::memory::Shortage { needed, free };
        return Err(OperationError::Memory(shortage));
    }
    painting::memory::room_for(needed).map_err(OperationError::Memory)
}

#[cfg(test)]
thread_local! {
    /// Stands for the free memory of a small computer.
    pub(crate) static FREE: std::cell::Cell<Option<u64>> = const { std::cell::Cell::new(None) };
}

/// Faces of a new surface for which there is room now, if the system tells.
pub fn most_faces() -> usize {
    let room = painting::memory::room().map(|bytes| (bytes / FACE_BYTES) as usize);
    room.map_or(MOST_FACES, |faces| faces.min(MOST_FACES))
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum MaskOperation {
    Clear,
    Fill,
    Invert,
    Blur,
    Sharpen,
    Grow,
    Shrink,
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Filter {
    /// Even out bumps.
    Smooth,
    /// Strengthen what Smooth would remove.
    Sharpen,
    /// Swell along the normals.
    Inflate,
    /// Even out the triangles without changing the shape.
    Relax,
    /// Add fine random relief.
    Noise,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Operation {
    Mask(MaskOperation),
    /// Split every triangle in four and round the result.
    Subdivide,
    /// Rebuild the surface from about this many even triangles.
    Remesh {
        faces: usize,
    },
    /// Keep this share of the faces.
    Decimate {
        ratio: f32,
    },
    /// Copy one side of an object axis (0 to 2) over the other.
    Symmetrize {
        axis: usize,
        positive: bool,
    },
    /// Filter with an amount from 0 to 1.
    Filter {
        filter: Filter,
        amount: f32,
    },
    /// Add, remove or choose detail levels. See [`crate::levels`].
    Level(LevelChange),
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum OperationError {
    #[error(
        "The result would have more than {} million faces, which is the most that can be numbered.",
        MOST_FACES / 1_000_000
    )]
    TooLarge,
    #[error("{0}")]
    Memory(painting::memory::Shortage),
    #[error("Nothing of the surface would be left.")]
    Empty,
    #[error("The object has no such level.")]
    NoLevel,
    #[error(
        "Finer detail needs the highest level. Show it first, or bake with the detail as it is."
    )]
    NotHighest,
    #[error("The surface could not be rebuilt: {0}.")]
    Invalid(String),
    #[error("The operation was stopped.")]
    Cancelled,
}

impl Operation {
    /// Whether the operation keeps the vertices and triangles as they are.
    pub fn keeps_topology(&self) -> bool {
        matches!(self, Self::Mask(_) | Self::Filter { .. })
    }

    /// Whether the operation works with the detail levels of a surface. The others
    /// build a surface of their own, which has no levels.
    pub fn keeps_levels(&self) -> bool {
        self.keeps_topology() || matches!(self, Self::Level(_))
    }

    /// Perform the operation on a copy of the surface.
    pub fn apply(&self, mesh: &ChunkedMesh) -> Result<ChunkedMesh, OperationError> {
        self.apply_with_cancel(mesh, &Cancel::default())
    }
    /// Expensive rebuilds check the shared cancellation signal between passes.
    pub fn apply_with_cancel(
        &self,
        mesh: &ChunkedMesh,
        cancel: &Cancel,
    ) -> Result<ChunkedMesh, OperationError> {
        cancel.check()?;
        let surface = match *self {
            Self::Mask(operation) => return Ok(filter::mask(mesh, operation)),
            Self::Filter { filter, amount } => return Ok(filter::filter(mesh, filter, amount)),
            Self::Subdivide => subdivide::subdivide(mesh)?,
            Self::Remesh { faces } => remesh::remesh(mesh, faces, cancel)?,
            Self::Decimate { ratio } => decimate::decimate(mesh, ratio)?,
            Self::Level(change) => return crate::levels::change(mesh, change),
            Self::Symmetrize { axis, positive } => symmetrize::symmetrize(mesh, axis, positive)?,
        };
        if surface.triangles.is_empty() {
            return Err(OperationError::Empty);
        }
        cancel.check()?;
        let (mut result, _) = rebuild(surface, &mesh.config)?;
        result.uv_layout = mesh.uv_layout;
        Ok(result)
    }
}

/// Divide a new surface into chunks and check it. Also tells, by chunk in ID order,
/// which vertex of the surface each vertex is.
pub(crate) fn rebuild(
    surface: SurfaceMesh,
    previous: &ChunkConfig,
) -> Result<(ChunkedMesh, Vec<Vec<u32>>), OperationError> {
    let invalid = |e: String| OperationError::Invalid(e);
    // Keep the chunk size unless the surface grew or shrank a lot.
    let mut config = ChunkConfig::for_faces(surface.triangles.len());
    if config.max_faces.abs_diff(previous.max_faces) * 4 < previous.max_faces {
        config = previous.clone();
    }
    let (mesh, places) = surface
        .into_placed_chunks(config)
        .map_err(|e| invalid(e.to_string()))?;
    validate_sculpt_surface(&mesh).map_err(|e| invalid(e.to_string()))?;
    Ok((mesh, places))
}

impl SurfaceMesh {
    /// The surface with its adjacency, as one mesh.
    fn connected(self) -> Result<TriMesh, OperationError> {
        let mut mesh = TriMesh::new(self.positions, self.normals, self.triangles, self.uvs)
            .map_err(|e| OperationError::Invalid(e.to_string()))?;
        mesh.mask = self.mask;
        mesh.diagonals = self.diagonals;
        for (flags, hard) in mesh.flags.iter_mut().zip(self.hard) {
            flags.set(crate::trimesh::VertexFlags::HARD, hard);
        }
        Ok(mesh)
    }

    /// Give every fan of triangles a vertex of its own, where parts of the surface
    /// touch in one point only.
    fn separate_fans(self) -> Result<Self, OperationError> {
        let mut mesh = self.connected()?;
        let mut reached = vec![false; mesh.triangles.len() * 3];
        for vertex in 0..mesh.vertex_count() as u32 {
            mesh.for_each_outgoing(vertex, |edge| reached[edge as usize] = true);
        }
        for edge in 0..reached.len() as u32 {
            if reached[edge as usize] {
                continue;
            }
            let (old, new) = (mesh.origin(edge) as usize, mesh.vertex_count() as u32);
            mesh.positions.push(mesh.positions[old]);
            mesh.normals.push(mesh.normals[old]);
            mesh.flags.push(mesh.flags[old]);
            if !mesh.mask.is_empty() {
                mesh.mask.push(mesh.mask[old]);
            }
            mesh.outgoing.push(edge);
            let mut fan = Vec::new();
            mesh.for_each_outgoing(new, |edge| fan.push(edge));
            for edge in fan {
                reached[edge as usize] = true;
                mesh.triangles[edge as usize / 3][edge as usize % 3] = new;
            }
        }
        Ok(Self {
            hard: match mesh.has_hard() {
                true => (0..mesh.vertex_count() as u32)
                    .map(|v| mesh.is_hard(v))
                    .collect(),
                false => Vec::new(),
            },
            positions: mesh.positions,
            normals: mesh.normals,
            mask: mesh.mask,
            triangles: mesh.triangles,
            uvs: mesh.uvs,
            diagonals: mesh.diagonals,
        })
    }

    /// Compute all normals from the triangles. A vertex between flat faces gets
    /// the normal it had.
    fn refresh_normals(&mut self) {
        let mut starts = vec![0u32; self.positions.len() + 1];
        for &vertex in self.triangles.as_flattened() {
            starts[vertex as usize + 1] += 1;
        }
        for i in 1..starts.len() {
            starts[i] += starts[i - 1];
        }
        let mut fill = starts.clone();
        let mut corners = vec![NONE; self.triangles.len() * 3];
        for (corner, &vertex) in self.triangles.as_flattened().iter().enumerate() {
            corners[fill[vertex as usize] as usize] = corner as u32;
            fill[vertex as usize] += 1;
        }
        let shares: Vec<[Vec3; 3]> = self
            .triangles
            .par_iter()
            .map(|triangle| face_shares(triangle.map(|v| self.positions[v as usize])))
            .collect();
        self.normals = self
            .normals
            .par_iter()
            .enumerate()
            .map(|(vertex, old)| {
                let around = starts[vertex] as usize..starts[vertex + 1] as usize;
                let sum: DVec3 = corners[around]
                    .iter()
                    .map(|&corner| shares[corner as usize / 3][corner as usize % 3].as_dvec3())
                    .sum();
                sum.try_normalize().map_or(*old, |normal| normal.as_vec3())
            })
            .collect();
    }
}

#[cfg(all(test, feature = "bevy"))]
mod tests;
