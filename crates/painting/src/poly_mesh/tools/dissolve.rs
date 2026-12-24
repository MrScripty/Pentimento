//! Taking elements away, with or without leaving a hole.

use super::{NOTHING, faces_at, flagged};
use crate::poly_mesh::links::Topology;
use crate::poly_mesh::{Corner, Element, NewFace, Patch, Refusal, Selection};
use std::collections::{HashMap, HashSet};

/// Remove the selected elements and every face that needs them.
pub fn delete(topology: Topology, selection: &Selection, what: Element) -> Result<Patch, Refusal> {
    let faces = match what {
        Element::Vertex => faces_at(topology, flagged(&selection.vertices(topology))),
        Element::Edge => {
            let edges = flagged(&selection.edges(topology));
            let mut faces: Vec<u32> = edges.iter().flat_map(|e| topology.edge_faces(*e)).collect();
            faces.sort_unstable();
            faces.dedup();
            faces
        }
        Element::Face => flagged(&selection.faces(topology)),
    };
    if faces.is_empty() {
        return Err(match what {
            Element::Vertex => NOTHING,
            Element::Edge => super::NO_EDGES,
            Element::Face => super::NO_FACES,
        });
    }
    if faces.len() == topology.mesh.face_count() {
        return Err(Refusal::new(
            "This would delete the whole object. Leave Edit mesh and delete the object instead.",
        ));
    }
    Ok(Patch {
        removed: faces,
        ..Patch::default()
    })
}

/// Remove the selected elements and join the faces around them, so that no hole
/// appears.
pub fn dissolve(
    topology: Topology,
    selection: &Selection,
    what: Element,
) -> Result<Patch, Refusal> {
    let mut groups = Groups::default();
    // Vertices that go if nothing but a straight connection is left there.
    let mut loose: HashSet<u32> = HashSet::new();
    match what {
        Element::Vertex => {
            for vertex in flagged(&selection.vertices(topology)) {
                loose.insert(vertex);
                if topology.vertex_edges(vertex).len() == 2 {
                    continue;
                }
                let around = topology.vertex_corners(vertex);
                for pair in around.windows(2) {
                    groups.join(topology.face_of(pair[0]), topology.face_of(pair[1]));
                }
            }
        }
        Element::Edge => {
            for edge in flagged(&selection.edges(topology)) {
                let faces: Vec<u32> = topology.edge_faces(edge).collect();
                if let [a, b] = faces[..] {
                    groups.join(a, b);
                    loose.extend(topology.ends(edge));
                }
            }
        }
        Element::Face => {
            let on = selection.faces(topology);
            for face in flagged(&on) {
                for edge in topology.face_edges(face) {
                    let faces: Vec<u32> = topology.edge_faces(edge).collect();
                    if let [a, b] = faces[..]
                        && on[a as usize]
                        && on[b as usize]
                    {
                        groups.join(a, b);
                        loose.extend(topology.ends(edge));
                    }
                }
            }
        }
    }
    let mut outlines: HashMap<u32, NewFace> = HashMap::new();
    let members = groups.members();
    for faces in &members {
        outlines.insert(faces[0], outline(topology, faces, &groups)?);
    }
    let merged: HashSet<u32> = members.iter().flatten().copied().collect();
    let edges_left = |vertex: u32| {
        let edges = topology.vertex_edges(vertex).iter();
        edges
            .filter(|e| {
                let faces: Vec<u32> = topology.edge_faces(**e).collect();
                match faces[..] {
                    [a, b] => groups.root(a) != groups.root(b),
                    _ => true,
                }
            })
            .count()
    };
    loose.retain(|v| edges_left(*v) == 2);
    // Faces beside a vertex that goes change, too.
    for face in faces_at(topology, loose.iter().copied()) {
        if !merged.contains(&face) {
            let corners = topology.mesh.face(face).to_vec();
            let smooth = topology.mesh.smooth(face);
            outlines.insert(face, NewFace { corners, smooth });
        }
    }
    // A face needs three corners. Keep a vertex if one of its faces would lose them.
    let mut keep: HashSet<u32> = HashSet::new();
    for face in outlines.values() {
        let going = face.corners.iter().filter(|c| loose.contains(&c.vertex));
        let going: Vec<u32> = going.map(|c| c.vertex).collect();
        let left = face.corners.len() - going.len();
        keep.extend(going.iter().rev().take(3usize.saturating_sub(left)));
    }
    loose.retain(|v| !keep.contains(v));
    let mut patch = Patch::default();
    if members.is_empty() && loose.is_empty() {
        return Err(match what {
            Element::Vertex if selection.is_empty() => NOTHING,
            Element::Vertex => Refusal::new("These vertices are needed by their faces."),
            Element::Edge => Refusal::new("Select edges between two faces to dissolve them."),
            Element::Face => Refusal::new("Select two or more faces that touch each other."),
        });
    }
    let mut order: Vec<u32> = outlines.keys().copied().collect();
    order.sort_unstable();
    let first = topology.mesh.face_count() as u32;
    let mut picked = Vec::new();
    for face in order {
        if merged.contains(&face) {
            picked.push(first + patch.faces.len() as u32);
        }
        let mut new = outlines.remove(&face).expect("just listed");
        new.corners = without(&new.corners, &loose);
        patch.faces.push(new);
        patch.removed.push(face);
    }
    patch.removed.extend(&merged);
    patch.removed.sort_unstable();
    patch.removed.dedup();
    patch.picked = crate::poly_mesh::Picked::Faces(picked);
    Ok(patch)
}

/// Leave out corners. An edge that takes their place is hard if the first was.
fn without(corners: &[Corner], gone: &HashSet<u32>) -> Vec<Corner> {
    let kept = corners.iter().filter(|c| !gone.contains(&c.vertex));
    kept.copied().collect()
}

/// The single outline around faces, or a refusal if there is none.
fn outline(topology: Topology, faces: &[u32], groups: &Groups) -> Result<NewFace, Refusal> {
    const BROKEN: Refusal = Refusal::new(
        "These faces enclose a hole or a whole shape, so they cannot become one face. Select fewer of them.",
    );
    let root = groups.root(faces[0]);
    let mut next: HashMap<u32, u32> = HashMap::new();
    let mut start = None;
    for &face in faces {
        for corner in topology.mesh.face_range(face) {
            let inner = topology
                .twin(corner)
                .is_some_and(|twin| groups.root(topology.face_of(twin)) == root);
            if !inner {
                start.get_or_insert(corner);
                if next.insert(topology.vertex(corner), corner).is_some() {
                    return Err(BROKEN);
                }
            }
        }
    }
    let start = start.ok_or(BROKEN)?;
    let mut corners = Vec::with_capacity(next.len());
    let mut at = start;
    loop {
        corners.push(*topology.corner(at));
        at = *next
            .get(&topology.vertex(topology.next(at)))
            .ok_or(BROKEN)?;
        if at == start {
            break;
        }
        if corners.len() > next.len() {
            return Err(BROKEN);
        }
    }
    if corners.len() != next.len() || corners.len() < 3 {
        return Err(BROKEN);
    }
    Ok(NewFace {
        corners,
        smooth: faces.iter().any(|f| topology.mesh.smooth(*f)),
    })
}

/// Faces that become one.
#[derive(Default)]
struct Groups(HashMap<u32, u32>);

impl Groups {
    fn root(&self, face: u32) -> u32 {
        let mut at = face;
        while let Some(&up) = self.0.get(&at).filter(|up| **up != at) {
            at = up;
        }
        at
    }
    fn join(&mut self, a: u32, b: u32) {
        let (a_root, b_root) = (self.root(a), self.root(b));
        let low = a_root.min(b_root);
        // Point everything on the way straight at the root, so later ways are short.
        for start in [a, b] {
            let mut at = start;
            while let Some(up) = self.0.insert(at, low).filter(|up| *up != at) {
                at = up;
            }
        }
    }
    /// Groups of two or more faces, each ascending.
    fn members(&self) -> Vec<Vec<u32>> {
        let mut by_root: HashMap<u32, Vec<u32>> = HashMap::new();
        for &face in self.0.keys() {
            by_root.entry(self.root(face)).or_default().push(face);
        }
        let mut all: Vec<Vec<u32>> = by_root.into_values().filter(|g| g.len() > 1).collect();
        for group in &mut all {
            group.sort_unstable();
        }
        all.sort_unstable();
        all
    }
}
