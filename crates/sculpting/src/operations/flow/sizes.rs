//! How long the edges of the result shall be at every place.

use super::lines::Kind;
use super::original::Source;
use super::prepare::{Base, CURVE_STEP, follow_surface};
use super::{FlowSettings, GuideCurve};
use crate::operations::nearest::Nearest;
use crate::trimesh::area_normal;
use glam::Vec3;
use rayon::prelude::*;
use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashMap};

/// Largest change of the edge length from one edge to the next. Every row that ends
/// between small and large faces costs two irregular vertices, and more rows end at once
/// where sizes change fast.
pub(super) const GRADE: f32 = 0.2;
/// Bends below this are flat, in radians per edge. Rounding makes some of nothing.
const FLAT: f32 = 1e-3;
/// Size at sharp edges against the usual one, if faces shall be smaller there.
const AT_EDGES: f32 = 0.5;
/// How much of the size a full mask takes away.
const IN_MASK: f32 = 0.45;

/// Sizes for a wanted number of faces: 1 on average, smaller where the surface bends.
/// `None` if all are the same.
pub(super) fn by_bends(
    base: &Base,
    settings: &FlowSettings,
    guides: &[GuideCurve],
) -> Option<Vec<f32>> {
    let adapt = settings.adapt.clamp(0.0, 1.0);
    let special = finer_places(base, settings);
    if adapt == 0.0 && special.is_none() {
        return None;
    }
    let most = 1.0 + (settings.largest.max(1.0) - 1.0) * adapt;
    let mut wanted = vec![1.0; base.mesh.vertex_count()];
    if adapt > 0.0 {
        let bending = base.bending.get_or_init(|| bending(base));
        // The bend that the smallest faces are for. Weighting by the bend itself finds it
        // however little of the surface bends, and single peaks do not count much.
        let areas = areas(base);
        let sums = bending
            .iter()
            .zip(&areas)
            .fold([0.0f64; 2], |sums, (b, area)| {
                let b = f64::from(*b);
                let part = b * b * f64::from(*area);
                [sums[0] + part * b, sums[1] + part]
            });
        let strong = (sums[0] / sums[1].max(f64::MIN_POSITIVE)) as f32;
        for (size, bend) in wanted.iter_mut().zip(bending) {
            *size = (strong / bend.max(FLAT)).powf(adapt).clamp(1.0, most);
        }
    }
    if let Some(special) = special {
        for (size, share) in wanted.iter_mut().zip(special) {
            // At a sharp edge as small as at the strongest bend.
            *size = match share < 0.0 {
                true => size.min(1.0).min(most * AT_EDGES),
                false => *size * share,
            };
        }
    }
    limit_at_guides(base, guides, &mut wanted);
    Some(normalized(base, wanted))
}

/// Sizes for faces that stay within a distance of the original, as far as its bends tell,
/// and the largest that any may get.
pub(super) fn by_distance(
    base: &Base,
    distance: f32,
    settings: &FlowSettings,
    guides: &[GuideCurve],
) -> (Vec<f32>, f32) {
    // The middle of a face with the side `s` lies `bend * s * s / 4` off a ball.
    let needed = |bend: f32| 2.0 * (distance / bend.max(1e-6)).sqrt();
    let bends = base.bends.iter().map(|bend| bend.most);
    let least = needed(bends.clone().fold(0.0, f32::max).min(1.5));
    let most = largest(base, least, settings);
    let mut wanted: Vec<f32> = bends.map(|bend| needed(bend).clamp(least, most)).collect();
    if let Some(special) = finer_places(base, settings) {
        for (size, share) in wanted.iter_mut().zip(special) {
            *size *= if share < 0.0 { AT_EDGES } else { share };
        }
    }
    limit_at_guides(base, guides, &mut wanted);
    (graded(base, wanted), most)
}

/// The largest faces beside others of the size `least`. No face reaches over a large part
/// of the object.
fn largest(base: &Base, least: f32, settings: &FlowSettings) -> f32 {
    const LEAST_FACES: f32 = 150.0;
    let whole = (1.0 / LEAST_FACES).sqrt() / base.source.unit;
    (least * settings.largest.max(1.0)).min(whole.max(least))
}

/// Change sizes after a try: `error` is the distance found around each vertex. With
/// `loosen` faces may also get larger, up to `most`, where that leaves room.
pub(super) fn corrected(
    base: &Base,
    sizes: &[f32],
    errors: &[f32],
    distance: f32,
    loosen: bool,
    most: f32,
) -> Vec<f32> {
    let changed = sizes.iter().zip(errors).map(|(size, error)| {
        let room = 0.7 * distance / error.max(1e-9);
        let change = match room {
            // Where the shape turns within a face the distance shrinks only as fast as
            // the face, not with its square as on a ball.
            room if room < 0.82 => room.powf(0.8).max(0.3),
            room if loosen => room.sqrt().min(1.3),
            _ => 1.0,
        };
        (size * change).min(most)
    });
    graded(base, changed.collect())
}

/// By vertex the share of the usual size where faces shall be smaller, or -1 on a sharp
/// edge. `None` if there is no such place.
fn finer_places(base: &Base, settings: &FlowSettings) -> Option<Vec<f32>> {
    let masked = settings.finer_in_mask && base.source.is_masked();
    let count = base.mesh.vertex_count();
    let sharp = |v: u32| {
        let mut around = base.lines.around(v).iter();
        around.any(|(_, kind)| *kind == Kind::Sharp)
    };
    let edges = settings.finer_at_edges && (0..count as u32).any(sharp);
    if !masked && !edges {
        return None;
    }
    let share = |v: usize| {
        if edges && sharp(v as u32) {
            return -1.0;
        }
        if !masked || base.closing[v] {
            return 1.0;
        }
        let [at, normal] = [base.mesh.positions[v], base.mesh.normals[v]];
        1.0 - IN_MASK * base.source.masked_at(at, normal, 2.0)
    };
    Some((0..count).into_par_iter().map(share).collect())
}

/// A row of edges can only follow a drawn line with edges short enough for its turns.
fn limit_at_guides(base: &Base, guides: &[GuideCurve], sizes: &mut [f32]) {
    /// Largest turn from one edge to the next, in radians.
    const TURN: f32 = 0.5;
    let curves = guides.iter();
    let curves = curves.filter_map(|guide| follow_surface(&base.source, &guide.points));
    let mut nearest = None;
    for curve in curves {
        let nearest = nearest.get_or_insert_with(|| {
            Nearest::new(base.mesh.positions.clone(), base.mesh.triangles.clone())
        });
        let step = (1.0 / CURVE_STEP) as usize;
        let length = curve.len() as f32 * CURVE_STEP;
        for middle in (0..curve.len()).step_by(3) {
            let [from, to] = [
                middle.saturating_sub(step),
                (middle + step).min(curve.len() - 1),
            ];
            let ways = [curve[middle] - curve[from], curve[to] - curve[middle]];
            let turn = match ways.iter().all(|way| *way != Vec3::ZERO) {
                true => {
                    ways[0].angle_between(ways[1]) / (ways[0].length() + ways[1].length()) * 2.0
                }
                false => 0.0,
            };
            let most = (TURN / turn.max(1e-3)).min(length / 4.0).max(0.4);
            let found = nearest.find(curve[middle], 2.0, |_| true);
            for v in found.map_or([0; 0].to_vec(), |f| {
                nearest.triangles()[f.triangle as usize].to_vec()
            }) {
                sizes[v as usize] = sizes[v as usize].min(most);
            }
        }
    }
}

/// Area around each vertex.
fn areas(base: &Base) -> Vec<f32> {
    let mut areas = vec![0.0f32; base.mesh.vertex_count()];
    for corners in &base.mesh.triangles {
        if corners.iter().all(|&v| !base.closing[v as usize]) {
            let area = area_normal(corners.map(|v| base.mesh.positions[v as usize])).length();
            corners
                .iter()
                .for_each(|&v| areas[v as usize] += area / 6.0);
        }
    }
    areas
}

/// About how many faces of some sizes cover the surface.
pub(super) fn count(base: &Base, sizes: &[f32]) -> f32 {
    let faces = areas(base).into_iter().zip(sizes);
    let faces = faces.map(|(area, size)| f64::from(area) / f64::from(size * size));
    faces.sum::<f64>() as f32
}

/// Sizes in the same proportion for as many faces as edges of the length 1 would make.
fn normalized(base: &Base, wanted: Vec<f32>) -> Vec<f32> {
    let areas = areas(base);
    let scale = |sizes: &[f32]| {
        let area: f64 = areas.iter().map(|area| f64::from(*area)).sum();
        let faces = areas.iter().zip(sizes);
        let faces = faces.map(|(area, size)| f64::from(*area) / f64::from(size * size));
        let scale = (faces.sum::<f64>() / area).sqrt() as f32;
        if scale.is_finite() && scale > 0.0 {
            scale
        } else {
            1.0
        }
    };
    let mut total = scale(&wanted);
    // The change from face to face can only be limited when the lengths are known, which
    // then makes more faces than thought.
    for _ in 0..5 {
        let sizes = graded(base, wanted.iter().map(|size| size * total).collect());
        let more = scale(&sizes);
        if (more - 1.0).abs() < 0.02 {
            return sizes;
        }
        total *= more;
    }
    let sizes = graded(base, wanted.iter().map(|size| size * total).collect());
    let more = scale(&sizes);
    sizes.into_iter().map(|size| size * more).collect()
}

/// Reduce sizes until neighbors differ little enough.
fn graded(base: &Base, mut sizes: Vec<f32>) -> Vec<f32> {
    let mesh = &base.mesh;
    // The smallest first: what it allows its neighbors is final then. Sizes are positive, so
    // their bits have the same order.
    let mut waiting: BinaryHeap<Reverse<(u32, u32)>> = (0..sizes.len() as u32)
        .filter(|v| !base.closing[*v as usize])
        .map(|v| Reverse((sizes[v as usize].to_bits(), v)))
        .collect();
    while let Some(Reverse((size, v))) = waiting.pop() {
        let own = sizes[v as usize];
        if size != own.to_bits() {
            continue;
        }
        mesh.for_each_outgoing(v, |edge| {
            let other = mesh.dest(edge);
            let way = mesh.positions[v as usize].distance(mesh.positions[other as usize]);
            let most = own + GRADE * way;
            if most < sizes[other as usize] {
                sizes[other as usize] = most;
                if !base.closing[other as usize] {
                    waiting.push(Reverse((most.to_bits(), other)));
                }
            }
        });
    }
    // Round off the kinks.
    for _ in 0..3 {
        let mean = |v: usize| {
            let (mut sum, mut count) = (sizes[v] * 2.0, 2.0);
            mesh.for_each_outgoing(v as u32, |edge| {
                let other = mesh.dest(edge) as usize;
                if !base.closing[other] {
                    sum += sizes[other];
                    count += 1.0;
                }
            });
            (sum / count).min(sizes[v] * 1.1)
        };
        sizes = (0..sizes.len()).into_par_iter().map(mean).collect();
    }
    sizes
}

/// How strongly the original bends around each vertex, in radians per edge of the length
/// 1. Relief that is finer than the working surface counts too.
fn bending(base: &Base) -> Vec<f32> {
    let relief = Relief::new(&base.source, base.lines.has_sharp());
    let mesh = &base.mesh;
    (0..mesh.vertex_count())
        .into_par_iter()
        .map(|v| {
            // A sharp edge has no direction of its own. Its neighbors decide.
            let ridge = base
                .lines
                .around(v as u32)
                .iter()
                .any(|(_, kind)| kind.is_ridge());
            if ridge || base.closing[v] {
                return 0.0;
            }
            relief
                .around(mesh.positions[v], mesh.normals[v])
                .max(base.bends[v].most)
        })
        .collect()
}

/// The directions of the original surface, summed in small cells.
struct Relief {
    cells: HashMap<[i32; 3], Vec<Part>>,
    sharp: bool,
}

/// What faces about one way in a cell.
#[derive(Clone, Copy)]
struct Part {
    /// Sum of the normals, as long as the areas they stand for.
    normal: Vec3,
    center: Vec3,
    area: f32,
}

impl Relief {
    const CELL: f32 = 0.7;
    const REACH: f32 = 1.05;

    fn new(source: &Source, sharp: bool) -> Self {
        let mesh = &source.original.mesh;
        let cell = |p: Vec3| (p / Self::CELL).floor().as_ivec3().to_array();
        let mut parts: Vec<([i32; 3], u8, u32)> = (0..mesh.face_count() as u32)
            .into_par_iter()
            .filter(|face| !source.is_small(*face))
            .map(|face| {
                let [a, b, c] = mesh.corners(face);
                let middle = (a + b + c) / (3.0 * source.unit);
                (cell(middle), direction(area_normal([a, b, c])), face)
            })
            .collect();
        parts.par_sort_unstable();
        let same = |a: &([i32; 3], u8, u32), b: &([i32; 3], u8, u32)| (a.0, a.1) == (b.0, b.1);
        let sums: Vec<([i32; 3], Part)> = parts
            .par_chunk_by(same)
            .map(|faces| {
                let mut part = Part {
                    normal: Vec3::ZERO,
                    center: Vec3::ZERO,
                    area: 0.0,
                };
                for (.., face) in faces {
                    let [a, b, c] = mesh.corners(*face).map(|p| p / source.unit);
                    let normal = area_normal([a, b, c]) * 0.5;
                    let area = normal.length();
                    part.normal += normal;
                    part.center += (a + b + c) / 3.0 * area;
                    part.area += area;
                }
                part.center /= part.area.max(f32::MIN_POSITIVE);
                (faces[0].0, part)
            })
            .collect();
        let mut cells: HashMap<[i32; 3], Vec<Part>> = HashMap::new();
        for (cell, part) in sums {
            cells.entry(cell).or_default().push(part);
        }
        Self { cells, sharp }
    }

    /// How much the directions differ around a place, as the bend of a cylinder on which
    /// they would differ as much.
    fn around(&self, at: Vec3, normal: Vec3) -> f32 {
        /// Beyond a sharp edge another side begins (cosine of 40 degrees).
        const SAME_SIDE: f32 = 0.766;
        let least = if self.sharp { SAME_SIDE } else { 0.0 };
        let (mut sum, mut area) = (Vec3::ZERO, 0.0);
        let from = ((at - Self::REACH) / Self::CELL).floor().as_ivec3();
        let to = ((at + Self::REACH) / Self::CELL).floor().as_ivec3();
        for x in from.x..=to.x {
            for y in from.y..=to.y {
                for z in from.z..=to.z {
                    for part in self.cells.get(&[x, y, z]).into_iter().flatten() {
                        let away = part.center.distance_squared(at) / (Self::REACH * Self::REACH);
                        if away < 1.0 && part.normal.dot(normal) > least * part.normal.length() {
                            sum += part.normal * (1.0 - away);
                            area += part.area * (1.0 - away);
                        }
                    }
                }
            }
        }
        if area <= 0.0 {
            return 0.0;
        }
        let spread = (1.0 - sum.length() / area).max(0.0);
        // Rounding makes a little of nothing.
        let spread = if spread < 1e-5 { 0.0 } else { spread };
        (12.0 * spread).sqrt() / Self::REACH
    }
}

/// One of 24 groups of directions: a side of a cube and a quarter of it.
fn direction(normal: Vec3) -> u8 {
    let axis = normal.abs().max_position();
    let [u, v] = [(axis + 1) % 3, (axis + 2) % 3];
    let bits = [normal[axis] < 0.0, normal[u] < 0.0, normal[v] < 0.0];
    bits.into_iter()
        .fold(axis as u8, |key, bit| key << 1 | u8::from(bit))
}
