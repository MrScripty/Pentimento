//! Reduction by quadric edge collapse (Garland and Heckbert, 1997).
//!
//! Chunks are reduced side by side. Vertices between them have to stay, so a second
//! round divides the surface elsewhere and reduces along the former seams too.

use super::OperationError;
use crate::chunking::{ChunkedMesh, SurfaceMesh};
use crate::trimesh::{CollapseCheck, NONE, TriMesh, area_normal};
use crate::types::ChunkConfig;
use glam::{DVec3, Vec3};
use rayon::prelude::*;
use std::cmp::Ordering;
use std::collections::BinaryHeap;

/// Smallest surface left over.
const MIN_FACES: usize = 4;
/// Weight of the distance between vertices against the distance to the surface. It
/// decides on flat areas, where every collapse is exact, and keeps triangles even.
const EVENNESS: f64 = 1e-3;

/// Sum of squared distances to planes as a function of the position.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct Quadric {
    /// Upper half of the symmetric matrix: xx, xy, xz, yy, yz, zz.
    a: [f64; 6],
    b: DVec3,
    c: f64,
}

impl Quadric {
    pub fn plane(normal: DVec3, distance: f64, weight: f64) -> Self {
        let n = normal * weight;
        Self {
            a: [
                n.x * normal.x,
                n.x * normal.y,
                n.x * normal.z,
                n.y * normal.y,
                n.y * normal.z,
                n.z * normal.z,
            ],
            b: n * distance,
            c: distance * distance * weight,
        }
    }

    pub fn add(&mut self, other: &Self) {
        self.a.iter_mut().zip(other.a).for_each(|(a, b)| *a += b);
        self.b += other.b;
        self.c += other.c;
    }

    pub fn error(&self, p: DVec3) -> f64 {
        let [xx, xy, xz, yy, yz, zz] = self.a;
        let ap = DVec3::new(
            xx * p.x + xy * p.y + xz * p.z,
            xy * p.x + yy * p.y + yz * p.z,
            xz * p.x + yz * p.y + zz * p.z,
        );
        (p.dot(ap) + 2.0 * p.dot(self.b) + self.c).max(0.0)
    }

    /// The position with the smallest error, if there is exactly one.
    pub fn minimum(&self) -> Option<DVec3> {
        let [xx, xy, xz, yy, yz, zz] = self.a;
        let rows = [
            DVec3::new(xx, xy, xz),
            DVec3::new(xy, yy, yz),
            DVec3::new(xz, yz, zz),
        ];
        let determinant = rows[0].dot(rows[1].cross(rows[2]));
        let scale = xx + yy + zz;
        if determinant.abs() < 1e-4 * scale * scale * scale {
            return None;
        }
        let inverse = [
            rows[1].cross(rows[2]),
            rows[2].cross(rows[0]),
            rows[0].cross(rows[1]),
        ];
        let sum = inverse[0] * self.b.x + inverse[1] * self.b.y + inverse[2] * self.b.z;
        Some(-sum / determinant)
    }
}

/// A possible collapse, valid while neither end changed since.
struct Candidate {
    cost: f64,
    from: u32,
    to: u32,
    versions: [u32; 2],
}

impl PartialEq for Candidate {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other) == Ordering::Equal
    }
}
impl Eq for Candidate {}
impl PartialOrd for Candidate {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}
impl Ord for Candidate {
    /// The cheapest collapse is the greatest.
    fn cmp(&self, other: &Self) -> Ordering {
        let key = |c: &Self| (c.from, c.to);
        (other.cost.total_cmp(&self.cost)).then_with(|| key(other).cmp(&key(self)))
    }
}

struct Reduction {
    mesh: TriMesh,
    quadrics: Vec<Quadric>,
    /// Vertices that stay: masked ones and those on chunk seams, texture seams and
    /// open borders.
    fixed: Vec<bool>,
    versions: Vec<u32>,
    heap: BinaryHeap<Candidate>,
    /// Positions are relative to this point, which keeps the quadrics exact.
    center: Vec3,
    faces: usize,
}

impl Reduction {
    fn new(mesh: TriMesh) -> Self {
        let center = mesh.positions.first().copied().unwrap_or(Vec3::ZERO);
        let mut quadrics = vec![Quadric::default(); mesh.vertex_count()];
        for corners in &mesh.triangles {
            let at = corners.map(|v| mesh.positions[v as usize] - center);
            let normal = area_normal(at).as_dvec3();
            let area = normal.length();
            if area == 0.0 {
                continue;
            }
            let normal = normal / area;
            let mut quadric = Quadric::plane(normal, -normal.dot(at[0].as_dvec3()), area / 6.0);
            let middle = (at[0] + at[1] + at[2]).as_dvec3() / 3.0;
            for axis in DVec3::AXES {
                let even = Quadric::plane(axis, -axis.dot(middle), area / 6.0 * EVENNESS);
                quadric.add(&even);
            }
            for &v in corners {
                quadrics[v as usize].add(&quadric);
            }
        }
        let fixed = |v: u32| {
            mesh.is_seam(v) || mesh.mask(v) >= 0.5 || mesh.is_open(v) || mesh.is_uv_seam_vertex(v)
        };
        let mut reduction = Self {
            fixed: (0..mesh.vertex_count() as u32).map(fixed).collect(),
            versions: vec![0; mesh.vertex_count()],
            heap: BinaryHeap::new(),
            faces: mesh.face_count(),
            mesh,
            quadrics,
            center,
        };
        let mut first = Vec::new();
        for edge in 0..reduction.mesh.face_count() as u32 * 3 {
            let (a, b) = (reduction.mesh.origin(edge), reduction.mesh.dest(edge));
            // Every edge that can collapse has two sides, one of them this way.
            if a < b {
                first.extend(reduction.candidate(a, b));
            }
        }
        reduction.heap = first.into();
        reduction
    }

    fn target(&self, a: u32, b: u32) -> (Vec3, f64) {
        let mut quadric = self.quadrics[a as usize];
        quadric.add(&self.quadrics[b as usize]);
        let ends = [a, b].map(|v| (self.mesh.positions[v as usize] - self.center).as_dvec3());
        let middle = (ends[0] + ends[1]) * 0.5;
        let length = ends[0].distance(ends[1]);
        let best = quadric.minimum().filter(|at| at.distance(middle) < length);
        let choices = [best.unwrap_or(middle), middle, ends[0], ends[1]];
        let (at, error) = choices
            .map(|at| (at, quadric.error(at)))
            .into_iter()
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .expect("four choices");
        (at.as_vec3() + self.center, error)
    }

    fn candidate(&self, a: u32, b: u32) -> Option<Candidate> {
        if self.fixed[a as usize] || self.fixed[b as usize] {
            return None;
        }
        Some(Candidate {
            cost: self.target(a, b).1,
            from: a,
            to: b,
            versions: [a, b].map(|v| self.versions[v as usize]),
        })
    }

    /// Collapse the cheapest edge. Returns its cost, or `None` when nothing is left
    /// to collapse below `limit`.
    fn step(&mut self, limit: f64) -> Option<f64> {
        loop {
            if self.heap.peek()?.cost > limit {
                return None;
            }
            let Candidate {
                cost,
                from,
                to,
                versions,
            } = self.heap.pop()?;
            let current = [from, to].map(|v| self.versions[v as usize]);
            if current != versions || self.faces <= MIN_FACES {
                continue;
            }
            let Some(edge) = self.mesh.find_edge(from, to) else {
                continue;
            };
            let position = self.target(from, to).0;
            // Only the checks for a valid result matter here; a rejected edge
            // returns when its surroundings change.
            if !matches!(self.mesh.check_collapse(edge), CollapseCheck::Safe(_))
                || self.mesh.would_fold(from, to, position)
            {
                continue;
            }
            self.mesh.collapse_edge(edge, position);
            self.faces -= 2;
            let merged = self.quadrics[to as usize];
            self.quadrics[from as usize].add(&merged);
            for vertex in [from, to] {
                self.versions[vertex as usize] = self.versions[vertex as usize].wrapping_add(1);
            }
            for other in self.mesh.neighbors(from) {
                self.heap
                    .extend(self.candidate(from.min(other), from.max(other)));
            }
            return Some(cost);
        }
    }
}

/// Reduce every chunk to about `faces` faces in total, removing detail where that
/// changes the shape least.
fn reduce(mesh: ChunkedMesh, faces: usize) -> ChunkedMesh {
    let total = mesh.total_face_count();
    let wanted = total.saturating_sub(faces) / 2;
    if wanted == 0 {
        return mesh;
    }
    // Find out what each collapse costs, then repeat the cheapest ones. Costs may
    // fall during a reduction, so a chunk reaches a cost when its maximum does.
    let mut costs: Vec<f64> = mesh
        .chunks
        .par_iter()
        .flat_map_iter(|(_, chunk)| {
            let mut reduction = Reduction::new(chunk.mesh.clone());
            // No chunk needs to give up much more than the others on average.
            let least = (chunk.face_count() as f64 * faces as f64 / total as f64 * 0.25) as usize;
            let mut costs = Vec::new();
            let mut highest = 0.0f64;
            while reduction.faces > least.max(MIN_FACES) {
                let Some(cost) = reduction.step(f64::INFINITY) else {
                    break;
                };
                highest = highest.max(cost);
                costs.push(highest);
            }
            costs
        })
        .collect();
    let limit = match wanted < costs.len() {
        true => *costs.select_nth_unstable_by(wanted, f64::total_cmp).1,
        false => f64::INFINITY,
    };
    let mut result = mesh.clone();
    let least = move |faces_before: usize| {
        ((faces_before as f64 * faces as f64 / total as f64 * 0.25) as usize).max(MIN_FACES)
    };
    let ids: Vec<_> = result.chunks.keys().copied().collect();
    let reduced: Vec<_> = ids
        .par_iter()
        .map(|id| {
            let chunk = &mesh.chunks[id];
            let least = least(chunk.face_count());
            let mut reduction = Reduction::new(chunk.mesh.clone());
            while reduction.faces > least && reduction.step(limit).is_some() {}
            let places = reduction.mesh.remove_dead();
            (reduction.mesh, places)
        })
        .collect();
    for (id, (surface, places)) in ids.iter().zip(reduced) {
        renumber(&mut result, *id, surface, &places);
    }
    result
}

/// Install a reduced chunk and tell its neighbors the new vertex numbers.
pub(super) fn renumber(
    mesh: &mut ChunkedMesh,
    id: crate::ChunkId,
    surface: TriMesh,
    places: &[u32],
) {
    let chunk = mesh.chunks.get_mut(&id).expect("listed above");
    chunk.mesh = surface;
    for seam in &mut chunk.seams {
        seam.vertex = places[seam.vertex as usize];
        debug_assert_ne!(seam.vertex, NONE);
    }
    chunk.seams.sort_unstable();
    chunk.mark_topology_changed();
    let peers: std::collections::BTreeSet<_> = chunk.seams.iter().map(|s| s.chunk).collect();
    for peer in peers {
        let peer = mesh.chunks.get_mut(&peer).expect("linked chunk");
        for seam in peer.seams.iter_mut().filter(|seam| seam.chunk == id) {
            seam.peer = places[seam.peer as usize];
        }
    }
}

pub(super) fn decimate(mesh: &ChunkedMesh, ratio: f32) -> Result<SurfaceMesh, OperationError> {
    let faces = mesh.total_face_count();
    let ratio = if ratio.is_finite() {
        ratio.clamp(0.0, 1.0)
    } else {
        1.0
    };
    let goal = ((faces as f64 * f64::from(ratio)) as usize).max(MIN_FACES);
    // The first round leaves a little for the seams of the second.
    let first = goal + goal / 5;
    let mut mesh = mesh.clone();
    if first < faces {
        mesh = reduce(mesh, first);
    }
    let mut surface = mesh.surface();
    // Chunks of another size have their borders elsewhere. A small surface is one.
    let max_faces = match surface.triangles.len() {
        few if few < 200_000 => few,
        many => ChunkConfig::for_faces(many).max_faces * 7 / 5,
    };
    let config = ChunkConfig {
        min_faces: 1,
        target_faces: max_faces,
        max_faces,
    };
    let mut mesh = surface
        .into_chunks(config)
        .map_err(|e| OperationError::Invalid(e.to_string()))?;
    if goal < mesh.total_face_count() {
        mesh = reduce(mesh, goal);
    }
    surface = mesh.surface();
    surface.refresh_normals();
    Ok(surface)
}
