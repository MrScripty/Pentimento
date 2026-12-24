//! A change of a mesh, described by its difference.
//!
//! Tools look only at the part of the mesh they change. While the user drags a
//! number, most of them return the same new faces at other places, and then
//! [`Patched::follow`] moves these instead of building everything again.

use super::links::{Links, Topology};
use super::{Corner, PolyMesh, Refusal, Shape};
use glam::Vec3;
use std::collections::HashMap;
use std::sync::Arc;

#[derive(Clone, Debug, PartialEq)]
pub struct NewFace {
    pub corners: Vec<Corner>,
    pub smooth: bool,
}

/// What a tool leaves selected.
#[derive(Clone, Debug, PartialEq)]
pub enum Picked {
    Vertices(Vec<u32>),
    Edges(Vec<[u32; 2]>),
    Faces(Vec<u32>),
}

impl Default for Picked {
    fn default() -> Self {
        Self::Vertices(Vec::new())
    }
}

/// New vertices are numbered on from the vertices of the mesh, new faces from its
/// faces. Vertices that lose their last face disappear.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Patch {
    pub moved: Vec<(u32, Vec3)>,
    /// Faces to take away, ascending.
    pub removed: Vec<u32>,
    pub vertices: Vec<Vec3>,
    pub faces: Vec<NewFace>,
    pub picked: Picked,
}

/// A mesh after a patch.
#[derive(Clone, Debug)]
pub struct Patched {
    pub mesh: PolyMesh,
    pub links: Arc<Links>,
    /// In the numbers of the new mesh.
    pub picked: Picked,
    patch: Patch,
    /// Where vertices went, new ones after the old. Empty if all stayed.
    vertices: Vec<u32>,
    /// Number of the first new face.
    first_face: u32,
}

const GONE: u32 = u32::MAX;

/// Edges used more than once in the same direction, or by more than two faces.
fn is_joined_badly(topology: Topology, edge: u32) -> bool {
    match topology.edge_corners(edge) {
        [] | [_] => false,
        &[a, b] => topology.vertex(a) == topology.vertex(b),
        _ => true,
    }
}

impl Patched {
    pub fn new(mesh: &PolyMesh, links: &Arc<Links>, patch: Patch) -> Result<Self, Refusal> {
        if patch.moved.iter().any(|(_, p)| !p.is_finite())
            || patch.vertices.iter().any(|p| !p.is_finite())
        {
            return Err(Refusal::new("This amount is too large."));
        }
        if patch.removed.is_empty() && patch.faces.is_empty() {
            let mut changed = mesh.clone();
            let positions = changed.positions_mut();
            for &(vertex, position) in &patch.moved {
                positions[vertex as usize] = position;
            }
            return Ok(Self {
                mesh: changed,
                links: links.clone(),
                picked: patch.picked.clone(),
                first_face: mesh.face_count() as u32,
                vertices: Vec::new(),
                patch,
            });
        }
        Self::rebuild(mesh, links, patch)
    }

    fn rebuild(mesh: &PolyMesh, links: &Arc<Links>, patch: Patch) -> Result<Self, Refusal> {
        debug_assert!(patch.removed.windows(2).all(|w| w[0] < w[1]));
        let old = &*mesh.shape;
        let kept = mesh.face_count() - patch.removed.len();
        let mut shape = Shape {
            starts: Vec::with_capacity(kept + patch.faces.len() + 1),
            corners: Vec::with_capacity(old.corners.len()),
            smooth: Vec::with_capacity(kept + patch.faces.len()),
            mapped: old.mapped,
        };
        shape.starts.push(0);
        // Copy the faces between two removed ones at once.
        let mut from = 0;
        for &gone in patch.removed.iter().chain([&(mesh.face_count() as u32)]) {
            let range = old.starts[from as usize]..old.starts[gone as usize];
            let shift = shape.corners.len() as u32;
            let corners = &old.corners[range.start as usize..range.end as usize];
            shape.corners.extend_from_slice(corners);
            let starts = &old.starts[from as usize + 1..=gone as usize];
            shape
                .starts
                .extend(starts.iter().map(|s| s - range.start + shift));
            shape
                .smooth
                .extend_from_slice(&old.smooth[from as usize..gone as usize]);
            from = gone + 1;
        }
        let first_face = shape.smooth.len() as u32;
        for face in &patch.faces {
            shape.corners.extend_from_slice(&face.corners);
            shape.starts.push(shape.corners.len() as u32);
            shape.smooth.push(face.smooth);
        }

        let count = mesh.vertex_count() + patch.vertices.len();
        let mut vertices = vec![GONE; count];
        for corner in &shape.corners {
            vertices[corner.vertex as usize] = 0;
        }
        let mut positions = Vec::with_capacity(count);
        let source = mesh.positions.iter().chain(&patch.vertices);
        for (place, position) in vertices.iter_mut().zip(source) {
            if *place != GONE {
                *place = positions.len() as u32;
                positions.push(*position);
            }
        }
        for &(vertex, position) in &patch.moved {
            if vertices[vertex as usize] != GONE {
                positions[vertices[vertex as usize] as usize] = position;
            }
        }
        for corner in &mut shape.corners {
            corner.vertex = vertices[corner.vertex as usize];
        }
        let changed = PolyMesh {
            positions: Arc::new(positions),
            shape: Arc::new(shape),
        };
        if changed.face_count() == 0 {
            return Err(Refusal::new("Nothing would be left of this object."));
        }
        let new_links = Links::new(&changed);
        let topology = Topology::new(&changed, &new_links);
        let before = Topology::new(mesh, links);
        for face in first_face..changed.face_count() as u32 {
            for corner in changed.face_range(face) {
                let edge = topology.edge_of(corner);
                if is_joined_badly(topology, edge)
                    && !was_bad(before, &patch, first_face, face, topology, corner)
                {
                    return Err(Refusal::new(
                        "This would join more than two faces at one edge, or faces that look in opposite directions.",
                    ));
                }
            }
        }
        let place = |v: &u32| Some(vertices[*v as usize]).filter(|v| *v != GONE);
        let picked = match &patch.picked {
            Picked::Vertices(all) => Picked::Vertices(all.iter().filter_map(place).collect()),
            Picked::Edges(all) => Picked::Edges(
                all.iter()
                    .filter_map(|[a, b]| Some([place(a)?, place(b)?]))
                    .collect(),
            ),
            Picked::Faces(all) => Picked::Faces(
                all.iter()
                    .filter_map(|&face| {
                        let old = mesh.face_count() as u32;
                        if face >= old {
                            return Some(face - old + first_face);
                        }
                        let before = patch.removed.binary_search(&face).err()?;
                        Some(face - before as u32)
                    })
                    .collect(),
            ),
        };
        Ok(Self {
            mesh: changed,
            links: Arc::new(new_links),
            picked,
            patch,
            vertices,
            first_face,
        })
    }

    pub fn topology(&self) -> Topology<'_> {
        Topology::new(&self.mesh, &self.links)
    }

    /// Number in the new mesh of a vertex of the old mesh or the patch.
    pub fn vertex(&self, vertex: u32) -> Option<u32> {
        if self.vertices.is_empty() {
            return Some(vertex);
        }
        Some(self.vertices[vertex as usize]).filter(|v| *v != GONE)
    }

    /// Take over another patch of the same mesh if it differs only in places and
    /// texture coordinates. `base` is the unchanged mesh. Returns the vertices whose
    /// faces look different now, or the patch back if the faces are others.
    pub fn follow(&mut self, base: &PolyMesh, patch: Patch) -> Result<Vec<u32>, Box<Patch>> {
        let old = &self.patch;
        let same = old.removed == patch.removed
            && old.vertices.len() == patch.vertices.len()
            && old.faces.len() == patch.faces.len()
            && old.picked == patch.picked
            && old.faces.iter().zip(&patch.faces).all(|(a, b)| {
                let key = |c: &Corner| (c.vertex, c.hard);
                a.smooth == b.smooth && a.corners.iter().map(key).eq(b.corners.iter().map(key))
            })
            && patch
                .moved
                .iter()
                .map(|(_, p)| p)
                .chain(&patch.vertices)
                .all(|p| p.is_finite());
        if !same {
            return Err(Box::new(patch));
        }
        let mut changed = Vec::new();
        let first_new = base.vertex_count() as u32;
        let now: HashMap<u32, Vec3> = patch.moved.iter().copied().collect();
        let back = old
            .moved
            .iter()
            .filter(|(v, _)| !now.contains_key(v))
            .map(|&(v, _)| (v, base.position(v)));
        let added = patch
            .vertices
            .iter()
            .enumerate()
            .map(|(i, p)| (first_new + i as u32, *p));
        let places: Vec<_> = back
            .chain(patch.moved.iter().copied())
            .chain(added)
            .filter_map(|(vertex, p)| Some((self.vertex(vertex)?, p)))
            .collect();
        let positions = self.mesh.positions_mut();
        for (vertex, position) in places {
            if positions[vertex as usize] != position {
                positions[vertex as usize] = position;
                changed.push(vertex);
            }
        }
        if self.mesh.has_uvs() && !patch.faces.is_empty() {
            let shape = Arc::make_mut(&mut self.mesh.shape);
            let start = shape.starts[self.first_face as usize] as usize;
            let uvs = patch.faces.iter().flat_map(|f| &f.corners);
            for (corner, new) in shape.corners[start..].iter_mut().zip(uvs) {
                if corner.uv != new.uv {
                    corner.uv = new.uv;
                    changed.push(corner.vertex);
                }
            }
        }
        self.patch = patch;
        Ok(changed)
    }
}

/// Whether the faces already met badly at this edge, so the patch is not to blame.
fn was_bad(
    before: Topology,
    patch: &Patch,
    first_face: u32,
    face: u32,
    now: Topology,
    corner: u32,
) -> bool {
    let vertices = &patch.faces[(face - first_face) as usize].corners;
    let i = (corner - now.mesh.face_range(face).start) as usize;
    let (a, b) = (
        vertices[i].vertex,
        vertices[(i + 1) % vertices.len()].vertex,
    );
    let count = before.mesh.vertex_count() as u32;
    if a >= count || b >= count {
        return false;
    }
    before
        .edge_between(a, b)
        .is_some_and(|edge| is_joined_badly(before, edge))
}
