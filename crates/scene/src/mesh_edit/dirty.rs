//! Which groups of faces look different after a change.
//!
//! Two states of a mesh share the memory of everything that is the same in both, so
//! finding the difference takes about as long as the difference is large.

use super::group_mesh::{GROUP, Picture};
use super::session::Stage;
use painting::poly_mesh::{Marks, Topology};

/// How much may be looked at to find out what changed.
#[derive(Clone, Copy)]
pub(super) struct Effort {
    /// Elements that are looked at one by one.
    elements: usize,
    /// Pages of memory that are searched for differences.
    pages: usize,
}

impl Effort {
    /// Little enough for a frame.
    pub const QUICK: Self = Self {
        elements: 5_000,
        pages: 512,
    };
    pub const ANY: Self = Self {
        elements: usize::MAX,
        pages: usize::MAX,
    };
}

/// Groups that have to be drawn again.
pub(super) enum Dirty {
    /// It takes more effort to find out.
    Unknown,
    /// Faces have other places in the order, so no group is as it was.
    Everything,
    Some(Groups),
}

/// Numbers of groups, each ascending.
#[derive(Debug, Default, PartialEq)]
pub(super) struct Groups {
    pub surfaces: Vec<usize>,
    /// Groups with the same surface but other wires or marks.
    pub overlays: Vec<usize>,
}

/// Marks groups of faces.
struct Sheet<'a> {
    picture: &'a Picture,
    surfaces: Vec<bool>,
    overlays: Vec<bool>,
    /// Elements that may still be looked at, or nothing after there were too many.
    left: Option<usize>,
}

impl Sheet<'_> {
    fn group(&self, face: u32) -> usize {
        self.picture.order.group_of(face, GROUP)
    }
    /// Mark the groups of these faces and of all that touch them, because they share
    /// smooth normals and edges.
    fn spread(&mut self, topology: Topology, faces: impl Iterator<Item = u32>) {
        let mut around = vec![false; topology.mesh.vertex_slots()];
        for face in faces {
            self.left = self.left.and_then(|left| left.checked_sub(1));
            if self.left.is_none() {
                return;
            }
            for corner in topology.mesh.face(face) {
                if std::mem::replace(&mut around[corner.vertex as usize], true) {
                    continue;
                }
                for corner in topology.vertex_corners(corner.vertex) {
                    let group = self.group(topology.face_of(*corner));
                    // Groups that are no more need no drawing.
                    if let Some(place) = self.surfaces.get_mut(group) {
                        *place = true;
                    }
                }
            }
        }
    }
    fn overlay(&mut self, face: u32) {
        let group = self.group(face);
        if let Some(place) = self.overlays.get_mut(group) {
            *place = true;
        }
    }
    /// Mark the groups of elements that only one of two selections has. Returns whether
    /// there are too many to look at each.
    fn compare(&mut self, now: &Marks, before: &Marks, faces: impl Fn(u32) -> Vec<u32>) {
        if self.overlays.iter().all(|on| *on) {
            return;
        }
        // With more of them, all groups are likely to have some.
        let most = self.surfaces.len() * GROUP / 2;
        let left = self.left.unwrap_or(0);
        let Some(differing) = now.differing(before, most.min(left)) else {
            match left < most {
                true => self.left = None,
                false => self.overlays.fill(true),
            }
            return;
        };
        self.left = Some(left - differing.len());
        for item in differing {
            for face in faces(item) {
                self.overlay(face);
            }
        }
    }
}

fn numbers(flags: &[bool]) -> Vec<usize> {
    let on = flags.iter().enumerate().filter(|(_, on)| **on);
    on.map(|(i, _)| i).collect()
}

/// What has to be drawn to go on from a picture to another stage.
pub(super) fn between(before: &Picture, now: &Stage, effort: Effort) -> Dirty {
    let (old, new) = (&before.stage, now);
    let order = &before.order;
    let same_faces = new.mesh.same_faces(&old.mesh);
    let far = new.mesh.is_far_from(&old.mesh);
    let known = order.group_count(1, &new.mesh) - order.added(&new.mesh);
    if order.added(&new.mesh) > known / 4 + GROUP
        || !same_faces && far
        || new.mesh.has_uvs() != old.mesh.has_uvs()
    {
        return Dirty::Everything;
    }
    let count = order.group_count(GROUP, &new.mesh);
    let shown = Picture {
        stage: new.clone(),
        order: order.clone(),
    };
    let all = far || same_faces && new.mesh.is_mostly_moved_from(&old.mesh);
    if !all && new.mesh.pages_apart(&old.mesh) > effort.pages {
        return Dirty::Unknown;
    }
    let mut sheet = Sheet {
        picture: &shown,
        surfaces: vec![all; count],
        overlays: vec![false; count],
        left: Some(effort.elements),
    };
    if !all {
        let change = new.mesh.changes_since(&old.mesh);
        for stage in [old, new] {
            let topology = stage.topology();
            let slots = topology.mesh.face_slots() as u32;
            let exists = |face: &u32| *face < slots && topology.mesh.has_face(*face);
            let corners = change.corners.iter();
            let of_corners = corners.filter_map(|corner| topology.face_with(*corner));
            let of_vertices = change.vertices.iter().flat_map(|vertex| {
                let known = (*vertex as usize) < topology.mesh.vertex_slots();
                let corners = known.then(|| topology.vertex_corners(*vertex));
                let corners = corners.unwrap_or_default().iter();
                corners.map(|corner| topology.face_of(*corner))
            });
            let faces = change.faces.iter().copied().filter(exists);
            sheet.spread(topology, faces.chain(of_corners).chain(of_vertices));
        }
        for face in &change.faces {
            let group = sheet.group(*face);
            if let Some(place) = sheet.surfaces.get_mut(group) {
                *place = true;
            }
        }
        if !change.faces.is_empty() && new.links.is_far_from(&old.links) {
            // A mesh that is made anew may have other numbers for its edges.
            sheet.overlays.fill(true);
        }
    }
    let topology = new.topology();
    let (was, is) = (&old.selection, &new.selection);
    if was.kind() != is.kind() {
        sheet.overlays.fill(true);
    } else if was != is {
        let (a, b) = (new.selected(), old.selected());
        let around_vertex = |vertex: u32| {
            let corners = match topology.has_vertex_number(vertex) {
                true => topology.vertex_corners(vertex),
                false => &[],
            };
            corners.iter().map(|c| topology.face_of(*c)).collect()
        };
        let around_edge = |edge: u32| match topology.has_edge_number(edge) {
            true => topology.edge_faces(edge).collect(),
            false => Vec::new(),
        };
        sheet.compare(&a.vertices, &b.vertices, around_vertex);
        sheet.compare(&a.edges, &b.edges, around_edge);
        sheet.compare(&a.faces, &b.faces, |face| vec![face]);
        for active in [was.last(), is.last()].into_iter().flatten() {
            use painting::poly_mesh::Element;
            let faces = match is.kind() {
                Element::Vertex => around_vertex(active),
                Element::Edge => around_edge(active),
                Element::Face => vec![active],
            };
            faces.into_iter().for_each(|face| sheet.overlay(face));
        }
    }
    if sheet.left.is_none() {
        return Dirty::Unknown;
    }
    let (surfaces, mut overlays) = (sheet.surfaces, sheet.overlays);
    for (overlay, surface) in overlays.iter_mut().zip(&surfaces) {
        *overlay &= !surface;
    }
    Dirty::Some(Groups {
        surfaces: numbers(&surfaces),
        overlays: numbers(&overlays),
    })
}

#[cfg(test)]
mod tests {
    use super::super::detail::Detail;
    use super::super::group_mesh::{Task, draw};
    use super::super::session::{Choice, Order, Session, Space};
    use super::*;
    use bevy::prelude::*;
    use painting::poly_mesh::{Element, PolyMesh, Selection};
    use pentimento_ipc::{ExtrudeAlong, ModelAction, ModelOperation};

    fn grid(side: u32) -> PolyMesh {
        let point = |i: u32| {
            let (x, y) = ((i % (side + 1)) as f32, (i / (side + 1)) as f32);
            Vec3::new(x, y, (x * 0.1).sin() * 4.0)
        };
        let points = (0..(side + 1) * (side + 1)).map(point).collect();
        let faces: Vec<[u32; 4]> = (0..side * side)
            .map(|i| {
                let a = i / side * (side + 1) + i % side;
                [a, a + 1, a + side + 2, a + side + 1]
            })
            .collect();
        PolyMesh::from_polygons(points, faces.iter().map(|face| &face[..]), true).unwrap()
    }

    /// The vertices of a group as they are given to the renderer.
    fn contents(picture: &Picture, group: usize, surface: bool) -> Vec<Option<Vec<u8>>> {
        let task = Task {
            group,
            surface,
            extent: None,
            before: Detail::default(),
        };
        let drawn = draw(picture, &task, None);
        let surface = drawn.surface.map(|(mesh, _)| mesh);
        let meshes = match surface {
            Some(mesh) => vec![Some(mesh)],
            None => vec![drawn.wires, drawn.marks],
        };
        let bytes = |mesh: Mesh| {
            let mut out = Vec::new();
            for (_, values) in mesh.attributes() {
                out.extend_from_slice(values.get_bytes());
            }
            out.extend(mesh.indices().unwrap().iter().flat_map(usize::to_le_bytes));
            out
        };
        let lines = |mesh: Mesh| match mesh.indices() {
            Some(_) => bytes(mesh),
            None => mesh
                .attributes()
                .flat_map(|(_, values)| values.get_bytes().to_vec())
                .collect(),
        };
        meshes.into_iter().map(|mesh| mesh.map(lines)).collect()
    }

    #[test]
    fn groups_that_are_not_drawn_again_look_the_same() {
        let mut random = 7u32;
        let mut below = |limit: usize| {
            random ^= random << 13;
            random ^= random >> 17;
            random ^= random << 5;
            random as usize % limit.max(1)
        };
        let space = Space::new(&GlobalTransform::IDENTITY);
        let mut session = Session::new(Entity::PLACEHOLDER, space, grid(180), Element::Face);
        let mut shown = Picture::new(session.now().clone());
        let (mut kept, mut quiet) = (0, 0);
        for step in 0..60 {
            let kind = [Element::Vertex, Element::Edge, Element::Face][below(3)];
            let topology = session.now().topology();
            let live: Vec<u32> = match kind {
                Element::Vertex => topology.mesh.vertices().collect(),
                Element::Edge => topology.edges().collect(),
                Element::Face => topology.mesh.faces().collect(),
            };
            let first = below(live.len());
            let count = 1 + below(6);
            let some = live.iter().skip(first).take(count).copied();
            session.select(Selection::of(topology, kind, some));
            let run = |session: &mut Session, operation| {
                let edge = live[first];
                session.run(Order { operation, edge })
            };
            let result = match below(10) {
                0 | 1 => run(
                    &mut session,
                    ModelOperation::Move {
                        offset: [0.1, 0.2, 0.5],
                        soft: below(2) as f32 * 3.0,
                    },
                ),
                2 => run(
                    &mut session,
                    ModelOperation::Extrude {
                        distance: 0.5,
                        along: ExtrudeAlong::Together,
                    },
                ),
                3 => run(
                    &mut session,
                    ModelOperation::Bevel {
                        width: 0.2,
                        segments: 2,
                    },
                ),
                4 if kind == Element::Edge => run(
                    &mut session,
                    ModelOperation::LoopCut {
                        cuts: 1,
                        slide: 0.2,
                    },
                ),
                5 => session.act(ModelAction::DeleteFaces),
                6 => session.act(ModelAction::MergeAtCenter),
                7 => session.act(ModelAction::ShadeFlat),
                8 => session.choose(Choice::More),
                _ => {
                    session.undo();
                    Ok(())
                }
            };
            // Some do not fit to the selection.
            drop(result);
            let now = Picture {
                stage: session.now().clone(),
                order: shown.order.clone(),
            };
            match between(&shown, &now.stage, Effort::ANY) {
                Dirty::Unknown => panic!("any effort is allowed"),
                Dirty::Everything => shown = Picture::new(now.stage),
                Dirty::Some(groups) => {
                    let known = shown.group_count();
                    for group in 0..now.group_count() {
                        if groups.surfaces.contains(&group) {
                            continue;
                        }
                        assert!(group < known, "step {step}: a new group is not drawn");
                        let same = |surface| {
                            contents(&shown, group, surface) == contents(&now, group, surface)
                        };
                        assert!(same(true), "step {step}: the surface of group {group}");
                        kept += 1;
                        if !groups.overlays.contains(&group) {
                            assert!(same(false), "step {step}: the overlay of group {group}");
                            quiet += 1;
                        }
                    }
                    shown = now;
                }
            }
        }
        assert!(kept > 60 && quiet > 30, "most groups stay: {kept}, {quiet}");
    }
}
