//! A change of a mesh, described by its difference.
//!
//! Tools look only at the part of the mesh they change, and so does applying the
//! patch to a large mesh. While the user drags a number, most of them return the same
//! new faces at other places, and then [`Patched::follow`] moves these instead of
//! applying the whole patch again.

use super::links::{GONE, Links, Topology};
use super::store::{Blank, Paged, Seen};
use super::{Builder, Corner, Head, MAX_CORNERS, PAGE, PolyMesh, Refusal, TOO_MANY_CORNERS};
use glam::Vec3;
use std::collections::HashSet;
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

/// New vertices are numbered on from [`PolyMesh::vertex_slots`], new faces from
/// [`PolyMesh::face_slots`]. Vertices that lose their last face disappear.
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
    /// Where vertices went, new ones after the old. Empty if all kept their numbers.
    vertices: Vec<u32>,
    /// Number of the first new face.
    pub(super) first_face: u32,
}

const NOTHING_LEFT: Refusal = Refusal::new("Nothing would be left of this object.");

/// Edges used more than once in the same direction, or by more than two faces.
fn is_joined_badly(topology: Topology, edge: u32) -> bool {
    match topology.edge_corners(edge) {
        [] | [_] => false,
        &[a, b] => topology.vertex(a) == topology.vertex(b),
        _ => true,
    }
}

/// Below this many corners a mesh is built again after every change of its faces,
/// which leaves no numbers without an element.
const SMALL: usize = 1 << 15;

impl Patch {
    fn corner_count(&self) -> usize {
        self.faces.iter().map(|face| face.corners.len()).sum()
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
            for &(vertex, position) in &patch.moved {
                changed.place_vertex(vertex, position);
            }
            return Ok(Self {
                mesh: changed,
                links: links.clone(),
                picked: patch.picked.clone(),
                first_face: mesh.face_slots() as u32,
                vertices: Vec::new(),
                patch,
            });
        }
        let touched = patch.removed.len() + patch.faces.len();
        // Looking at each face by itself takes longer than going over all in a row.
        // It also takes new numbers, of which there are not endlessly many.
        let whole = mesh.corner_slots() < SMALL
            || touched * 12 > mesh.face_count()
            || mesh.corner_slots() > 2 * mesh.corner_count()
            || links.are_worn(mesh.corner_count())
            || mesh.corner_slots() + 2 * PAGE + patch.corner_count() > MAX_CORNERS;
        if whole {
            Self::rebuild(mesh, links, patch)
        } else {
            Self::local(mesh, links, patch)
        }
    }

    /// Change only the surroundings of the patch. Every element keeps its number, and
    /// new ones follow after them.
    pub(super) fn local(
        mesh: &PolyMesh,
        links: &Arc<Links>,
        patch: Patch,
    ) -> Result<Self, Refusal> {
        debug_assert!(patch.removed.windows(2).all(|w| w[0] < w[1]));
        let mut changed = mesh.clone();
        let mut first = Vec::with_capacity(patch.faces.len());
        changed.positions.extend(patch.vertices.iter().copied());
        for &(vertex, position) in &patch.moved {
            changed.place_vertex(vertex, position);
        }
        for &face in &patch.removed {
            changed.corner_count -= mesh.face(face).len();
            changed.heads.set(face, Head::BLANK);
        }
        for face in &patch.faces {
            let start = changed.corners.push_run(&face.corners);
            changed.corner_count += face.corners.len();
            changed.heads.extend([Head {
                start,
                size: face.corners.len() as u32,
                smooth: face.smooth,
            }]);
            first.push(start);
        }
        changed.face_count = mesh.face_count + patch.faces.len() - patch.removed.len();
        if changed.face_count == 0 {
            return Err(NOTHING_LEFT);
        }
        let size = [changed.vertex_slots(), changed.corner_slots()];
        let (new_links, unused) = links.changed(mesh, size, &patch.removed, &patch.faces, &first);
        for vertex in &unused {
            changed.positions.set(*vertex, Vec3::BLANK);
        }
        changed.vertex_count = mesh.vertex_count + patch.vertices.len() - unused.len();
        // A tool may leave out new vertices that it made.
        for vertex in mesh.vertex_slots() as u32..changed.vertex_slots() as u32 {
            if new_links.is_unused(vertex) {
                changed.positions.set(vertex, Vec3::BLANK);
                changed.vertex_count -= 1;
            }
        }
        let first_face = mesh.face_slots() as u32;
        let topology = Topology::new(&changed, &new_links);
        check_joints(topology, Topology::new(mesh, links), &patch, first_face)?;
        let place = |v: &u32| changed.has_vertex(*v).then_some(*v);
        let picked = match &patch.picked {
            Picked::Vertices(all) => Picked::Vertices(all.iter().filter_map(place).collect()),
            Picked::Edges(all) => Picked::Edges(
                all.iter()
                    .filter_map(|[a, b]| Some([place(a)?, place(b)?]))
                    .collect(),
            ),
            Picked::Faces(all) => {
                let kept = all.iter().copied().filter(|face| changed.has_face(*face));
                Picked::Faces(kept.collect())
            }
        };
        Ok(Self {
            mesh: changed,
            links: Arc::new(new_links),
            picked,
            patch,
            vertices: Vec::new(),
            first_face,
        })
    }

    /// Build the whole mesh again, with numbers that leave nothing out.
    pub(super) fn rebuild(
        mesh: &PolyMesh,
        links: &Arc<Links>,
        patch: Patch,
    ) -> Result<Self, Refusal> {
        debug_assert!(patch.removed.windows(2).all(|w| w[0] < w[1]));
        let slots = mesh.vertex_slots() + patch.vertices.len();
        let mut used = Seen::new(slots);
        let mut builder = Builder::new(mesh.face_count() + patch.faces.len());
        let mut removed = patch.removed.iter().copied().peekable();
        let mut add = |corners: &[Corner], smooth: bool| {
            for corner in corners {
                used.insert(corner.vertex);
            }
            builder.face(corners, smooth);
        };
        // Numbers that faces lost, for those that a tool selects.
        let mut lost = Vec::new();
        for face in 0..mesh.face_slots() as u32 {
            if removed.next_if_eq(&face).is_some() || !mesh.has_face(face) {
                lost.push(face);
            } else {
                add(mesh.face(face), mesh.smooth(face));
            }
        }
        let first_face = (mesh.face_slots() - lost.len()) as u32;
        for face in &patch.faces {
            add(&face.corners, face.smooth);
        }
        if builder.is_full() {
            return Err(TOO_MANY_CORNERS);
        }
        let used = used.into_marks(slots);
        let kept = used.to_vec();
        let mut vertices = vec![GONE; slots];
        for (new, old) in kept.iter().enumerate() {
            vertices[*old as usize] = new as u32;
        }
        let old = mesh.vertex_slots() as u32;
        let mut positions = Paged::build(kept.len(), |range, out| {
            out.extend(kept[range].iter().map(|v| match v.checked_sub(old) {
                Some(new) => patch.vertices[new as usize],
                None => mesh.position(*v),
            }));
        });
        for &(vertex, position) in &patch.moved {
            if vertices[vertex as usize] != GONE {
                positions.set(vertices[vertex as usize], position);
            }
        }
        let mut changed = builder.finish(positions, mesh.mapped);
        changed.renumber(&vertices);
        if changed.face_count() == 0 {
            return Err(NOTHING_LEFT);
        }
        let new_links = Links::new(&changed);
        let topology = Topology::new(&changed, &new_links);
        check_joints(topology, Topology::new(mesh, links), &patch, first_face)?;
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
                        let old = mesh.face_slots() as u32;
                        if face >= old {
                            return Some(face - old + first_face);
                        }
                        let before = lost.binary_search(&face).err()?;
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
            return self.mesh.has_vertex(vertex).then_some(vertex);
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
        let first_new = base.vertex_slots() as u32;
        // Usually the same vertices move, only farther.
        let vertices = |patch: &Patch| -> Vec<u32> { patch.moved.iter().map(|m| m.0).collect() };
        let mut places: Vec<(u32, Vec3)> = Vec::new();
        if vertices(old) != vertices(&patch) {
            let now: HashSet<u32> = vertices(&patch).into_iter().collect();
            let back = old.moved.iter().filter(|(v, _)| !now.contains(v));
            places.extend(back.map(|&(v, _)| (v, base.position(v))));
        }
        places.extend(&patch.moved);
        places.extend((first_new..).zip(patch.vertices.iter().copied()));
        for (vertex, position) in places {
            if let Some(vertex) = self.vertex(vertex)
                && self.mesh.position(vertex) != position
            {
                self.mesh.place_vertex(vertex, position);
                changed.push(vertex);
            }
        }
        if self.mesh.has_uvs() {
            for (face, new) in (self.first_face..).zip(&patch.faces) {
                for (corner, new) in self.mesh.face_range(face).zip(&new.corners) {
                    let own = *self.mesh.corner(corner);
                    if own.uv != new.uv {
                        let own = Corner { uv: new.uv, ..own };
                        self.mesh.corners.set(corner, own);
                        changed.push(own.vertex);
                    }
                }
            }
        }
        self.patch = patch;
        Ok(changed)
    }
}

/// Refuse a patch whose faces meet their neighbours in a way that has no inside and
/// outside, unless they did so before.
fn check_joints(
    now: Topology,
    before: Topology,
    patch: &Patch,
    first_face: u32,
) -> Result<(), Refusal> {
    for face in first_face..first_face + patch.faces.len() as u32 {
        for corner in now.mesh.face_range(face) {
            if is_joined_badly(now, now.edge_of(corner))
                && !was_bad(before, patch, first_face, face, now, corner)
            {
                return Err(Refusal::new(
                    "This would join more than two faces at one edge, or faces that look in opposite directions.",
                ));
            }
        }
    }
    Ok(())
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
    let count = before.mesh.vertex_slots() as u32;
    if a >= count || b >= count {
        return false;
    }
    before
        .edge_between(a, b)
        .is_some_and(|edge| is_joined_badly(before, edge))
}
