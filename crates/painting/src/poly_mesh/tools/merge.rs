//! Merging vertices.

use super::{NOTHING, faces_at, flagged};
use crate::poly_mesh::links::Topology;
use crate::poly_mesh::{Corner, NewFace, Patch, Picked, Refusal, Selection};
use glam::Vec3;
use std::collections::HashMap;

/// Where merged vertices end up.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum MergeAt {
    Center,
    First,
    Last,
    /// Every connected part of the selection in its own centre.
    Collapse,
    /// Only vertices that are at most this far apart.
    Distance(f32),
}

/// Merge the selected vertices. Edges and faces that shrink to nothing disappear.
pub fn merge(topology: Topology, selection: &Selection, at: MergeAt) -> Result<Patch, Refusal> {
    let mesh = topology.mesh;
    let vertices = flagged(&selection.vertices(topology));
    if vertices.is_empty() {
        return Err(NOTHING);
    }
    if vertices.len() < 2 {
        return Err(Refusal::new("Select two or more vertices to merge."));
    }
    let clicked = |item: Option<u32>| {
        let vertex = item.filter(|_| selection.kind() == super::super::Element::Vertex);
        vertex.ok_or(Refusal::new(
            "Click the vertices one after the other to merge them at the first or the last one.",
        ))
    };
    let mut moved = Vec::new();
    // Each vertex to merge and the one that takes its place.
    let mut into: HashMap<u32, u32> = HashMap::new();
    let mut gather = |group: &[u32], keep: u32, place: Vec3| {
        into.extend(group.iter().map(|v| (*v, keep)));
        moved.push((keep, place));
    };
    let mean = |group: &[u32]| {
        // Relative to one of them, so nothing is lost far from the origin.
        let origin = mesh.position(group[0]);
        let sum: Vec3 = group.iter().map(|v| mesh.position(*v) - origin).sum();
        origin + sum / group.len() as f32
    };
    match at {
        MergeAt::Center => gather(&vertices, vertices[0], mean(&vertices)),
        MergeAt::First | MergeAt::Last => {
            let keep = clicked(if at == MergeAt::First {
                selection.first()
            } else {
                selection.last()
            })?;
            gather(&vertices, keep, mesh.position(keep));
        }
        MergeAt::Collapse => {
            for group in connected(topology, selection) {
                gather(&group, group[0], mean(&group));
            }
        }
        MergeAt::Distance(distance) => {
            for group in near(mesh.positions(), &vertices, distance) {
                gather(&group, group[0], mean(&group));
            }
        }
    }
    if into.is_empty() {
        return Err(Refusal::new(match at {
            MergeAt::Distance(_) => "No selected vertices are this close to each other.",
            _ => "The selected vertices are not connected by edges.",
        }));
    }
    let picked = Picked::Vertices(moved.iter().map(|(v, _)| *v).collect());
    let mut patch = joined(topology, &into);
    patch.moved = moved;
    patch.picked = picked;
    if patch.faces.is_empty() && patch.removed.len() == mesh.face_count() {
        return Err(Refusal::new("Nothing would be left of this object."));
    }
    Ok(patch)
}

/// Parts of the selection joined by selected edges, if they have two vertices or more.
fn connected(topology: Topology, selection: &Selection) -> Vec<Vec<u32>> {
    let edges = selection.edges(topology);
    let mut seen = std::collections::HashSet::new();
    let mut groups = Vec::new();
    for edge in flagged(&edges) {
        let start = topology.ends(edge)[0];
        if !seen.insert(start) {
            continue;
        }
        let mut group = vec![start];
        let mut next = 0;
        while let Some(&vertex) = group.get(next) {
            next += 1;
            for &edge in topology.vertex_edges(vertex) {
                let other = topology.across(edge, vertex);
                if edges[edge as usize] && seen.insert(other) {
                    group.push(other);
                }
            }
        }
        groups.push(group);
    }
    groups
}

/// Groups of vertices within a distance of their first one.
fn near(positions: &[Vec3], vertices: &[u32], distance: f32) -> Vec<Vec<u32>> {
    // Cells a little larger than the distance, so rounding never skips a neighbour.
    let size = (distance * 1.001).max(f32::MIN_POSITIVE * 1.0e6);
    let cell = |p: Vec3| {
        (p.as_dvec3() / size as f64)
            .floor()
            .to_array()
            .map(|v| v as i64)
    };
    let mut groups: Vec<Vec<u32>> = Vec::new();
    let mut cells: HashMap<[i64; 3], Vec<usize>> = HashMap::new();
    for &vertex in vertices {
        let p = positions[vertex as usize];
        let [x, y, z] = cell(p);
        let found = (0..27).find_map(|i| {
            let near = [x + i % 3 - 1, y + i / 3 % 3 - 1, z + i / 9 - 1];
            cells
                .get(&near)?
                .iter()
                .copied()
                .find(|group| positions[groups[*group][0] as usize].distance(p) <= distance)
        });
        match found {
            Some(group) => groups[group].push(vertex),
            None => {
                cells.entry([x, y, z]).or_default().push(groups.len());
                groups.push(vec![vertex]);
            }
        }
    }
    groups.retain(|group| group.len() > 1);
    groups
}

/// Replace vertices by others and tidy up the faces around them.
pub(super) fn joined(topology: Topology, into: &HashMap<u32, u32>) -> Patch {
    let mesh = topology.mesh;
    let removed = faces_at(topology, into.keys().copied());
    let mut faces = Vec::with_capacity(removed.len());
    for &face in &removed {
        let corners: Vec<Corner> = mesh
            .face(face)
            .iter()
            .map(|c| Corner {
                vertex: into.get(&c.vertex).copied().unwrap_or(c.vertex),
                ..*c
            })
            .collect();
        let outlines = simple_outlines(corners);
        faces.extend(outlines.into_iter().map(|corners| NewFace {
            corners,
            smooth: mesh.smooth(face),
        }));
    }
    drop_folded(&mut faces);
    Patch {
        removed,
        faces,
        ..Patch::default()
    }
}

/// Split an outline that touches itself into parts that do not. Parts with fewer
/// than three corners have no area and are dropped.
fn simple_outlines(corners: Vec<Corner>) -> Vec<Vec<Corner>> {
    let mut out = Vec::new();
    let mut open: Vec<Corner> = Vec::with_capacity(corners.len());
    for corner in corners {
        if let Some(at) = open.iter().position(|c| c.vertex == corner.vertex) {
            // The corners since the last visit form a part of their own.
            let part = open.split_off(at);
            if part.len() > 2 {
                out.push(part);
            }
        }
        open.push(corner);
    }
    if open.len() > 2 {
        out.push(open);
    }
    out
}

/// Take away pairs of faces that lie on each other back to back.
fn drop_folded(faces: &mut Vec<NewFace>) {
    let mut seen: HashMap<Vec<u32>, Vec<usize>> = HashMap::new();
    let mut gone = vec![false; faces.len()];
    for (i, face) in faces.iter().enumerate() {
        let ring: Vec<u32> = face.corners.iter().map(|c| c.vertex).collect();
        let back: Vec<u32> = ring.iter().rev().copied().collect();
        if let Some(other) = seen.get_mut(&from_lowest(back)).and_then(Vec::pop) {
            gone[i] = true;
            gone[other] = true;
        } else {
            seen.entry(from_lowest(ring)).or_default().push(i);
        }
    }
    let mut gone = gone.into_iter();
    faces.retain(|_| !gone.next().expect("one for each face"));
}

/// The same ring, beginning at its lowest vertex.
fn from_lowest(mut ring: Vec<u32>) -> Vec<u32> {
    let lowest = (0..ring.len()).min_by_key(|i| ring[*i]).unwrap_or(0);
    ring.rotate_left(lowest);
    ring
}
