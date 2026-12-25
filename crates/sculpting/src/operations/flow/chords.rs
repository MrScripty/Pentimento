//! Rows of four-sided faces that lie side by side from one end to the other, or all
//! around. Taking out such a row leaves the vertices beside it as regular as they were.
//! Daniels, Silva, Shepherd and Cohen describe this in "Quadrilateral mesh simplification"
//! (2008).

use super::polygons::{Face, Polygons, corners};
use crate::trimesh::NONE;

/// The faces between two rows of edges.
#[derive(Default)]
pub(super) struct Chord {
    /// The edges between the faces, and at both ends. Their first vertices all lie on the
    /// same side.
    pub rungs: Vec<[u32; 2]>,
    pub faces: Vec<u32>,
}

/// One of the two rows that a face is part of, by its first or second side.
pub(super) type Seed = (u32, u8);

fn place(face: &Face, vertex: u32) -> usize {
    let at = corners(face).iter().position(|v| *v == vertex);
    at.expect("corner of the face")
}

/// The row through a face, or `None` if the face is gone or a triangle.
pub(super) fn through(polygons: &Polygons, (start, side): Seed) -> Option<Chord> {
    let first = polygons.faces[start as usize];
    if first[0] == NONE || first[3] == NONE {
        return None;
    }
    let side = usize::from(side);
    let rung = [first[side], first[side + 1]];
    let mut chord = Chord {
        rungs: vec![rung],
        faces: Vec::new(),
    };
    if walk(polygons, rung, start, &mut chord) {
        // It came around: the last edge is the first again.
        chord.rungs.pop();
        return Some(chord);
    }
    let mut back = Chord::default();
    walk(polygons, [rung[1], rung[0]], NONE, &mut back);
    chord.rungs.reverse();
    chord.faces.reverse();
    chord.rungs.extend(back.rungs.iter().map(|[a, b]| [*b, *a]));
    chord.faces.extend(back.faces);
    Some(chord)
}

/// Follow a row from an edge on. Returns whether it comes back to the face `start`
/// through the same side.
fn walk(polygons: &Polygons, first: [u32; 2], start: u32, chord: &mut Chord) -> bool {
    let mut rung = first;
    loop {
        let Some(next) = polygons.face_at(rung[0], rung[1]) else {
            return false;
        };
        if next == start && !chord.faces.is_empty() && rung == first {
            return true;
        }
        // Something is wrong with a row longer than all faces twice.
        if chord.faces.len() > polygons.faces.len() * 2 {
            return false;
        }
        chord.faces.push(next);
        let face = &polygons.faces[next as usize];
        if face[3] == NONE {
            // The row ends in the edge of a triangle, which shrinks to an edge.
            return false;
        }
        let at = place(face, rung[0]);
        rung = [face[(at + 3) % 4], face[(at + 2) % 4]];
        chord.rungs.push(rung);
    }
}

/// A face of every row, with the side it leads through.
pub(super) fn seeds(polygons: &Polygons) -> Vec<Seed> {
    let mut seen = vec![0u8; polygons.faces.len()];
    let mut seeds = Vec::new();
    for index in 0..polygons.faces.len() as u32 {
        let face = &polygons.faces[index as usize];
        if face[0] == NONE || face[3] == NONE {
            continue;
        }
        for side in 0..2u8 {
            if seen[index as usize] & 1 << side != 0 {
                continue;
            }
            seeds.push((index, side));
            let chord = through(polygons, (index, side)).expect("a face with four sides");
            // Which edges of each face belong to the row.
            for (i, &f) in chord.faces.iter().enumerate() {
                let own = &polygons.faces[f as usize];
                if own[3] == NONE {
                    continue;
                }
                let [a, b] = chord.rungs[i];
                let (a, b) = (place(own, a), place(own, b));
                let first = if (a + 1) % 4 == b { a } else { b };
                seen[f as usize] |= 1 << (first % 2);
            }
        }
    }
    seeds
}
