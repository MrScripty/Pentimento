//! Find connected UV islands or project connected faces with similar normals.
use super::*;

pub(super) struct Chart {
    pub object: usize,
    pub faces: Vec<u32>,
    /// Coordinates in metres, normalized to the world area of the chart.
    pub triangles: Vec<Triangle>,
    pub size: DVec2,
}

const NONE: u32 = u32::MAX;

/// Weld exact copies, including vertices duplicated at normal and UV seams.
/// Authored islands additionally require identical UVs at both endpoints.
fn adjacency(mesh: &crate::shape::Surface, authored: bool) -> Vec<[u32; 3]> {
    let bits = |v: f32| if v == 0. { 0 } else { v.to_bits() };
    let mut edges = Vec::with_capacity(3 * mesh.face_count());
    for face in 0..mesh.face_count() as u32 {
        let points = mesh.face_positions(face);
        let uv = if authored {
            mesh.face_uvs(face).unwrap_or_default()
        } else {
            [Vec2::ZERO; 3]
        };
        let endpoints: [_; 3] = std::array::from_fn(|i| {
            let p = points[i];
            [p.x, p.y, p.z, uv[i].x, uv[i].y].map(bits)
        });
        for i in 0..3 {
            let (a, b) = (endpoints[i], endpoints[(i + 1) % 3]);
            edges.push(((a.min(b), a.max(b)), face, i));
        }
    }
    edges.sort_unstable_by_key(|e| e.0);
    let mut neighbors = vec![[NONE; 3]; mesh.face_count()];
    for group in edges.chunk_by(|a, b| a.0 == b.0) {
        // Non-manifold edges have no unique continuation.
        if let &[(_, a, i), (_, b, j)] = group {
            neighbors[a as usize][i] = b;
            neighbors[b as usize][j] = a;
        }
    }
    neighbors
}

fn area([a, b, c]: Triangle) -> f64 {
    (b - a).perp_dot(c - a).abs()
}

pub(super) fn valid(triangles: &[Triangle]) -> bool {
    if triangles
        .iter()
        .any(|&t| area(t) == 0. || !area(t).is_finite())
    {
        return false;
    }
    if triangles.len() < 2 {
        return true;
    }
    let mut boxes: Vec<_> = triangles
        .iter()
        .enumerate()
        .map(|(id, &[a, b, c])| (a.min(b).min(c), a.max(b).max(c), id))
        .collect();
    first_pair(&mut boxes, |a, b| overlap(triangles[a], triangles[b])).is_none()
}

fn projection(mesh: &crate::shape::Surface, faces: &[u32], normals: &[DVec3]) -> Vec<Triangle> {
    let seed = normals[faces[0] as usize].normalize();
    let mut axis = faces
        .iter()
        .map(|&i| normals[i as usize])
        .sum::<DVec3>()
        .normalize_or(seed);
    if faces
        .iter()
        .any(|&i| normals[i as usize].normalize().dot(axis) < 0.8)
    {
        axis = seed;
    }
    let (u, v) = axis.any_orthonormal_pair();
    let origin = mesh.face_positions(faces[0])[0].as_dvec3();
    faces
        .iter()
        .map(|&id| {
            mesh.face_positions(id).map(|p| {
                let p = p.as_dvec3() - origin;
                DVec2::new(p.dot(u), p.dot(v))
            })
        })
        .collect()
}

/// Keep the longest edge and a regular set of orientations as candidates
/// for a compact bounding rectangle. Never mirror an artist's island.
fn orient(triangles: &mut [Triangle], world_area: f64) -> DVec2 {
    let uv_area = triangles.iter().copied().map(area).sum::<f64>();
    let scale = (world_area / uv_area).sqrt();
    let longest = triangles
        .iter()
        .flat_map(|&[a, b, c]| [b - a, c - b, a - c])
        .max_by(|a, b| a.length_squared().total_cmp(&b.length_squared()))
        .unwrap();
    let along = DVec2::new(longest.x, -longest.y).normalize();
    let bounds = |axis: DVec2| {
        let mut min = DVec2::INFINITY;
        let mut max = DVec2::NEG_INFINITY;
        for p in triangles.iter().flatten() {
            let q = axis.rotate(*p);
            min = min.min(q);
            max = max.max(q);
        }
        (axis, min, max - min)
    };
    let (axis, min, extent) = (0..12)
        .map(|i| DVec2::from_angle(i as f64 * std::f64::consts::FRAC_PI_2 / 12.))
        .chain([along])
        .map(bounds)
        .min_by(|a, b| a.2.element_product().total_cmp(&b.2.element_product()))
        .unwrap();
    let rotate = extent.y > extent.x;
    for p in triangles.iter_mut().flatten() {
        let q = axis.rotate(*p) - min;
        *p = if rotate {
            DVec2::new(extent.y - q.y, q.x)
        } else {
            q
        } * scale;
    }
    if rotate {
        DVec2::new(extent.y, extent.x) * scale
    } else {
        extent * scale
    }
}

fn groups(
    mesh: &crate::shape::Surface,
    object: usize,
    normals: &[DVec3],
    authored: bool,
) -> Option<Vec<Chart>> {
    let links = adjacency(mesh, authored);
    let mut taken = vec![false; links.len()];
    let mut charts = Vec::new();
    for seed in 0..links.len() {
        if taken[seed] {
            continue;
        }
        let direction = normals[seed].normalize();
        // Tighten the projection cone on folds, with one face as the final
        // fallback. This keeps well-behaved connected regions intact.
        for cosine in [0.84, 0.965, 0.999, 2.] {
            let mut faces = vec![seed as u32];
            taken[seed] = true;
            let mut i = 0;
            while i < faces.len() {
                let current = faces[i] as usize;
                for &next in &links[current] {
                    if next == NONE || taken[next as usize] {
                        continue;
                    }
                    let n = normals[next as usize].normalize();
                    if authored
                        || (n.dot(direction) >= cosine
                            && n.dot(normals[current].normalize()) >= 0.75)
                    {
                        faces.push(next);
                        taken[next as usize] = true;
                    }
                }
                i += 1;
            }
            let mut triangles = if authored {
                faces
                    .iter()
                    .map(|&id| {
                        mesh.face_uvs(id)
                            .unwrap_or_default()
                            .map(|uv| uv.as_dvec2())
                    })
                    .collect()
            } else {
                projection(mesh, &faces, normals)
            };
            if !valid(&triangles) {
                if authored || faces.len() == 1 {
                    return None;
                }
                for f in faces {
                    taken[f as usize] = false;
                }
                continue;
            }
            let world_area = faces
                .iter()
                .map(|&i| normals[i as usize].length())
                .sum::<f64>();
            let size = orient(&mut triangles, world_area);
            charts.push(Chart {
                object,
                faces,
                triangles,
                size,
            });
            break;
        }
    }
    Some(charts)
}

pub(super) fn make(
    g: &Geometry,
    object: usize,
    mode: AtlasMode,
) -> Result<(Vec<Chart>, bool), String> {
    let mesh = &g.surface;
    let mut normals = Vec::with_capacity(mesh.face_count());
    for face in 0..mesh.face_count() as u32 {
        let [a, b, c] = mesh.face_positions(face);
        if (b - a).cross(c - a).try_normalize().is_none() {
            return Err(format!(
                "Degenerate atlas geometry on object {} face {face}",
                g.id
            ));
        }
        let [a, b, c] = [a, b, c].map(|p| p.as_dvec3());
        normals.push((b - a).cross(c - a));
    }
    if mode != AtlasMode::Generate
        && mesh.face_uvs(0).is_some()
        && let Some(charts) = groups(mesh, object, &normals, true)
    {
        return Ok((charts, false));
    }
    if mode == AtlasMode::Preserve {
        return Err(format!(
            "Object {} has missing, degenerate or overlapping UVs within an island",
            g.id
        ));
    }
    groups(mesh, object, &normals, false)
        .map(|charts| (charts, true))
        .ok_or_else(|| format!("Cannot project atlas charts for object {}", g.id))
}
