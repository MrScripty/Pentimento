//! Rebuilding a surface from even four-sided faces whose edges follow its shape.
//!
//! - `prepare`: a working surface of suitable triangles, with borders, sharp edges and
//!   drawn guides along its edges
//! - `lines`: those borders, sharp edges and guides
//! - `field`: direction and place of the new edges at every vertex
//! - `extract`: merging the working surface to the vertices of the result
//! - `polygons`: pairing triangles and making the faces regular
//! - `nearest`: finding the original surface again
//! - `specks`: parts that are too small for faces of the wanted size

mod extract;
mod field;
mod lines;
mod nearest;
mod polygons;
mod prepare;
mod specks;

use super::{MOST_FACES, OperationError, rebuild};
use crate::chunking::{ChunkedMesh, NO_DIAGONAL, SurfaceMesh};
use crate::trimesh::NONE;
use field::{Bend, Field};
use glam::Vec3;
use lines::Kind;
use polygons::Polygons;
use prepare::Work;
use rayon::prelude::*;
use std::collections::HashSet;

/// Fewest and most four-sided faces that can be asked for. Of large numbers the memory
/// decides.
pub const FLOW_FACES: std::ops::RangeInclusive<usize> = 50..=MOST_FACES / 2;
/// Memory for each of them while they are made, besides the surface itself.
const WORK_BYTES: u64 = 2500;
/// Largest difference between the wanted and the made number of faces that is good
/// enough, as a share.
const COUNT_TOLERANCE: f32 = 0.06;
/// Results with fewer faces are counted in their final form.
const SMALL: usize = 3000;
/// Why a surface could not be made, and what helps.
const TOO_SMALL: &str = "parts of the object are too thin or too small for faces of this \
                         size. Ask for more faces";

/// A line on the surface that edges should run along.
#[derive(Debug, Clone, PartialEq)]
pub struct GuideCurve {
    /// Points in the space of the mesh.
    pub points: Vec<Vec3>,
    /// How far around the line the edges turn toward its direction, in edge lengths
    /// of the result.
    pub radius: f32,
    /// How much they turn, from 0 to 1. Edges on the line itself always follow it.
    pub strength: f32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FlowSettings {
    /// Wanted number of four-sided faces.
    pub faces: usize,
    /// How much the edges turn into the directions in which the surface bends, from
    /// 0 to 1.
    pub curvature: f32,
    /// How much smaller faces get where the surface bends, from 0 to 1.
    pub adapt: f32,
    /// Smaller faces where the surface is masked.
    pub finer_in_mask: bool,
    /// Keep edges at which the surface turns sharply.
    pub sharp_edges: bool,
}

impl Default for FlowSettings {
    fn default() -> Self {
        Self {
            faces: 10_000,
            curvature: 0.5,
            adapt: 0.0,
            finer_in_mask: false,
            sharp_edges: true,
        }
    }
}

/// Rebuild a surface from about the wanted number of faces. Four-sided faces are kept
/// as pairs of triangles; see [`SurfaceMesh::polygons`].
pub fn flow(
    mesh: &ChunkedMesh,
    settings: &FlowSettings,
    guides: &[GuideCurve],
) -> Result<ChunkedMesh, OperationError> {
    let mut surface = mesh.surface();
    surface.uvs = Vec::new();
    let area = area(&surface);
    if !(area > 0.0 && area.is_finite()) {
        return Err(OperationError::Empty);
    }
    let faces = settings.faces.clamp(*FLOW_FACES.start(), *FLOW_FACES.end());
    painting::memory::room_for(faces as u64 * WORK_BYTES).map_err(OperationError::Memory)?;
    // Everything below is measured in edge lengths of the result.
    let size = (area / faces as f64).sqrt() as f32;
    let center = (mesh.bounds.min + mesh.bounds.max) * 0.5;
    if !(size > 0.0 && center.is_finite() && (1.0 / size).is_finite()) {
        return Err(OperationError::Empty);
    }
    let inward = |p: Vec3| (p - center) / size;
    surface
        .positions
        .par_iter_mut()
        .for_each(|p| *p = inward(*p));
    let specks = specks::take(&mut surface)?;
    if surface.triangles.is_empty() {
        return Err(OperationError::Invalid(TOO_SMALL.into()));
    }
    let guides: Vec<GuideCurve> = guides
        .iter()
        .filter(|guide| guide.points.iter().all(|p| p.is_finite()))
        .map(|guide| GuideCurve {
            points: guide.points.iter().map(|p| inward(*p)).collect(),
            ..guide.clone()
        })
        .collect();

    let adapts = settings.adapt > 0.0 || settings.finer_in_mask;
    let detail = if adapts { 0.75 } else { 1.0 };
    let mut work = prepare::prepare(surface, &guides, settings.sharp_edges, detail)?;
    let bends = field::bends(&work);
    let sizes = sizes(&work, &bends, settings);
    let directions = preferred(&work, &bends, settings.curvature);
    let mut field = Field::new(&work, &sizes, &directions);
    let mut best: Option<(f32, f32, Polygons)> = None;
    let mut length = 1.0;
    for _ in 0..3 {
        field.arrange(length);
        let mut polygons = Polygons::pair(extract::extract(&work, &field));
        // A small surface loses a larger share of its faces below, but takes no time.
        if faces < SMALL {
            polygons.improve(&work);
        }
        let ratio = polygons.expected_count() / faces as f32;
        let off = ratio.max(1e-3).ln().abs();
        if best.as_ref().is_none_or(|(least, ..)| off < *least) {
            best = Some((off, length, polygons));
        }
        if off < COUNT_TOLERANCE {
            break;
        }
        length *= ratio.sqrt().clamp(0.5, 2.0);
    }
    let (_, length, polygons) = best.ok_or(OperationError::Empty)?;
    let mut made = finish(&work, polygons);
    // Whether a face cannot be unfolded depends on where the grid happens to lie, and on
    // sharp edges too close to each other. Those are given up there.
    for nudge in [0.97, 1.03, 0.94, 1.06] {
        let Err(unmade) = &made else {
            break;
        };
        if work.lines.drop_sharp(&unmade.places, &work.mesh.positions) {
            field = Field::new(&work, &sizes, &directions);
        }
        field.arrange(length * nudge);
        made = finish(&work, Polygons::pair(extract::extract(&work, &field)));
    }
    let mut surface = made.map_err(|unmade| unmade.reason)?;
    if let Some(specks) = specks {
        specks::put_back(&mut surface, specks);
    }
    let outward = |p: Vec3| p * size + center;
    surface
        .positions
        .par_iter_mut()
        .for_each(|p| *p = outward(*p));
    surface.refresh_normals();
    let (mut result, _) = rebuild(surface, &mesh.config)?;
    result.uv_layout = mesh.uv_layout;
    Ok(result)
}

fn area(surface: &SurfaceMesh) -> f64 {
    let area = |corners: &[u32; 3]| {
        let [a, b, c] = corners.map(|v| surface.positions[v as usize].as_dvec3());
        (b - a).cross(c - a).length() * 0.5
    };
    surface.triangles.par_iter().map(area).sum()
}

/// Wanted edge length at every vertex, 1 on average over the faces.
fn sizes(work: &Work, bends: &[Bend], settings: &FlowSettings) -> Vec<f32> {
    /// Largest change of size from one face to the next.
    const GRADE: f32 = 0.25;
    let mesh = &work.mesh;
    let count = mesh.vertex_count();
    let mut sizes = vec![1.0f32; count];
    let adapt = settings.adapt.clamp(0.0, 1.0);
    let masked = settings.finer_in_mask && !work.mask.is_empty();
    if adapt == 0.0 && !masked {
        return sizes;
    }
    sizes = (0..count)
        .into_par_iter()
        .map(|v| {
            // An edge should turn by about a fifth of a radian.
            let wanted = (0.2 / bends[v].most.max(1e-3)).clamp(0.45, 1.6);
            let mut size = wanted.powf(adapt);
            if masked && !work.closing[v] {
                size *= 1.0 - 0.45 * masked_at(work, mesh.positions[v], mesh.normals[v]);
            }
            size
        })
        .collect();
    for _ in 0..12 {
        sizes = (0..count)
            .into_par_iter()
            .map(|v| {
                let mut size = sizes[v];
                mesh.for_each_outgoing(v as u32, |edge| {
                    let other = mesh.dest(edge) as usize;
                    if !work.closing[other] {
                        let way = mesh.positions[v].distance(mesh.positions[other]);
                        size = size.min(sizes[other] + GRADE * way);
                    }
                });
                size
            })
            .collect();
    }
    let mut total = 0.0f64;
    let mut faces = 0.0f64;
    for corners in &mesh.triangles {
        if work.is_surface(*corners) {
            let [a, b, c] = corners.map(|v| mesh.positions[v as usize]);
            let area = f64::from((b - a).cross(c - a).length() * 0.5);
            let size = corners.iter().map(|&v| sizes[v as usize]).sum::<f32>() / 3.0;
            total += area;
            faces += area / f64::from(size * size);
        }
    }
    let scale = (faces / total).sqrt() as f32;
    if scale.is_finite() && scale > 0.0 {
        sizes.iter_mut().for_each(|size| *size *= scale);
    }
    sizes
}

/// Protection of the original surface at a place.
fn masked_at(work: &Work, at: Vec3, normal: Vec3) -> f32 {
    let found = work.original.facing(at, normal, 2.0);
    found.map_or(0.0, |found| {
        let corners = work.original.triangle(found.triangle);
        Vec3::from_array(corners.map(|v| work.mask[v as usize])).dot(found.weights)
    })
}

/// The direction each vertex prefers, from the guides around it and from the way the
/// surface bends.
fn preferred(work: &Work, bends: &[Bend], curvature: f32) -> Vec<(Vec3, f32)> {
    let curvature = curvature.clamp(0.0, 1.0);
    work.pull
        .par_iter()
        .zip(bends)
        .map(|(&(guide, strength), bend)| {
            // Nothing to follow where it bends the same way all around, or hardly.
            let clear = (bend.difference / (bend.most + 0.02)).min(1.0);
            let pull = curvature * curvature * 0.8 * clear * clear;
            if strength * 0.9 >= pull {
                (guide, strength * 0.9)
            } else {
                (bend.direction, pull)
            }
        })
        .collect()
}

/// Why faces did not make a whole surface, and where some of them are turned over.
struct Unmade {
    reason: OperationError,
    places: Vec<Vec3>,
}

impl From<OperationError> for Unmade {
    fn from(reason: OperationError) -> Self {
        let places = Vec::new();
        Self { reason, places }
    }
}

/// Improve the faces and divide them into triangles. Fails rather than return a surface
/// that is torn or folded.
fn finish(work: &Work, mut polygons: Polygons) -> Result<SurfaceMesh, Unmade> {
    polygons.improve(work);
    let mut place = vec![NONE; polygons.vertex_count()];
    let mut sources = Vec::new();
    for &vertex in polygons.alive().flat_map(polygons::corners) {
        if place[vertex as usize] == NONE {
            place[vertex as usize] = sources.len() as u32;
            sources.push(vertex);
        }
    }
    let mut surface = SurfaceMesh::default();
    for &vertex in &sources {
        let v = vertex as usize;
        surface.positions.push(polygons.positions[v]);
        surface.normals.push(polygons.places[v].normal);
        let sharp = |(_, kind): &(u32, Kind)| *kind == Kind::Sharp;
        surface
            .hard
            .push(polygons.lines.around(vertex).iter().any(sharp));
    }
    if !surface.hard.contains(&true) {
        surface.hard = Vec::new();
    }
    if !work.mask.is_empty() {
        let vertices = surface.positions.par_iter().zip(&surface.normals);
        surface.mask = vertices.map(|(p, n)| masked_at(work, *p, *n)).collect();
    }
    let key = |a: u32, b: u32| (a.min(b), a.max(b));
    let mut edges: HashSet<(u32, u32)> = polygons
        .alive()
        .flat_map(|face| {
            let own = polygons::corners(face);
            (0..own.len()).map(|i| key(own[i], own[(i + 1) % own.len()]))
        })
        .collect();
    for face in polygons.alive() {
        let own = polygons::corners(face);
        let at = |i: usize| polygons.positions[own[i] as usize];
        let new = |i: usize| place[own[i] as usize];
        if own.len() == 3 {
            surface.triangles.push([new(0), new(1), new(2)]);
            surface.diagonals.push(NO_DIAGONAL);
            continue;
        }
        let normal = polygons.normal_of(own);
        // The diagonal at which the face is less bent and nothing folds.
        let bend = |[a, b, c, d]: [usize; 4]| {
            let first = (at(b) - at(a)).cross(at(c) - at(a)).normalize_or_zero();
            let second = (at(c) - at(a)).cross(at(d) - at(a)).normalize_or_zero();
            let folded = first.dot(normal) <= 1e-3 || second.dot(normal) <= 1e-3;
            first.dot(second) - if folded { 4.0 } else { 0.0 } - at(a).distance(at(c)) * 0.05
        };
        // Two faces side by side twice must not both be divided between the same
        // corners.
        let free = [key(own[0], own[2]), key(own[1], own[3])].map(|edge| !edges.contains(&edge));
        let first = match free {
            [true, true] => bend([0, 1, 2, 3]) >= bend([1, 2, 3, 0]),
            [first, _] => first,
        };
        edges.insert(if first {
            key(own[0], own[2])
        } else {
            key(own[1], own[3])
        });
        if first {
            surface
                .triangles
                .extend([[0, 1, 2], [0, 2, 3]].map(|t| t.map(new)));
            surface.diagonals.extend([2, 0]);
        } else {
            surface
                .triangles
                .extend([[0, 1, 3], [1, 2, 3]].map(|t| t.map(new)));
            surface.diagonals.extend([1, 2]);
        }
    }
    // Nothing above may have torn or pinched the surface; make sure of it.
    let connected = surface.clone().connected()?;
    let open = connected
        .twins
        .as_flattened()
        .iter()
        .filter(|t| **t == NONE);
    let borders = polygons.lines.edges().into_iter();
    let borders = borders.filter(|(.., kind)| *kind == Kind::Border).count();
    if open.count() != borders {
        let reason = OperationError::Invalid("the new surface has gaps".into());
        return Err(reason.into());
    }
    let turned = |corners: &[u32; 3]| {
        let [a, b, c] = corners.map(|v| surface.positions[v as usize]);
        let normal = (b - a).cross(c - a);
        let found = work.original.facing((a + b + c) / 3.0, normal, 2.0);
        let facing = found.is_some_and(|found| {
            let [a, b, c] = work.original.corners(found.triangle);
            (b - a).cross(c - a).dot(normal) > 0.0
        });
        !(normal.length() > 1e-4 && facing)
    };
    let places: Vec<Vec3> = surface
        .triangles
        .par_iter()
        .filter(|corners| turned(corners))
        .map(|corners| corners.map(|v| surface.positions[v as usize]))
        .map(|[a, b, c]| (a + b + c) / 3.0)
        .collect();
    if !places.is_empty() {
        let reason = OperationError::Invalid(TOO_SMALL.into());
        return Err(Unmade { reason, places });
    }
    Ok(surface)
}

#[cfg(all(test, feature = "bevy"))]
mod tests;
