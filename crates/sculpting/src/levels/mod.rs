//! Detail levels of a sculpt.
//!
//! Every level has four times the faces of the one below it. A level is kept as the
//! difference from the smooth subdivision of the level below, measured in a frame on
//! that smooth surface. Large shapes can therefore change on a low level, and the
//! fine detail above moves and turns with them.
//!
//! The chunks of a [`ChunkedMesh`] always show one level, on which the strokes work
//! as on any other surface. The stack takes their changes in when the level changes.

mod data;
mod relief;
mod step;
#[cfg(all(test, feature = "bevy"))]
mod tests;
mod topology;

pub use data::LevelData;
pub use relief::{Relief, relief};
pub(crate) use step::Step;
pub(crate) use topology::{Topology, refine_diagonals, refine_uvs};

use crate::chunking::{ChunkedMesh, SurfaceMesh};
use crate::operations::{OperationError, rebuild, room_for};
use crate::trimesh::TriMesh;
use glam::{Vec2, Vec3};
use rayon::prelude::*;
use std::sync::Arc;

/// A change of the detail levels. Levels count from 0, the lowest.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum LevelChange {
    /// Show another level.
    Go(usize),
    /// Subdivide the highest level into a new one, and show that.
    Add,
    /// Remove the levels above the shown one.
    DeleteHigher,
    /// Remove the levels below the shown one.
    DeleteLower,
}

/// What stays the same however the lowest level is sculpted.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Base {
    mesh: Topology,
    /// Texture coordinates by corner, or empty.
    uvs: Vec<[Vec2; 3]>,
    /// The edge inside a four-sided face by triangle, or empty.
    diagonals: Vec<u8>,
    /// Vertices whose faces are shaded separately, or empty. Subdividing rounds them,
    /// so the levels above have none.
    hard: Vec<bool>,
    /// Shown where all faces around a vertex are flat.
    normals: Vec<Vec3>,
}

/// The shapes of all levels, apart from changes to the shown one since it was chosen.
///
/// Vertices have the numbers described in `topology.rs`, which do not depend on the
/// chunks. Clones share all arrays that stay the same.
#[derive(Debug, Clone)]
pub(crate) struct Levels {
    base: Arc<Base>,
    /// Positions of the lowest level.
    cage: Arc<Vec<Vec3>>,
    /// What each higher level adds. Empty for a level that adds nothing.
    details: Vec<Arc<Vec<Vec3>>>,
    /// The mask of every level when it was last known. A higher level is brought up to
    /// date when it is shown. Empty where nothing is masked.
    masks: Vec<Arc<Vec<f32>>>,
    current: usize,
    /// By chunk in ID order, the number of each of its vertices.
    places: Arc<Vec<Vec<u32>>>,
}

/// Whether two shared arrays are equal, without reading them if they are the same.
fn same<T: PartialEq>(a: &Arc<T>, b: &Arc<T>) -> bool {
    Arc::ptr_eq(a, b) || a == b
}

/// Perform a change on a copy of the surface.
pub(crate) fn change(
    mesh: &ChunkedMesh,
    change: LevelChange,
) -> Result<ChunkedMesh, OperationError> {
    let levels = mesh.levels.as_deref();
    match change {
        LevelChange::Go(level) if level >= mesh.level_count() => Err(OperationError::NoLevel),
        LevelChange::Go(level) if level == mesh.level() => Ok(mesh.clone()),
        LevelChange::Go(level) => levels.ok_or(OperationError::NoLevel)?.go(mesh, level),
        LevelChange::Add => add(mesh, true),
        LevelChange::DeleteHigher => {
            let mut levels = levels.ok_or(OperationError::NoLevel)?.clone();
            levels.details.truncate(levels.current);
            levels.masks.truncate(levels.current + 1);
            Ok(with_levels(mesh, levels))
        }
        LevelChange::DeleteLower => {
            let levels = levels.ok_or(OperationError::NoLevel)?.without_lower(mesh)?;
            Ok(with_levels(mesh, levels))
        }
    }
}

/// The same surface with other levels, or without any if one is left.
fn with_levels(mesh: &ChunkedMesh, levels: Levels) -> ChunkedMesh {
    ChunkedMesh {
        levels: (!levels.details.is_empty()).then(|| Arc::new(levels)),
        ..mesh.clone()
    }
}

/// Subdivide the highest level into a new one that has exactly the same shape, not a
/// rounded one, and is lit in the same way until its vertices move.
#[cfg(feature = "bevy")]
pub(crate) fn add_flat(mesh: &ChunkedMesh) -> Result<ChunkedMesh, OperationError> {
    let normals = match &mesh.levels {
        Some(levels) => levels.gather(mesh, Vec3::Y, |chunk, vertex| chunk.normals[vertex]),
        None => mesh.surface().normals,
    };
    let mut fine = add(mesh, false)?;
    let levels = fine.levels.clone().ok_or(OperationError::NoLevel)?;
    let step = levels
        .steps(levels.current)
        .pop()
        .ok_or(OperationError::NoLevel)?;
    let normals = spread_normals(&step, &normals);
    let chunks: Vec<_> = fine.chunks.values_mut().zip(&*levels.places).collect();
    chunks.into_par_iter().for_each(|(chunk, places)| {
        chunk.mesh.normals = places.iter().map(|at| normals[*at as usize]).collect();
        chunk.mark_moved();
    });
    Ok(fine)
}

/// Normals of the next level that light it like this one.
pub(crate) fn spread_normals(step: &Step, normals: &[Vec3]) -> Vec<Vec3> {
    step.spread(normals, |a, b, _| {
        let (a, b) = (normals[a as usize], normals[b as usize]);
        (a + b).normalize_or(a)
    })
}

/// `rounded` is what subdividing usually does. Otherwise the shape stays, and masks do
/// not matter.
fn add(mesh: &ChunkedMesh, rounded: bool) -> Result<ChunkedMesh, OperationError> {
    let above = 2 * (mesh.level_count() - mesh.level()) as u32;
    room_for(
        1usize
            .checked_shl(above)
            .and_then(|scale| mesh.total_face_count().checked_mul(scale)),
    )?;
    let (mut levels, shape) = match &mesh.levels {
        Some(levels) => ((**levels).clone(), levels.gather_shape(mesh)?),
        None => Levels::starting_with(mesh)?,
    };
    let top = levels.details.len();
    let mut steps = levels.steps(top + 1);
    let shape = levels.keep(&steps, shape, mesh);
    let shape = levels.climb(&steps, shape, top);
    let step = steps.pop().expect("one for the new level");
    let mask = &levels.masks[top];
    let fine = step.spread_mask(mask);
    let detail = match (rounded, mask.is_empty()) {
        (true, true) => Vec::new(),
        // Masked places keep their shape.
        (true, false) => step.record(&step.round(&shape), &step.round_masked(&shape, mask)),
        (false, _) => {
            let whole = vec![1.0; shape.len()];
            step.record(&step.round(&shape), &step.round_masked(&shape, &whole))
        }
    };
    let shape = step.restore(step.round(&shape), &detail);
    levels.details.push(Arc::new(detail));
    levels.masks.push(Arc::new(fine));
    levels.show(step.refine(), shape, top + 1, mesh)
}

impl Levels {
    /// Make a surface the only level.
    fn starting_with(mesh: &ChunkedMesh) -> Result<(Self, Vec<Vec3>), OperationError> {
        let places = mesh.numbering().numbers;
        let surface = mesh.surface();
        let topology = Topology::of(surface.positions.len(), surface.triangles)
            .map_err(|e| OperationError::Invalid(e.to_string()))?;
        let levels = Self {
            base: Arc::new(Base {
                mesh: topology,
                uvs: surface.uvs,
                diagonals: surface.diagonals,
                hard: surface.hard,
                normals: surface.normals,
            }),
            cage: Arc::new(surface.positions.clone()),
            details: Vec::new(),
            masks: vec![Arc::new(surface.mask)],
            current: 0,
            places: Arc::new(places),
        };
        Ok((levels, surface.positions))
    }

    fn faces(&self, level: usize) -> usize {
        self.base.mesh.triangles.len() << (2 * level)
    }

    /// The lowest levels, each ready to be subdivided.
    fn steps(&self, count: usize) -> Vec<Step> {
        let mut steps: Vec<Step> = Vec::with_capacity(count);
        for _ in 0..count {
            let mesh = match steps.last() {
                Some(step) => step.refine(),
                None => self.base.mesh.clone(),
            };
            steps.push(Step::new(mesh));
        }
        steps
    }

    /// Connectivity of a level, given the steps up to it at least.
    fn topology(&self, steps: &mut Vec<Step>, level: usize) -> Topology {
        if level < steps.len() {
            return steps.swap_remove(level).mesh;
        }
        match steps.last() {
            Some(step) => step.refine(),
            None => self.base.mesh.clone(),
        }
    }

    /// One value for every vertex of the shown level.
    fn gather<T: Copy>(
        &self,
        mesh: &ChunkedMesh,
        blank: T,
        value: impl Fn(&TriMesh, usize) -> T,
    ) -> Vec<T> {
        let last = self.places.par_iter().flat_map_iter(|places| places).max();
        let mut values = vec![blank; last.map_or(0, |last| *last as usize + 1)];
        for (chunk, places) in mesh.chunks.values().zip(&*self.places) {
            for (vertex, &place) in places.iter().enumerate() {
                values[place as usize] = value(&chunk.mesh, vertex);
            }
        }
        values
    }

    /// Positions of the shown level, if the chunks still belong to it.
    fn gather_shape(&self, mesh: &ChunkedMesh) -> Result<Vec<Vec3>, OperationError> {
        let sizes = self.places.iter().map(Vec::len);
        let fits = mesh.total_face_count() == self.faces(self.current)
            && mesh.chunks.values().map(|c| c.vertex_count()).eq(sizes);
        if !fits {
            let reason = "its triangles no longer belong to its levels";
            return Err(OperationError::Invalid(reason.into()));
        }
        Ok(self.gather(mesh, Vec3::ZERO, |chunk, vertex| chunk.positions[vertex]))
    }

    /// The kept shapes of the levels up to one of them.
    fn shapes(&self, steps: &[Step], level: usize) -> Vec<Vec<Vec3>> {
        let mut shapes = vec![(*self.cage).clone()];
        for (step, detail) in steps.iter().zip(&self.details).take(level) {
            let smooth = step.round(shapes.last().expect("starts with the cage"));
            shapes.push(step.restore(smooth, detail));
        }
        shapes
    }

    /// Take in what the strokes did to the shown level: its mask and its `shape`.
    /// Returns the shape as it is kept, the same but for rounding.
    ///
    /// The levels below take as much of the change as they can express. The rest
    /// becomes detail, and the levels above follow when they are shown.
    fn keep(&mut self, steps: &[Step], shape: Vec<Vec3>, mesh: &ChunkedMesh) -> Vec<Vec3> {
        self.keep_mask(steps, mesh);
        let level = self.current;
        let mut old = self.shapes(steps, level);
        if old[level] == shape {
            return shape;
        }
        if level == 0 {
            self.cage = Arc::new(shape.clone());
            return shape;
        }
        let mut change: Vec<Vec3> = (shape.par_iter().zip(&old[level]))
            .map(|(new, old)| *new - *old)
            .collect();
        old[level] = shape;
        for (step, below) in steps[..level].iter().zip(&mut old).rev() {
            change = step.fit(&change);
            (below.par_iter_mut().zip(&change)).for_each(|(at, change)| *at += *change);
        }
        let mut wanted = old.into_iter();
        let mut kept = wanted.next().expect("the lowest level");
        self.cage = Arc::new(kept.clone());
        for ((step, detail), wanted) in steps.iter().zip(&mut self.details).zip(wanted) {
            let smooth = step.round(&kept);
            let offsets = step.record(&smooth, &wanted);
            kept = step.restore(smooth, &offsets);
            *detail = Arc::new(offsets);
        }
        kept
    }

    fn keep_mask(&mut self, steps: &[Step], mesh: &ChunkedMesh) {
        let mask = match mesh.is_masked() {
            true => self.gather(mesh, 0.0, |chunk, vertex| chunk.mask(vertex as u32)),
            false => Vec::new(),
        };
        if *self.masks[self.current] == mask {
            return;
        }
        for (step, below) in steps[..self.current].iter().zip(&mut self.masks) {
            // Subdividing keeps the numbers, so a level begins with those below it.
            let part = mask.get(..step.mesh.vertices).unwrap_or(&[]);
            let masked = part.iter().any(|mask| *mask != 0.0);
            *below = Arc::new(if masked { part.to_vec() } else { Vec::new() });
        }
        self.masks[self.current] = Arc::new(mask);
    }

    /// Go up from the shape of the shown level to that of another one.
    fn climb(&mut self, steps: &[Step], mut shape: Vec<Vec3>, level: usize) -> Vec<Vec3> {
        for (below, step) in steps.iter().enumerate().take(level).skip(self.current) {
            shape = step.restore(step.round(&shape), &self.details[below]);
            if let Some(mask) = renewed_mask(step, &self.masks[below], &self.masks[below + 1]) {
                self.masks[below + 1] = Arc::new(mask);
            }
        }
        shape
    }

    fn go(&self, mesh: &ChunkedMesh, level: usize) -> Result<ChunkedMesh, OperationError> {
        room_for(Some(self.faces(self.current.max(level))))?;
        let mut levels = self.clone();
        let mut steps = self.steps(self.current.max(level));
        let kept = levels.keep(&steps, self.gather_shape(mesh)?, mesh);
        let shape = match level < self.current {
            true => levels.shapes(&steps, level).pop().expect("a shape"),
            false => levels.climb(&steps, kept, level),
        };
        let topology = levels.topology(&mut steps, level);
        drop(steps);
        levels.show(topology, shape, level, mesh)
    }

    /// Divide a level into chunks and make it the shown one.
    fn show(
        mut self,
        topology: Topology,
        shape: Vec<Vec3>,
        level: usize,
        before: &ChunkedMesh,
    ) -> Result<ChunkedMesh, OperationError> {
        let known = &self.base.normals;
        let surface = SurfaceMesh {
            normals: topology.normals(&shape, |vertex| {
                known.get(vertex).copied().unwrap_or(Vec3::Y)
            }),
            hard: match level {
                0 => self.base.hard.clone(),
                _ => Vec::new(),
            },
            mask: (*self.masks[level]).clone(),
            uvs: self.uvs(level),
            diagonals: self.diagonals(level),
            triangles: topology.triangles,
            positions: shape,
        };
        let (mut mesh, places) = rebuild(surface, &before.config)?;
        self.current = level;
        self.places = Arc::new(places);
        mesh.uv_layout = before.uv_layout;
        mesh.levels = Some(Arc::new(self));
        Ok(mesh)
    }

    fn uvs(&self, level: usize) -> Vec<[Vec2; 3]> {
        (0..level).fold(self.base.uvs.clone(), |uvs, _| refine_uvs(&uvs))
    }

    fn diagonals(&self, level: usize) -> Vec<u8> {
        let base = self.base.diagonals.clone();
        (0..level).fold(base, |diagonals, _| refine_diagonals(&diagonals))
    }

    fn without_lower(&self, mesh: &ChunkedMesh) -> Result<Self, OperationError> {
        room_for(Some(mesh.total_face_count()))?;
        let cage = self.gather_shape(mesh)?;
        let mut steps = self.steps(self.current);
        Ok(Self {
            base: Arc::new(Base {
                mesh: self.topology(&mut steps, self.current),
                uvs: self.uvs(self.current),
                diagonals: self.diagonals(self.current),
                hard: match self.current {
                    0 => self.base.hard.clone(),
                    _ => Vec::new(),
                },
                normals: self.gather(mesh, Vec3::Y, |chunk, vertex| chunk.normals[vertex]),
            }),
            cage: Arc::new(cage),
            details: self.details[self.current..].to_vec(),
            masks: self.masks[self.current..].to_vec(),
            current: 0,
            places: self.places.clone(),
        })
    }

    pub fn same_state(&self, other: &Self) -> bool {
        self.current == other.current
            && self.details.len() == other.details.len()
            && same(&self.base, &other.base)
            && same(&self.cage, &other.cage)
            && same(&self.places, &other.places)
            && self
                .details
                .iter()
                .zip(&other.details)
                .all(|(a, b)| same(a, b))
            && self.masks.iter().zip(&other.masks).all(|(a, b)| same(a, b))
    }

    /// Address and size of every array.
    fn arrays(&self) -> Vec<(usize, usize)> {
        fn array<T>(values: &Arc<Vec<T>>) -> (usize, usize) {
            let bytes = values.capacity() * size_of::<T>();
            (Arc::as_ptr(values) as usize, bytes)
        }
        let Base {
            mesh,
            uvs,
            diagonals,
            hard,
            normals,
        } = &*self.base;
        let triangles = mesh.triangles.capacity() + mesh.twins.capacity();
        let base = triangles * size_of::<[u32; 3]>()
            + mesh.starts.capacity() * size_of::<u32>()
            + uvs.capacity() * size_of::<[Vec2; 3]>()
            + diagonals.capacity()
            + hard.capacity()
            + normals.capacity() * size_of::<Vec3>();
        let places = self.places.iter().map(|places| places.capacity());
        let places = places.sum::<usize>() * size_of::<u32>();
        let mut arrays = vec![
            (Arc::as_ptr(&self.base) as usize, base),
            (Arc::as_ptr(&self.places) as usize, places),
            array(&self.cage),
        ];
        arrays.extend(self.details.iter().map(array));
        arrays.extend(self.masks.iter().map(array));
        arrays
    }

    /// Memory which `other` does not share.
    pub fn unshared_bytes(&self, other: Option<&Self>) -> usize {
        let shared = other.map(Self::arrays).unwrap_or_default();
        let own = self.arrays().into_iter();
        let own = own.filter(|(at, _)| shared.iter().all(|(other, _)| other != at));
        size_of::<Self>() + own.map(|(_, bytes)| bytes).sum::<usize>()
    }
}

/// The mask of a level after that of the level below changed, or `None` if it did not.
/// Places between unchanged vertices keep what was painted there.
fn renewed_mask(step: &Step, below: &[f32], known: &[f32]) -> Option<Vec<f32>> {
    let new = |vertex: u32| below.get(vertex as usize).copied().unwrap_or(0.0);
    let old = |vertex: u32| known.get(vertex as usize).copied().unwrap_or(0.0);
    let vertices = (0..step.mesh.vertices as u32).into_par_iter();
    if vertices.all(|vertex| new(vertex) == old(vertex)) {
        return None;
    }
    if below.is_empty() {
        return Some(Vec::new());
    }
    Some(step.spread(below, |a, b, middle| {
        match new(a) == old(a) && new(b) == old(b) {
            true => old(middle),
            false => (new(a) + new(b)) * 0.5,
        }
    }))
}

impl ChunkedMesh {
    /// The shown level, counted from 0, the lowest.
    pub fn level(&self) -> usize {
        self.levels.as_ref().map_or(0, |levels| levels.current)
    }

    /// How many levels there are: one for a surface without a stack.
    pub fn level_count(&self) -> usize {
        self.levels
            .as_ref()
            .map_or(1, |levels| levels.details.len() + 1)
    }

    /// The lowest of several levels, without texture coordinates. Changes since the
    /// level was chosen last are not in it. `None` for a surface without a stack.
    pub fn lowest_level(&self) -> Option<SurfaceMesh> {
        let levels = self.levels.as_ref()?;
        Some(SurfaceMesh {
            positions: (*levels.cage).clone(),
            normals: levels.base.normals.clone(),
            triangles: levels.base.mesh.triangles.clone(),
            diagonals: levels.base.diagonals.clone(),
            ..SurfaceMesh::default()
        })
    }

    /// The same surface with other texture coordinates on all levels, given those for
    /// the triangles of [`Self::lowest_level`].
    pub fn with_uvs_by_lowest_level(&self, uvs: Vec<[Vec2; 3]>) -> Option<Self> {
        let mut levels = (**self.levels.as_ref()?).clone();
        if uvs.len() != levels.base.mesh.triangles.len() {
            return None;
        }
        Arc::make_mut(&mut levels.base).uvs = uvs;
        let mut steps = levels.steps(levels.current);
        let shown = levels.topology(&mut steps, levels.current);
        let uvs = levels.uvs(levels.current);
        let mut mesh = self.clone();
        let chunks: Vec<_> = mesh.chunks.values_mut().zip(&*levels.places).collect();
        let placed = chunks.into_par_iter().map(|(chunk, places)| {
            let own = chunk.mesh.triangles.iter().map(|corners| {
                let face = shown.face(corners.map(|v| places[v as usize]))?;
                Some(uvs[face as usize])
            });
            chunk.mesh.uvs = own.collect::<Option<_>>()?;
            chunk.mark_topology_changed();
            Some(())
        });
        placed.collect::<Option<()>>()?;
        mesh.uv_layout = self.uv_layout.wrapping_add(1);
        mesh.levels = Some(Arc::new(levels));
        Some(mesh)
    }

    /// Values that the levels keep besides the shown surface.
    pub fn level_records(&self) -> usize {
        self.levels.as_ref().map_or(0, |levels| {
            let details = levels.details.iter().map(|detail| detail.len());
            levels.cage.len() + details.sum::<usize>()
        })
    }
}
