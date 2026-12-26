//! Which texels of a texture belong to faces, and where it is free.

use super::PolyMesh;
use super::triangulate::triangulate;
use crate::threads;
use crate::unwrap::{Chart, PADDING, rasterize_interior};
use glam::{Vec2, Vec3};
use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};

/// Side of a cell in the map of free space, in texels.
const CELL: u32 = 2;
/// Faces that are worth a thread.
const SHARE: usize = 1 << 14;
const NONE: u32 = u32::MAX;

/// Cuts faces into triangles, each in texels.
#[derive(Default)]
struct Cutter {
    points: Vec<Vec3>,
    triangles: Vec<[u32; 3]>,
    texels: Vec<[Vec2; 3]>,
}

impl Cutter {
    fn cut(&mut self, mesh: &PolyMesh, face: u32, size: Vec2) -> &[[Vec2; 3]] {
        self.points.clear();
        self.points.extend(mesh.points(face));
        self.triangles.clear();
        triangulate(&self.points, &mut self.triangles);
        let corners = mesh.face(face);
        let place = |t: &[u32; 3]| t.map(|i| corners[i as usize].uv * size);
        self.texels.clear();
        self.texels.extend(self.triangles.iter().map(place));
        &self.texels
    }
}

fn doubled_area([a, b, c]: [Vec2; 3]) -> f32 {
    (b - a).perp_dot(c - a).abs()
}

/// The face that every texel belongs to. Threads write to it at once.
struct Texels {
    width: u32,
    height: u32,
    owners: Vec<AtomicU32>,
}

impl Texels {
    fn new(width: u32, height: u32) -> Self {
        let owners = 0..width as usize * height as usize;
        Self {
            width,
            height,
            owners: owners.map(|_| AtomicU32::new(NONE)).collect(),
        }
    }
    fn size(&self) -> Vec2 {
        Vec2::new(self.width as f32, self.height as f32)
    }
    fn visit<'a>(&'a self, triangles: &[[Vec2; 3]], mut visit: impl FnMut(&'a AtomicU32)) {
        for triangle in triangles {
            rasterize_interior(*triangle, self.width, self.height, |i| {
                visit(&self.owners[i]);
            });
        }
    }
}

/// Whether the texture coordinates of a mesh give every face its own texels. The same
/// as [`crate::unwrap::uvs_are_paintable`] says of its triangles.
pub fn is_paintable(mesh: &PolyMesh, (width, height): (u32, u32)) -> bool {
    if !mesh.has_uvs() || width == 0 || height == 0 {
        return false;
    }
    let texels = Texels::new(width, height);
    let is_outside = AtomicBool::new(false);
    #[derive(Default)]
    struct Sums {
        covered: usize,
        shared: usize,
        area: f64,
        unmapped: f64,
    }
    let parts = threads::parts(mesh.face_slots(), SHARE, |range| {
        let (mut sums, mut cutter) = (Sums::default(), Cutter::default());
        for face in range.filter(|face| mesh.has_face(*face)) {
            const RANGE: f32 = 1.0e-4;
            let is_inside = |uv: Vec2| {
                uv.is_finite() && uv.min_element() >= -RANGE && uv.max_element() <= 1.0 + RANGE
            };
            if !mesh.face(face).iter().all(|corner| is_inside(corner.uv)) {
                is_outside.store(true, Relaxed);
            }
            if is_outside.load(Relaxed) {
                break;
            }
            cutter.cut(mesh, face, texels.size());
            for (triangle, corners) in cutter.texels.iter().zip(&cutter.triangles) {
                let [a, b, c] = corners.map(|i| cutter.points[i as usize]);
                let area = (b - a).cross(c - a).length() as f64;
                sums.area += area;
                if doubled_area(*triangle) < 1.0e-6 {
                    sums.unmapped += area;
                    continue;
                }
                texels.visit(&[*triangle], |owner| match owner.swap(face, Relaxed) {
                    NONE => sums.covered += 1,
                    _ => sums.shared += 1,
                });
            }
        }
        sums
    });
    let sum = |value: fn(&Sums) -> f64| parts.iter().map(value).sum::<f64>();
    let [covered, shared] = [sum(|s| s.covered as f64), sum(|s| s.shared as f64)];
    // Shared borders and pole slivers may graze a texel; real overlap is large.
    !is_outside.into_inner()
        && shared * 200.0 <= covered
        && sum(|s| s.unmapped) <= sum(|s| s.area) * 0.01
}

/// What the faces of a mesh leave of the texture.
pub(super) struct Room {
    texels: Texels,
    /// Faces without texels of their own, ascending. Where several faces have the same
    /// place, it belongs to the first.
    pub missing: Vec<u32>,
    /// Texels along a unit of length, for a face like most others.
    pub density: Option<f32>,
}

impl Room {
    pub fn new(mesh: &PolyMesh, (width, height): (u32, u32)) -> Self {
        let texels = Texels::new(width, height);
        #[derive(Default)]
        struct Found {
            missing: Vec<u32>,
            meeting: Vec<u32>,
            densities: Vec<(u32, f32)>,
        }
        let parts = threads::parts(mesh.face_slots(), SHARE, |range| {
            let (mut found, mut cutter) = (Found::default(), Cutter::default());
            for face in range.filter(|face| mesh.has_face(*face)) {
                let triangles = cutter.cut(mesh, face, texels.size());
                let mapped: f32 = triangles.iter().map(|t| doubled_area(*t)).sum();
                let area = mesh.area_normal(face).length();
                if mapped <= 1.0e-4 {
                    if area > 0.0 {
                        found.missing.push(face);
                    }
                    continue;
                }
                texels.visit(triangles, |owner| {
                    let other = owner.swap(face, Relaxed);
                    if other != NONE && other != face && !found.meeting.ends_with(&[other, face]) {
                        found.meeting.extend([other, face]);
                    }
                });
                if area > 0.0 {
                    found.densities.push((face, (mapped / area).sqrt()));
                }
            }
            found
        });
        let all = |list: fn(&Found) -> &Vec<u32>| parts.iter().flat_map(list).copied();
        let mut missing: Vec<u32> = all(|found| &found.missing).collect();
        // Few faces meet another one on the texture. The others have their texels now.
        let mut meeting: Vec<u32> = all(|found| &found.meeting).collect();
        meeting.sort_unstable();
        meeting.dedup();
        let refused = divide(mesh, &texels, &meeting);
        let densities = parts.iter().flat_map(|found| &found.densities);
        let densities = densities.filter(|(face, _)| refused.is_empty() || !refused.contains(face));
        let mut densities: Vec<f32> = densities.map(|(_, density)| *density).collect();
        missing.extend(refused);
        missing.sort_unstable();
        let middle = densities.len() / 2;
        let density = (!densities.is_empty())
            .then(|| *densities.select_nth_unstable_by(middle, f32::total_cmp).1);
        Self {
            texels,
            missing,
            density,
        }
    }

    /// Whether each texel belongs to a face.
    pub fn taken(&self) -> impl Iterator<Item = bool> + '_ {
        let owners = self.texels.owners.iter();
        owners.map(|owner| owner.load(Relaxed) != NONE)
    }
    pub fn free(&self) -> Free {
        Free::new(self.taken(), self.texels.width, self.texels.height)
    }
}

/// Give faces that want the same texels their place, one after the other. Returns those
/// that find most of it taken.
fn divide(mesh: &PolyMesh, texels: &Texels, faces: &[u32]) -> HashSet<u32> {
    let mut cutter = Cutter::default();
    for &face in faces {
        let triangles = cutter.cut(mesh, face, texels.size());
        texels.visit(triangles, |owner| owner.store(NONE, Relaxed));
    }
    let mut refused = HashSet::new();
    let mut own: Vec<&AtomicU32> = Vec::new();
    for &face in faces {
        own.clear();
        let mut shared = 0;
        let triangles = cutter.cut(mesh, face, texels.size());
        texels.visit(triangles, |owner| match owner.load(Relaxed) {
            NONE => own.push(owner),
            _ => shared += 1,
        });
        if shared > 2 && shared * 20 > own.len() {
            refused.insert(face);
            continue;
        }
        for owner in &own {
            owner.store(face, Relaxed);
        }
    }
    refused
}

/// Free cells of the texture.
#[derive(Clone)]
pub(super) struct Free {
    columns: usize,
    rows: usize,
    /// Free cells from each cell on to the right.
    runs: Vec<u32>,
}

impl Free {
    fn new(taken: impl Iterator<Item = bool>, width: u32, height: u32) -> Self {
        let (columns, rows) = ((width / CELL) as usize, (height / CELL) as usize);
        let mut free = Self {
            columns,
            rows,
            runs: vec![1; columns * rows],
        };
        // Keep the gutters around existing charts, too.
        let gutter = (PADDING * 0.5 / CELL as f32).ceil() as usize;
        let mut near = vec![false; columns * rows];
        for (i, _) in taken.enumerate().filter(|(_, taken)| *taken) {
            let (x, y) = (i % width as usize, i / width as usize);
            let (x, y) = (x / CELL as usize, y / CELL as usize);
            if x < columns && y < rows {
                near[y * columns + x] = true;
            }
        }
        for y in 0..rows {
            for x in (0..columns).filter(|x| near[y * columns + x]) {
                for row in y.saturating_sub(gutter)..(y + gutter + 1).min(rows) {
                    let from = x.saturating_sub(gutter);
                    let to = (x + gutter + 1).min(columns);
                    free.runs[row * columns + from..row * columns + to].fill(0);
                }
            }
        }
        for row in 0..rows {
            free.count(row);
        }
        free
    }
    fn count(&mut self, row: usize) {
        let mut run = 0;
        for cell in self.runs[row * self.columns..][..self.columns]
            .iter_mut()
            .rev()
        {
            run = if *cell == 0 { 0 } else { run + 1 };
            *cell = run;
        }
    }
    /// Give every chart a place, or stop at the first that finds none.
    pub fn hold<'a>(mut self, charts: impl Iterator<Item = &'a mut Chart>, scale: f32) -> bool {
        let mut start = (0, 0);
        for chart in charts {
            let size = chart.size * scale + Vec2::splat(PADDING);
            let cells = (size / CELL as f32).ceil();
            let (w, h) = (cells.x as usize, cells.y as usize);
            // Charts come in falling height, so the last place is a good beginning.
            let found = self.find(w, h, start).or_else(|| self.find(w, h, (0, 0)));
            let Some((x, y)) = found else {
                return false;
            };
            start = (x + w, y);
            chart.offset = Vec2::new(x as f32, y as f32) * CELL as f32 + Vec2::splat(PADDING * 0.5);
            for row in y..y + h {
                self.runs[row * self.columns + x..][..w].fill(0);
                self.count(row);
            }
        }
        true
    }
    fn find(&self, w: usize, h: usize, start: (usize, usize)) -> Option<(usize, usize)> {
        if w > self.columns || h > self.rows {
            return None;
        }
        let mut from = start.0;
        for y in start.1..=self.rows - h {
            let mut x = from;
            from = 0;
            while x + w <= self.columns {
                let run = |row: usize| self.runs[row * self.columns + x] as usize;
                let Some(short) = (y..y + h).map(run).find(|run| *run < w) else {
                    return Some((x, y));
                };
                x += short + 1;
            }
        }
        None
    }
}
