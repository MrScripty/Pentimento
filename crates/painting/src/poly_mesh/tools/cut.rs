//! Cuts that follow the faces: loops, subdivision and connected vertices.

use super::radial;
use super::{MAX_ADDED, NO_EDGES, NOTHING, TOO_MANY, flagged};
use crate::poly_mesh::links::Topology;
use crate::poly_mesh::pieces::Pieces;
use crate::poly_mesh::select::edge_ring;
use crate::poly_mesh::{Corner, NewFace, Patch, Picked, Refusal, Selection};
use glam::{Vec2, Vec3};
use std::collections::HashMap;

/// Places of `cuts` loops as shares of the way along an edge. `slide` goes from -1 to
/// 1 and moves them all towards one end.
fn shares(cuts: u32, slide: f32) -> Vec<f32> {
    let gap = 1.0 / (cuts + 1) as f32;
    let slide = slide.clamp(-0.999, 0.999) * gap;
    (1..=cuts).map(|i| i as f32 * gap + slide).collect()
}

/// The lines that [`loop_cut`] would draw, for showing them before the cut.
pub fn loop_lines(topology: Topology, edge: u32, cuts: u32, slide: f32) -> Vec<[Vec3; 2]> {
    let ring = edge_ring(topology, edge);
    let count = ring.rails.len();
    let point = |rail: usize, share: f32| {
        let [a, b] = ring.rails[rail % count].map(|v| topology.mesh.position(v));
        a.lerp(b, share)
    };
    let spans = if ring.closed { count } else { count - 1 };
    shares(cuts, slide)
        .into_iter()
        .flat_map(|share| {
            let point = &point;
            (0..spans).map(move |i| [point(i, share), point(i + 1, share)])
        })
        .collect()
}

/// Cut a strip of four-sided faces lengthwise, starting from one of the edges between
/// them. Faces at the ends of the strip get the new vertices, too.
pub fn loop_cut(topology: Topology, edge: u32, cuts: u32, slide: f32) -> Result<Patch, Refusal> {
    let ring = edge_ring(topology, edge);
    if ring.corners.is_empty() {
        return Err(Refusal::new(
            "A loop runs across four-sided faces. There is none beside this edge.",
        ));
    }
    if ring.rails.len().saturating_mul(cuts as usize * 6) > MAX_ADDED {
        return Err(TOO_MANY);
    }
    let shares = shares(cuts.max(1), slide);
    let mut pieces = Pieces::new(topology);
    let rails: Vec<Vec<u32>> = ring
        .rails
        .iter()
        .map(|&[a, b]| {
            let edge = topology.edge_between(a, b).expect("rail of the mesh");
            let forward = topology.ends(edge)[0] == a;
            let split =
                |share: &f32| pieces.split_edge(edge, if forward { *share } else { 1.0 - share });
            shares.iter().map(split).collect()
        })
        .collect();
    let mut picked = Vec::with_capacity(ring.corners.len() * shares.len());
    for (i, &corner) in ring.corners.iter().enumerate() {
        let face = topology.face_of(corner);
        let (from, to) = (&rails[i], &rails[(i + 1) % rails.len()]);
        for (&from, &to) in from.iter().zip(to) {
            pieces.split_face(face, from, to, &[]);
            picked.push([from, to]);
        }
    }
    Ok(pieces.finish(Picked::Edges(picked)))
}

/// Cut every selected edge into `cuts + 1` parts and the faces between them.
pub fn subdivide(topology: Topology, selection: &Selection, cuts: u32) -> Result<Patch, Refusal> {
    let edges = selection.edges(topology);
    let split = flagged(&edges);
    if split.is_empty() {
        return Err(NO_EDGES);
    }
    let cuts = cuts.clamp(1, 100);
    let whole = flagged(&selection.faces(topology));
    let corners: usize = whole.iter().map(|f| topology.mesh.face(*f).len()).sum();
    let steps = cuts as usize + 1;
    if (corners.saturating_mul(steps * steps)).max(split.len().saturating_mul(4 * steps))
        > MAX_ADDED
    {
        return Err(TOO_MANY);
    }
    let shares = shares(cuts, 0.0);
    let mut pieces = Pieces::new(topology);
    let mut on_edge: HashMap<u32, Vec<u32>> = HashMap::with_capacity(split.len());
    for &edge in &split {
        let vertices = shares.iter().map(|share| pieces.split_edge(edge, *share));
        on_edge.insert(edge, vertices.collect());
    }
    let mut touched: Vec<u32> = split.iter().flat_map(|e| topology.edge_faces(*e)).collect();
    touched.sort_unstable();
    touched.dedup();
    let mut lines = Vec::new();
    for face in touched {
        let range = topology.mesh.face_range(face);
        // New vertices of each side in the direction of the face.
        let sides: Vec<Option<Vec<u32>>> = range
            .clone()
            .map(|corner| {
                let edge = topology.edge_of(corner);
                let mut vertices = on_edge.get(&edge)?.clone();
                if topology.ends(edge)[0] != topology.vertex(corner) {
                    vertices.reverse();
                }
                Some(vertices)
            })
            .collect();
        let count = sides.iter().flatten().count();
        if count == sides.len() {
            let sides: Vec<Vec<u32>> = sides.into_iter().flatten().collect();
            let new = whole_face(&mut pieces, face, &sides);
            pieces.replace(face, new);
            continue;
        }
        if sides.len() > 4 {
            continue;
        }
        let mut join = |from: &[u32], to: &[u32]| {
            for (&a, &b) in from.iter().zip(to.iter().rev()) {
                if pieces.split_face(face, a, b, &[]) {
                    lines.push([a, b]);
                }
            }
        };
        let side = |i: usize| sides[i % sides.len()].as_deref();
        let opposite = (0..2).find_map(|i| (sides.len() == 4).then(|| side(i).zip(side(i + 2)))?);
        if let Some((a, b)) = opposite {
            join(a, b);
        } else if let Some((a, b)) = (0..sides.len()).find_map(|i| side(i).zip(side(i + 1))) {
            join(a, b);
        }
    }
    if whole.is_empty() {
        for edge in &split {
            let [a, b] = topology.ends(*edge);
            let mut chain = vec![a];
            chain.extend(&on_edge[edge]);
            chain.push(b);
            lines.extend(chain.windows(2).map(|w| [w[0], w[1]]));
        }
        return Ok(pieces.finish(Picked::Edges(lines)));
    }
    Ok(pieces.finish_with_faces(&whole))
}

/// Faces for one whose sides are all cut alike.
fn whole_face(pieces: &mut Pieces, face: u32, sides: &[Vec<u32>]) -> Vec<NewFace> {
    let topology = pieces.topology;
    let mesh = topology.mesh;
    let corners = mesh.face(face);
    let smooth = mesh.smooth(face);
    let steps = sides[0].len() + 1;
    // Vertices along a side, from corner to corner.
    let along = |side: usize, i: usize| match i {
        0 => corners[side % corners.len()].vertex,
        i if i == steps => corners[(side + 1) % corners.len()].vertex,
        i => sides[side % corners.len()][i - 1],
    };
    let points: Vec<Vec3> = mesh.points(face).collect();
    let uvs: Vec<Vec2> = corners.iter().map(|c| c.uv).collect();
    let share = |i: usize| i as f32 / steps as f32;
    let mut out = Vec::new();
    let mut emit = |outline: &[(u32, Vec2, Option<usize>)]| {
        let corners = outline
            .iter()
            .map(|&(vertex, uv, side)| Corner {
                vertex,
                uv,
                hard: side.is_some_and(|side| corners[side].hard),
            })
            .collect();
        out.push(NewFace { corners, smooth });
    };
    match corners.len() {
        3 => {
            let mut rows: Vec<Vec<u32>> = Vec::with_capacity(steps + 1);
            for row in 0..=steps {
                // Row 0 is the first side; the last is the third corner alone.
                let last = steps - row;
                let ends = (along(2, steps - row), along(1, row));
                let mut line = Vec::with_capacity(last + 1);
                for i in 0..=last {
                    line.push(if row == 0 {
                        along(0, i)
                    } else if i == 0 {
                        ends.0
                    } else if i == last {
                        ends.1
                    } else {
                        let (u, v) = (share(i), share(row));
                        let place = points[0] * (1.0 - u - v) + points[1] * u + points[2] * v;
                        pieces.add_vertex(place)
                    });
                }
                rows.push(line);
            }
            let uv = |row: usize, i: usize| {
                let (u, v) = (share(i), share(row));
                uvs[0] * (1.0 - u - v) + uvs[1] * u + uvs[2] * v
            };
            for row in 0..steps {
                let last = steps - row;
                for i in 0..last {
                    let bottom = (row == 0).then_some(0);
                    let right = (i + 1 == last).then_some(1);
                    let left = (i == 0).then_some(2);
                    emit(&[
                        (rows[row][i], uv(row, i), bottom),
                        (rows[row][i + 1], uv(row, i + 1), right),
                        (rows[row + 1][i], uv(row + 1, i), left),
                    ]);
                    if i + 1 < last {
                        emit(&[
                            (rows[row][i + 1], uv(row, i + 1), None),
                            (rows[row + 1][i + 1], uv(row + 1, i + 1), None),
                            (rows[row + 1][i], uv(row + 1, i), None),
                        ]);
                    }
                }
            }
        }
        4 => {
            let mut rows: Vec<Vec<u32>> = Vec::with_capacity(steps + 1);
            for row in 0..=steps {
                let line = (0..=steps).map(|i| {
                    if row == 0 {
                        along(0, i)
                    } else if row == steps {
                        along(2, steps - i)
                    } else if i == 0 {
                        along(3, steps - row)
                    } else if i == steps {
                        along(1, row)
                    } else {
                        let low = points[0].lerp(points[1], share(i));
                        let high = points[3].lerp(points[2], share(i));
                        pieces.add_vertex(low.lerp(high, share(row)))
                    }
                });
                rows.push(line.collect());
            }
            let uv = |row: usize, i: usize| {
                let low = uvs[0].lerp(uvs[1], share(i));
                low.lerp(uvs[3].lerp(uvs[2], share(i)), share(row))
            };
            for row in 0..steps {
                for i in 0..steps {
                    emit(&[
                        (rows[row][i], uv(row, i), (row == 0).then_some(0)),
                        (
                            rows[row][i + 1],
                            uv(row, i + 1),
                            (i + 1 == steps).then_some(1),
                        ),
                        (
                            rows[row + 1][i + 1],
                            uv(row + 1, i + 1),
                            (row + 1 == steps).then_some(2),
                        ),
                        (rows[row + 1][i], uv(row + 1, i), (i == 0).then_some(3)),
                    ]);
                }
            }
        }
        n => {
            let places = grids(&points, steps);
            let maps = grids(&uvs, steps);
            let mut inner: HashMap<radial::Place, u32> = HashMap::new();
            for outline in radial::faces(n, steps) {
                let on_side = |a: radial::Place, b: radial::Place| {
                    // Both on the side that starts at a corner, or on the one before.
                    let sides = |(i, a, b): radial::Place| {
                        let own = (b == 0).then_some(i);
                        let before = (a == 0).then_some((i + n - 1) % n);
                        [own, before]
                    };
                    let b = sides(b);
                    sides(a)
                        .into_iter()
                        .flatten()
                        .find(|s| b.contains(&Some(*s)))
                };
                let list: Vec<_> = (0..outline.len())
                    .map(|k| {
                        let place = outline[k];
                        let (i, a, b) = place;
                        let vertex = if b == 0 {
                            along(i, a)
                        } else if a == 0 {
                            along(i + n - 1, steps - b)
                        } else {
                            *inner
                                .entry(place)
                                .or_insert_with(|| pieces.add_vertex(places[i][a][b]))
                        };
                        let next = outline[(k + 1) % outline.len()];
                        (vertex, maps[i][a][b], on_side(place, next))
                    })
                    .collect();
                emit(&list);
            }
        }
    }
    out
}

/// Even places between the corners of a polygon for each square of a radial patch.
fn grids<T: radial::Blend>(corners: &[T], steps: usize) -> Vec<Vec<Vec<T>>> {
    let n = corners.len();
    let between = |a: T, b: T, t: f32| a + (b - a) * t;
    let point = |side: usize, t: f32| between(corners[side], corners[(side + 1) % n], t);
    let sides: Vec<Vec<T>> = (0..n)
        .map(|side| {
            (0..=steps)
                .map(|i| point(side, i as f32 / steps as f32))
                .collect()
        })
        .collect();
    let mut sum = corners[0];
    for corner in &corners[1..] {
        sum = sum + *corner;
    }
    let mean = sum * (1.0 / n as f32);
    radial::fill(
        &sides,
        |side, t| point(side, t * 0.5),
        |side, s, t| {
            let ahead = point(side, 0.5);
            let back = point((side + n - 1) % n, 0.5);
            between(between(corners[side], ahead, s), between(back, mean, s), t)
        },
    )
}

/// Cut faces between their selected vertices.
pub fn connect(topology: Topology, selection: &Selection) -> Result<Patch, Refusal> {
    let vertices = selection.vertices(topology);
    if selection.is_empty() {
        return Err(NOTHING);
    }
    let faces = super::faces_at(topology, flagged(&vertices));
    let mut pieces = Pieces::new(topology);
    let mut picked = Vec::new();
    for face in faces {
        let on: Vec<u32> = topology
            .mesh
            .face(face)
            .iter()
            .map(|c| c.vertex)
            .filter(|v| vertices[*v as usize])
            .collect();
        for (i, &from) in on.iter().enumerate() {
            let to = on[(i + 1) % on.len()];
            // Two vertices need one cut, not one in each direction.
            if on.len() == 2 && i == 1 || topology.edge_between(from, to).is_some() {
                continue;
            }
            if pieces.split_face(face, from, to, &[]) {
                picked.push([from, to]);
            }
        }
    }
    if picked.is_empty() {
        return Err(Refusal::new(
            "Select vertices that lie on the same face but not next to each other.",
        ));
    }
    Ok(pieces.finish(Picked::Edges(picked)))
}
