//! New faces between open borders.

use super::{MAX_ADDED, TOO_MANY, flagged};
use crate::poly_mesh::links::Topology;
use crate::poly_mesh::{Corner, NewFace, Patch, Picked, Refusal, Selection};
use glam::{Vec2, Vec3};
use std::collections::{HashMap, HashSet};

/// Vertices along a border in the direction in which new faces have to run.
struct Chain {
    vertices: Vec<u32>,
    closed: bool,
}

/// Edges in the direction for new faces beside them, put in order.
fn chains(directed: Vec<[u32; 2]>) -> Result<Vec<Chain>, Refusal> {
    const CROSSED: Refusal =
        Refusal::new("Two of these borders touch at a corner. Select only one of them.");
    let mut next: HashMap<u32, u32> = HashMap::with_capacity(directed.len());
    let mut ends = HashSet::with_capacity(directed.len());
    for [a, b] in &directed {
        if next.insert(*a, *b).is_some() || !ends.insert(*b) {
            return Err(CROSSED);
        }
    }
    let mut seen = HashSet::new();
    let mut found = Vec::new();
    // Open chains begin where no edge leads to; what is left are rings.
    let open = directed.iter().map(|e| e[0]).filter(|v| !ends.contains(v));
    for start in open.chain(directed.iter().map(|e| e[0])) {
        if !seen.insert(start) {
            continue;
        }
        let mut vertices = vec![start];
        let mut closed = false;
        while let Some(&to) = next.get(vertices.last().expect("a start")) {
            if to == start {
                closed = true;
                break;
            }
            seen.insert(to);
            vertices.push(to);
        }
        found.push(Chain { vertices, closed });
    }
    Ok(found)
}

/// Selected edges at the border of the surface, as a new face beside them needs them.
fn open_edges(topology: Topology, selection: &Selection) -> Vec<[u32; 2]> {
    flagged(&selection.edges(topology))
        .into_iter()
        .filter(|e| topology.is_border(*e))
        .map(|edge| {
            let corner = topology.edge_corners(edge)[0];
            [
                topology.vertex(topology.next(corner)),
                topology.vertex(corner),
            ]
        })
        .collect()
}

/// Look of the faces that already touch a chain.
fn is_smooth(topology: Topology, chain: &[u32]) -> bool {
    topology
        .vertex_corners(chain[0])
        .iter()
        .any(|c| topology.mesh.smooth(topology.face_of(*c)))
}

fn new_face(topology: Topology, vertices: &[u32], smooth: bool) -> NewFace {
    // All corners at one place of the texture: the face still needs room of its own.
    let uv = topology.mesh.has_uvs().then(|| {
        let known = |v: &&u32| (**v as usize) < topology.mesh.vertex_count();
        let vertex = vertices.iter().find(known)?;
        let corner = topology.vertex_corners(*vertex).first()?;
        Some(topology.corner(*corner).uv)
    });
    let uv = uv.flatten().unwrap_or(Vec2::ZERO);
    let corner = |&vertex: &u32| Corner {
        vertex,
        uv,
        hard: false,
    };
    NewFace {
        corners: vertices.iter().map(corner).collect(),
        smooth,
    }
}

/// Join two open borders by a band of faces. Two separate groups of selected faces
/// are replaced by a tunnel between them.
pub fn bridge(
    topology: Topology,
    selection: &Selection,
    segments: u32,
    twist: i32,
) -> Result<Patch, Refusal> {
    let mesh = topology.mesh;
    let segments = segments.clamp(1, 1000) as usize;
    let inside = selection.faces(topology);
    let removed = flagged(&inside);
    let directed = if removed.is_empty() {
        open_edges(topology, selection)
    } else {
        let corners = removed.iter().flat_map(|f| mesh.face_range(*f));
        corners
            .filter(|c| {
                let twin = topology.twin(*c);
                !twin.is_some_and(|t| inside[topology.face_of(t) as usize])
            })
            .map(|c| [topology.vertex(c), topology.vertex(topology.next(c))])
            .collect()
    };
    let found = chains(directed)?;
    let [a, b] = &found[..] else {
        return Err(Refusal::new(
            "Select two open borders, or two separate groups of faces.",
        ));
    };
    if a.closed != b.closed {
        return Err(Refusal::new(
            "One of the borders is a ring and the other is not. Select two of the same kind.",
        ));
    }
    if (a.vertices.len() + b.vertices.len()).saturating_mul(segments * 4) > MAX_ADDED {
        return Err(TOO_MANY);
    }
    let from = &a.vertices;
    if b.vertices.iter().any(|v| from.contains(v)) {
        return Err(Refusal::new("The two borders touch each other."));
    }
    // The second border runs the other way, seen from between them.
    let mut to: Vec<u32> = b.vertices.iter().rev().copied().collect();
    if a.closed {
        let turn = best_turn(topology, from, &to) as i64 + twist as i64;
        let count = to.len() as i64;
        to.rotate_left(turn.rem_euclid(count) as usize);
    }
    let (n, m) = (from.len(), to.len());
    let spans = |count: usize| if a.closed { count } else { count - 1 };
    let mut patch = Patch {
        removed,
        ..Patch::default()
    };
    let smooth = is_smooth(topology, from);
    // Places on the second border opposite the vertices of the first.
    let opposite: Vec<Vec3> = (0..n)
        .map(|i| {
            let at = i as f32 / spans(n) as f32 * spans(m) as f32;
            let whole = (at.floor() as usize).min(m - 1);
            let next = if a.closed {
                (whole + 1) % m
            } else {
                (whole + 1).min(m - 1)
            };
            mesh.position(to[whole])
                .lerp(mesh.position(to[next]), at - whole as f32)
        })
        .collect();
    let first = mesh.vertex_count() as u32;
    let mut row = from.clone();
    for segment in 1..segments {
        let share = segment as f32 / segments as f32;
        let new: Vec<u32> = (0..n)
            .map(|i| {
                let place = mesh.position(from[i]).lerp(opposite[i], share);
                patch.vertices.push(place);
                first + patch.vertices.len() as u32 - 1
            })
            .collect();
        band(topology, &row, &new, a.closed, smooth, &mut patch.faces);
        row = new;
    }
    band(topology, &row, &to, a.closed, smooth, &mut patch.faces);
    let count = mesh.face_count() as u32;
    patch.picked = Picked::Faces((count..count + patch.faces.len() as u32).collect());
    Ok(patch)
}

/// Turn of the second ring for which the rings lie closest to each other.
fn best_turn(topology: Topology, from: &[u32], to: &[u32]) -> usize {
    let (n, m) = (from.len(), to.len());
    // Enough points to tell the turns apart, whatever the size of the rings.
    let samples = n.min(128);
    let cost = |turn: usize| -> f64 {
        (0..samples)
            .map(|k| {
                let i = k * n / samples;
                let j = (i * m / n + turn) % m;
                let (a, b) = (
                    topology.mesh.position(from[i]),
                    topology.mesh.position(to[j]),
                );
                a.as_dvec3().distance_squared(b.as_dvec3())
            })
            .sum()
    };
    let costs: Vec<f64> = (0..m).map(cost).collect();
    let best = |a: &usize, b: &usize| costs[*a].total_cmp(&costs[*b]);
    (0..m).min_by(best).unwrap_or(0)
}

/// Faces between two rows of vertices that run side by side.
fn band(
    topology: Topology,
    from: &[u32],
    to: &[u32],
    closed: bool,
    smooth: bool,
    out: &mut Vec<NewFace>,
) {
    let spans = |row: &[u32]| if closed { row.len() } else { row.len() - 1 };
    let (n, m) = (spans(from), spans(to));
    let (mut i, mut j) = (0, 0);
    while i < n || j < m {
        let a = [from[i % from.len()], from[(i + 1) % from.len()]];
        let b = [to[j % to.len()], to[(j + 1) % to.len()]];
        let ahead = (i + 1) as f64 / n as f64 - (j + 1) as f64 / m as f64;
        let near = ahead.abs() <= 0.5 / n.max(m) as f64;
        let vertices: &[u32] = if i < n && j < m && near {
            (i, j) = (i + 1, j + 1);
            &[a[0], a[1], b[1], b[0]]
        } else if j == m || i < n && ahead < 0.0 {
            i += 1;
            &[a[0], a[1], b[0]]
        } else {
            j += 1;
            &[a[0], b[1], b[0]]
        };
        out.push(new_face(topology, vertices, smooth));
    }
}

/// Close holes with a face each. A chain of open edges is closed by the straight
/// line between its ends, and two single edges by the face between them.
pub fn fill(topology: Topology, selection: &Selection) -> Result<Patch, Refusal> {
    let mut directed = open_edges(topology, selection);
    if let [[start, end]] = directed[..] {
        // One edge stands for the hole it belongs to.
        let mut at = end;
        while at != start {
            let into = topology
                .vertex_corners(at)
                .iter()
                .map(|c| topology.previous(*c));
            let mut open = into.filter(|c| topology.is_border(topology.edge_of(*c)));
            let (Some(corner), None) = (open.next(), open.next()) else {
                return Err(Refusal::new(
                    "This hole touches another one at a corner. Select all of its edges.",
                ));
            };
            let to = topology.vertex(corner);
            directed.push([at, to]);
            at = to;
        }
    }
    let found = chains(directed)?;
    if let [a, b] = &found[..]
        && a.vertices.len() == 2
        && b.vertices.len() == 2
    {
        return bridge(topology, selection, 1, 0);
    }
    let useful: Vec<Chain> = found.into_iter().filter(|c| c.vertices.len() > 2).collect();
    if useful.is_empty() {
        return Err(Refusal::new(
            "Select the open edges around a hole to fill it.",
        ));
    }
    let faces: Vec<NewFace> = useful
        .iter()
        .map(|chain| {
            new_face(
                topology,
                &chain.vertices,
                is_smooth(topology, &chain.vertices),
            )
        })
        .collect();
    let count = topology.mesh.face_count() as u32;
    Ok(Patch {
        picked: Picked::Faces((count..count + faces.len() as u32).collect()),
        faces,
        ..Patch::default()
    })
}
