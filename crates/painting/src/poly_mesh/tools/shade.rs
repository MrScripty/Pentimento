//! How faces look and which way they face. The shape stays the same.

use super::{NO_EDGES, NO_FACES, flagged, reversed};
use crate::poly_mesh::links::Topology;
use crate::poly_mesh::{Element, NewFace, Patch, Picked, Refusal, Selection};
use glam::Vec3;

/// Replace faces by changed ones over the same vertices and keep the selection.
fn rewritten(
    topology: Topology,
    selection: &Selection,
    faces: Vec<u32>,
    change: impl Fn(u32, &mut NewFace),
) -> Patch {
    let mesh = topology.mesh;
    let new = |&face: &u32| {
        let mut new = NewFace {
            corners: mesh.face(face).to_vec(),
            smooth: mesh.smooth(face),
        };
        change(face, &mut new);
        new
    };
    let count = mesh.face_count() as u32;
    let picked = match selection.kind() {
        Element::Vertex => Picked::Vertices(selection.items().collect()),
        Element::Edge => Picked::Edges(selection.items().map(|e| topology.ends(e)).collect()),
        Element::Face => {
            let place = |face: u32| match faces.binary_search(&face) {
                Ok(i) => count + i as u32,
                Err(_) => face,
            };
            Picked::Faces(selection.items().map(place).collect())
        }
    };
    Patch {
        faces: faces.iter().map(new).collect(),
        removed: faces,
        picked,
        ..Patch::default()
    }
}

/// Shade the selected faces smooth or flat, or all if none is selected.
pub fn shade(topology: Topology, selection: &Selection, smooth: bool) -> Result<Patch, Refusal> {
    let mut faces = flagged(&selection.faces(topology));
    if faces.is_empty() {
        faces = (0..topology.mesh.face_count() as u32).collect();
    }
    faces.retain(|f| topology.mesh.smooth(*f) != smooth);
    if faces.is_empty() {
        return Err(Refusal::new(if smooth {
            "These faces are already shaded smooth."
        } else {
            "These faces are already shaded flat."
        }));
    }
    Ok(rewritten(topology, selection, faces, |_, face| {
        face.smooth = smooth;
    }))
}

/// Show the selected edges as creases between smooth faces, or stop doing so.
pub fn mark_hard(topology: Topology, selection: &Selection, hard: bool) -> Result<Patch, Refusal> {
    let edges = selection.edges(topology);
    let marked = |corner: u32| topology.corner(corner).hard;
    let mut faces: Vec<u32> = flagged(&edges)
        .iter()
        .flat_map(|edge| topology.edge_corners(*edge))
        .filter(|c| marked(**c) != hard)
        .map(|c| topology.face_of(*c))
        .collect();
    if faces.is_empty() {
        return Err(if edges.iter().any(|on| *on) {
            Refusal::new("These edges already look like this.")
        } else {
            NO_EDGES
        });
    }
    faces.sort_unstable();
    faces.dedup();
    Ok(rewritten(topology, selection, faces, |face, new| {
        for (corner, out) in topology.mesh.face_range(face).zip(&mut new.corners) {
            if edges[topology.edge_of(corner) as usize] {
                out.hard = hard;
            }
        }
    }))
}

/// Faces that hang together by edges, for every part that contains a selected face.
fn shells(topology: Topology, selected: &[bool]) -> Vec<Vec<u32>> {
    let mut seen = vec![false; selected.len()];
    let mut out = Vec::new();
    for start in flagged(selected) {
        if std::mem::replace(&mut seen[start as usize], true) {
            continue;
        }
        let mut shell = vec![start];
        let mut next = 0;
        while let Some(&face) = shell.get(next) {
            next += 1;
            for edge in topology.face_edges(face) {
                for other in topology.edge_faces(edge) {
                    if !std::mem::replace(&mut seen[other as usize], true) {
                        shell.push(other);
                    }
                }
            }
        }
        out.push(shell);
    }
    out
}

/// Turn the selected surfaces inside out. Faces that are joined to selected ones turn
/// with them, because neighbours have to look the same way.
pub fn flip(topology: Topology, selection: &Selection) -> Result<Patch, Refusal> {
    let mut faces = shells(topology, &selection.faces(topology)).concat();
    if faces.is_empty() {
        return Err(NO_FACES);
    }
    faces.sort_unstable();
    Ok(rewritten(topology, selection, faces, |_, face| {
        face.corners = reversed(&face.corners);
    }))
}

/// Make all faces of the selected surfaces, or of all if none is selected, look away
/// from their inside.
pub fn face_outside(topology: Topology, selection: &Selection) -> Result<Patch, Refusal> {
    let mesh = topology.mesh;
    let mut selected = selection.faces(topology);
    if !selected.iter().any(|on| *on) {
        selected.fill(true);
    }
    let mut turned: Vec<Option<bool>> = vec![None; mesh.face_count()];
    let mut wrong = Vec::new();
    for shell in shells(topology, &selected) {
        // Agree with the neighbours first, as far as two faces meet at an edge.
        for &start in &shell {
            if turned[start as usize].is_some() {
                continue;
            }
            turned[start as usize] = Some(false);
            let mut group = vec![start];
            let mut next = 0;
            while let Some(&face) = group.get(next) {
                next += 1;
                let own = turned[face as usize].expect("reached faces are decided");
                for edge in topology.face_edges(face) {
                    let &[a, b] = topology.edge_corners(edge) else {
                        continue;
                    };
                    let agree = topology.vertex(a) != topology.vertex(b);
                    let other = topology.face_of(a) ^ topology.face_of(b) ^ face;
                    if turned[other as usize].is_none() {
                        turned[other as usize] = Some(own == agree);
                        group.push(other);
                    }
                }
            }
            let center =
                group.iter().map(|f| mesh.face_center(*f)).sum::<Vec3>() / group.len() as f32;
            let outwards: f64 = group
                .iter()
                .map(|&face| {
                    let away = (mesh.face_center(face) - center).as_dvec3();
                    let share = away.dot(mesh.area_normal(face).as_dvec3());
                    if turned[face as usize] == Some(true) {
                        -share
                    } else {
                        share
                    }
                })
                .sum();
            wrong.extend(
                group
                    .into_iter()
                    .filter(|f| turned[*f as usize] == Some(outwards >= 0.0)),
            );
        }
    }
    if wrong.is_empty() {
        return Err(Refusal::new("All faces already look outwards."));
    }
    wrong.sort_unstable();
    Ok(rewritten(topology, selection, wrong, |_, face| {
        face.corners = reversed(&face.corners);
    }))
}
