//! Extruding and insetting: lifting faces off the surface and closing the gap
//! around them with new faces.

use super::{NO_FACES, flagged, mitre, reversed, travel_limit, without_place};
use crate::poly_mesh::links::{Slots, Topology};
use crate::poly_mesh::pieces::uv_at;
use crate::poly_mesh::{Corner, NewFace, Patch, Picked, Refusal, Selection};
use glam::Vec3;
use std::collections::HashMap;

/// Where extruded faces go.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Extrusion {
    /// Joined faces go together in their average direction.
    #[default]
    Together,
    /// Joined faces stay joined, and each part goes where it faces.
    AlongNormals,
    /// Every face goes by itself.
    Each,
}

/// New edges of smooth faces that bend more than this show as creases.
const CREASE: f32 = 0.7;

/// Faces to lift. Corners that stay together at a vertex form a group, which gets
/// one new vertex.
struct Region<'a> {
    topology: Topology<'a>,
    faces: Vec<u32>,
    inside: Vec<bool>,
    each: bool,
    group_of: Slots,
    groups: Vec<Group>,
}

struct Group {
    /// Corners of the group, counter-clockwise around the vertex.
    corners: Vec<u32>,
    /// The faces of the group surround the vertex.
    closed: bool,
}

impl<'a> Region<'a> {
    fn new(topology: Topology<'a>, inside: Vec<bool>, each: bool) -> Self {
        let mut region = Self {
            topology,
            faces: flagged(&inside),
            inside,
            each,
            group_of: Slots::new(topology.mesh.corner_count()),
            groups: Vec::new(),
        };
        for &face in &region.faces.clone() {
            for corner in topology.mesh.face_range(face) {
                if !region.group_of.has(corner) {
                    region.gather(corner);
                }
            }
        }
        region
    }
    /// The edge of this corner lies between two faces that stay joined.
    fn is_inner(&self, corner: u32) -> bool {
        !self.each
            && self
                .topology
                .twin(corner)
                .is_some_and(|twin| self.inside[self.topology.face_of(twin) as usize])
    }
    fn gather(&mut self, start: u32) {
        let topology = self.topology;
        let mut first = start;
        let mut closed = false;
        while self.is_inner(first) {
            let Some(right) = topology.right_of(first) else {
                break;
            };
            first = right;
            if first == start {
                closed = true;
                break;
            }
        }
        let mut corners = vec![first];
        let mut at = first;
        while self.is_inner(topology.previous(at)) {
            let Some(left) = topology.left_of(at).filter(|left| *left != first) else {
                break;
            };
            corners.push(left);
            at = left;
        }
        for &corner in &corners {
            self.group_of.set(corner, self.groups.len() as u32);
        }
        self.groups.push(Group { corners, closed });
    }
    fn group(&self, corner: u32) -> u32 {
        self.group_of.get(corner).expect("corner of a lifted face")
    }
    /// Corners whose edges form the border of the region.
    fn rim(&self) -> impl Iterator<Item = u32> + '_ {
        let range = |f: &u32| self.topology.mesh.face_range(*f);
        let corners = self.faces.iter().flat_map(range);
        corners.filter(|c| !self.is_inner(*c))
    }
    /// Parts of the region that hang together, by group.
    fn parts(&self) -> (Vec<u32>, usize) {
        let mut part = vec![u32::MAX; self.groups.len()];
        let mut count = 0;
        for start in 0..part.len() as u32 {
            if part[start as usize] != u32::MAX {
                continue;
            }
            part[start as usize] = count;
            let mut open = vec![start];
            while let Some(group) = open.pop() {
                for &corner in &self.groups[group as usize].corners {
                    for next in [self.topology.next(corner), self.topology.previous(corner)] {
                        let next = self.group(next);
                        if part[next as usize] == u32::MAX {
                            part[next as usize] = count;
                            open.push(next);
                        }
                    }
                }
            }
            count += 1;
        }
        (part, count as usize)
    }
    /// Direction in which each group goes, one unit away from the faces.
    fn directions(&self, along: Extrusion) -> Vec<Vec3> {
        let normal = |corner: u32| {
            let face = self.topology.face_of(corner);
            self.topology.mesh.area_normal(face)
        };
        if along == Extrusion::AlongNormals {
            return self
                .groups
                .iter()
                .map(|group| {
                    let normals: Vec<Vec3> = group
                        .corners
                        .iter()
                        .map(|c| normal(*c).normalize_or_zero())
                        .collect();
                    let mean = normals.iter().sum::<Vec3>().normalize_or_zero();
                    // Go further at a bend, so the faces themselves move by one.
                    let share = normals.iter().map(|n| n.dot(mean)).sum::<f32>();
                    mean * (normals.len() as f32 / share.max(0.2 * normals.len() as f32))
                })
                .collect();
        }
        let (part, count) = self.parts();
        let mut sums = vec![Vec3::ZERO; count];
        for &face in &self.faces {
            let corner = self.topology.mesh.face_range(face).start;
            sums[part[self.group(corner) as usize] as usize] += normal(corner);
        }
        let units: Vec<Vec3> = sums
            .iter()
            .map(|sum| sum.try_normalize().unwrap_or(Vec3::Z))
            .collect();
        part.iter().map(|part| units[*part as usize]).collect()
    }

    /// Put every group at its new place and join the rims by quads.
    ///
    /// `ring` gives a new quad its texture coordinates; the outer edge comes first.
    fn lift(
        &self,
        places: &[Vec3],
        lifted: impl Fn(u32, &mut Corner),
        ring: impl Fn(u32, &mut [Corner; 4]),
    ) -> Patch {
        let topology = self.topology;
        let mesh = topology.mesh;
        let first = mesh.vertex_count() as u32;
        let new = |corner: u32| first + self.group(corner);
        let mut faces: Vec<NewFace> = Vec::with_capacity(self.faces.len());
        for &face in &self.faces {
            let corners = mesh.face_range(face).map(|c| {
                let mut out = Corner {
                    vertex: new(c),
                    ..*topology.corner(c)
                };
                lifted(c, &mut out);
                out
            });
            faces.push(NewFace {
                corners: corners.collect(),
                smooth: mesh.smooth(face),
            });
        }
        for corner in self.rim() {
            let next = topology.next(corner);
            let (a, b) = (*topology.corner(corner), *topology.corner(next));
            let mut quad = [
                a,
                Corner { hard: false, ..b },
                Corner {
                    vertex: new(next),
                    hard: false,
                    ..b
                },
                Corner {
                    vertex: new(corner),
                    hard: false,
                    ..a
                },
            ];
            ring(corner, &mut quad);
            faces.push(NewFace {
                corners: quad.to_vec(),
                smooth: mesh.smooth(topology.face_of(corner)),
            });
        }
        let count = mesh.face_count() as u32;
        Patch {
            removed: self.faces.clone(),
            vertices: places.to_vec(),
            picked: Picked::Faces((count..count + self.faces.len() as u32).collect()),
            faces,
            ..Patch::default()
        }
    }
    fn vertex_place(&self, group: usize) -> Vec3 {
        self.topology.point(self.groups[group].corners[0])
    }
    /// The border turns sharply at the start of the edge of this rim corner.
    fn turns_at(&self, corner: u32) -> bool {
        let group = &self.groups[self.group(corner) as usize];
        let last = *group.corners.last().expect("groups have corners");
        let at = self.topology.point(corner);
        let on = self.topology.point(self.topology.next(corner)) - at;
        let from = at - self.topology.point(self.topology.previous(last));
        on.angle_between(from) > CREASE
    }
}

/// Lift faces by a distance and close the sides. A surface that is lifted whole
/// leaves its back behind and becomes solid.
pub fn extrude_faces(
    topology: Topology,
    selection: &Selection,
    along: Extrusion,
    distance: f32,
) -> Result<Patch, Refusal> {
    let region = Region::new(
        topology,
        selection.faces(topology),
        along == Extrusion::Each,
    );
    if region.faces.is_empty() {
        return Err(NO_FACES);
    }
    if region.rim().next().is_none() {
        return Err(Refusal::new(
            "The whole closed surface is selected. Select only the faces to extrude.",
        ));
    }
    let places: Vec<Vec3> = region
        .directions(along)
        .iter()
        .enumerate()
        .map(|(group, direction)| region.vertex_place(group) + *direction * distance)
        .collect();
    let smooth = |corner: u32| topology.mesh.smooth(topology.face_of(corner));
    let mut patch = region.lift(
        &places,
        |corner, out| {
            if !region.is_inner(corner) && smooth(corner) {
                out.hard = true;
            }
        },
        |corner, quad| {
            if smooth(corner) {
                quad[1].hard = region.turns_at_rim_end(corner);
                quad[2].hard = true;
                quad[3].hard = region.turns_at(corner);
            }
        },
    );
    // Faces that were alone keep their outline as a back side.
    let (part, count) = region.parts();
    let mut alone = vec![true; count];
    for corner in region.rim() {
        if topology.edge_corners(topology.edge_of(corner)).len() > 1 {
            alone[part[region.group(corner) as usize] as usize] = false;
        }
    }
    for &face in &region.faces {
        let corner = topology.mesh.face_range(face).start;
        if alone[part[region.group(corner) as usize] as usize] {
            let mut corners = reversed(topology.mesh.face(face));
            let uv = corners[0].uv;
            without_place(&mut corners, uv);
            patch.faces.push(NewFace {
                corners,
                smooth: topology.mesh.smooth(face),
            });
        }
    }
    Ok(patch)
}

impl Region<'_> {
    /// The border turns sharply at the end of the edge of this rim corner.
    fn turns_at_rim_end(&self, corner: u32) -> bool {
        let next = self.topology.next(corner);
        // The rim goes on from the first corner of the next group.
        let first = self.groups[self.group(next) as usize].corners[0];
        self.turns_at(first)
    }
}

/// Draw faces inwards by a width, and lift them by a depth. A width that would turn
/// a face inside out is cut down.
pub fn inset(
    topology: Topology,
    selection: &Selection,
    each: bool,
    width: f32,
    depth: f32,
) -> Result<Patch, Refusal> {
    let mesh = topology.mesh;
    let region = Region::new(topology, selection.faces(topology), each);
    if region.faces.is_empty() {
        return Err(NO_FACES);
    }
    if region.rim().next().is_none() {
        return Err(Refusal::new(
            "The whole closed surface is selected. Inset each face by itself, or select fewer faces.",
        ));
    }
    let unit = |corner: u32| {
        let normal = mesh.area_normal(topology.face_of(corner));
        normal.normalize_or_zero()
    };
    let inwards = |corner: u32| {
        let along = topology.point(topology.next(corner)) - topology.point(corner);
        unit(corner).cross(along).normalize_or_zero()
    };
    let speeds: Vec<Vec3> = region
        .groups
        .iter()
        .map(|group| {
            if group.closed {
                return Vec3::ZERO;
            }
            let last = *group.corners.last().expect("groups have corners");
            let (a, b) = (inwards(topology.previous(last)), inwards(group.corners[0]));
            // Between bent faces, stay near the edge that divides them.
            mitre(a, b)
        })
        .collect();
    let mut limit = f32::INFINITY;
    for &face in &region.faces {
        let corners: Vec<(Vec3, Vec3)> = mesh
            .face_range(face)
            .map(|c| (topology.point(c), speeds[region.group(c) as usize]))
            .collect();
        limit = limit.min(travel_limit(&corners, mesh.area_normal(face)));
    }
    let width = width.max(0.0).min(limit * 0.999);
    let lifts = region.directions(if each {
        Extrusion::Each
    } else {
        Extrusion::AlongNormals
    });
    let flat: Vec<Vec3> = (0..region.groups.len())
        .map(|group| region.vertex_place(group) + speeds[group] * width)
        .collect();
    let places: Vec<Vec3> = flat
        .iter()
        .zip(&lifts)
        .map(|(place, lift)| *place + *lift * depth)
        .collect();
    let uv = |corner: u32| {
        let group = region.group(corner) as usize;
        if !mesh.has_uvs() || region.groups[group].closed {
            return topology.corner(corner).uv;
        }
        uv_at(topology, topology.face_of(corner), flat[group])
    };
    let sharp = depth.abs() > width * CREASE;
    let smooth = |corner: u32| mesh.smooth(topology.face_of(corner));
    Ok(region.lift(
        &places,
        |corner, out| {
            out.uv = uv(corner);
            if !region.is_inner(corner) {
                out.hard = sharp && smooth(corner);
            }
        },
        |corner, quad| {
            quad[3].uv = uv(corner);
            quad[2].uv = uv(topology.next(corner));
            quad[2].hard = sharp && smooth(corner);
        },
    ))
}

/// Pull new faces out of open edges.
pub fn extrude_edges(
    topology: Topology,
    selection: &Selection,
    offset: Vec3,
) -> Result<Patch, Refusal> {
    let edges = flagged(&selection.edges(topology));
    if edges.is_empty() {
        return Err(super::NO_EDGES);
    }
    if !edges.iter().all(|e| topology.is_border(*e)) {
        return Err(Refusal::new(
            "Only faces and the open edges of a surface can be extruded.",
        ));
    }
    let mesh = topology.mesh;
    let first = mesh.vertex_count() as u32;
    let mut new: HashMap<u32, u32> = HashMap::new();
    let mut patch = Patch::default();
    let mut picked = Vec::with_capacity(edges.len());
    for edge in edges {
        let corner = topology.edge_corners(edge)[0];
        let next = topology.next(corner);
        let (a, b) = (*topology.corner(next), *topology.corner(corner));
        let [a2, b2] = [a, b].map(|c| {
            let vertex = *new.entry(c.vertex).or_insert_with(|| {
                patch.vertices.push(mesh.position(c.vertex) + offset);
                first + patch.vertices.len() as u32 - 1
            });
            Corner {
                vertex,
                hard: false,
                ..c
            }
        });
        picked.push([a2.vertex, b2.vertex]);
        patch.faces.push(NewFace {
            corners: vec![
                Corner { hard: b.hard, ..a },
                Corner { hard: false, ..b },
                b2,
                a2,
            ],
            smooth: mesh.smooth(topology.face_of(corner)),
        });
    }
    patch.picked = Picked::Edges(picked);
    Ok(patch)
}
