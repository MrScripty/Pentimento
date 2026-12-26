//! Directions and places of the edges of the result, for every vertex of the working
//! surface.
//!
//! This follows "Instant Field-Aligned Meshes" by Jakob, Tarini, Panozzo and
//! Sorkine-Hornung (2015). Each vertex has a direction, which stands for a cross of
//! four, and the nearest corner of an imaginary grid of squares that lies along the
//! cross. Vertices repeatedly take the mean of what their neighbors propose. Doing so
//! on ever finer versions of the surface spreads agreement over long distances.

use super::lines::Lines;
use super::prepare::Work;
use crate::operations::{Cancel, OperationError};
use crate::trimesh::TriMesh;
use glam::Vec3;
use rayon::prelude::*;

/// Work below this size is not worth handing to other threads.
const SHARE: usize = 768;
/// Rounds of smoothing on each version of the surface.
const ROUNDS: usize = 4;

/// What a vertex knows of itself.
#[derive(Debug, Clone, Copy)]
pub(super) struct Place {
    pub position: Vec3,
    pub normal: Vec3,
    /// Length of an edge of the result here.
    pub size: f32,
    /// On a sharp edge. Its own normal means nothing; the neighbor's counts.
    pub ridge: bool,
    /// Where lines meet no direction is right.
    pub undirected: bool,
}

/// What a vertex must keep to.
#[derive(Debug, Clone, Copy, Default)]
struct Rule {
    /// Preferred direction, and from 0 to 1 how much it counts.
    direction: Vec3,
    pull: f32,
    /// The grid passes through this point.
    through: Option<Vec3>,
    /// It may slide along `direction`.
    slides: bool,
}

/// One version of the surface.
struct Level {
    places: Vec<Place>,
    rules: Vec<Rule>,
    area: Vec<f32>,
    starts: Vec<u32>,
    links: Vec<(u32, f32)>,
    /// Groups of vertices without neighbors in the same group.
    groups: Vec<Vec<u32>>,
    /// The vertex of the next coarser version that stands for each.
    parents: Vec<u32>,
}

/// The four directions of a cross that has a direction and a normal.
fn cross(direction: Vec3, normal: Vec3) -> [Vec3; 4] {
    let other = normal.cross(direction);
    [direction, other, -direction, -other]
}

fn flatten(v: Vec3, normal: Vec3) -> Vec3 {
    v - normal * v.dot(normal)
}

/// The directions of two crosses that agree best.
fn matching(a: (Vec3, Vec3), b: (Vec3, Vec3)) -> (Vec3, Vec3) {
    let first = [a.0, a.1.cross(a.0)];
    let second = [b.0, b.1.cross(b.0)];
    let mut best = (f32::NEG_INFINITY, first[0], second[0]);
    for x in first {
        for y in second {
            let agreement = x.dot(y);
            if agreement.abs() > best.0 {
                best = (agreement.abs(), x, if agreement < 0.0 { -y } else { y });
            }
        }
    }
    (best.1, best.2)
}

/// The point nearest to two others that lies in the planes at both.
fn between(a: &Place, b: &Place) -> Vec3 {
    let (p, q, n, m) = (a.position, b.position, a.normal, b.normal);
    let middle = (p + q) * 0.5;
    // Heights of the middle above both planes.
    let (up, over) = (n.dot(middle - p), m.dot(middle - q));
    let lean = n.dot(m);
    let scale = 1.0 / (1.0 - lean * lean + 1e-4);
    middle - (n * (up - lean * over) + m * (over - lean * up)) * scale
}

/// Two vertices as each other's neighbors see them.
fn seen(a: &Place, b: &Place) -> (Place, Place) {
    let (mut a, mut b) = (*a, *b);
    match (a.ridge, b.ridge) {
        (true, false) => a.normal = b.normal,
        (false, true) => b.normal = a.normal,
        _ => {}
    }
    (a, b)
}

/// The grid of a vertex as an origin and two steps.
struct Grid {
    origin: Vec3,
    steps: [Vec3; 2],
    scale: f32,
}

impl Grid {
    fn new(place: &Place, direction: Vec3, origin: Vec3, size: f32) -> Self {
        let first = flatten(direction, place.normal).normalize_or(direction);
        let steps = [first * size, place.normal.cross(first) * size];
        Self {
            origin,
            steps,
            scale: 1.0 / (size * size),
        }
    }

    fn at(&self, [x, y]: [i32; 2]) -> Vec3 {
        self.origin + self.steps[0] * x as f32 + self.steps[1] * y as f32
    }

    fn coordinates(&self, p: Vec3) -> [f32; 2] {
        self.steps
            .map(|step| (p - self.origin).dot(step) * self.scale)
    }

    fn below(&self, p: Vec3) -> [i32; 2] {
        self.coordinates(p).map(|x| x.floor() as i32)
    }

    fn nearest(&self, p: Vec3) -> Vec3 {
        self.at(self.coordinates(p).map(|x| x.round() as i32))
    }
}

/// The corners of two grids around a point that lie closest to each other.
fn meeting(a: &Grid, b: &Grid, around: Vec3) -> ([i32; 2], [i32; 2], f32) {
    let corners = |grid: &Grid| {
        let [x, y] = grid.below(around);
        [[x, y], [x + 1, y], [x, y + 1], [x + 1, y + 1]].map(|corner| (corner, grid.at(corner)))
    };
    let (first, second) = (corners(a), corners(b));
    let mut best = (first[0].0, second[0].0, f32::INFINITY);
    for (x, p) in first {
        for (y, q) in &second {
            let distance = p.distance_squared(*q);
            if distance < best.2 {
                best = (x, *y, distance);
            }
        }
    }
    best
}

/// Steps along the directions of `a` from its grid corner to that of `b`, and how far
/// both grids disagree there.
pub(super) fn offset(
    (a, direction_a, origin_a): (&Place, Vec3, Vec3),
    (b, direction_b, origin_b): (&Place, Vec3, Vec3),
) -> ([i32; 2], f32) {
    let size = (a.size + b.size) * 0.5;
    let (a, b) = seen(a, b);
    let mut directions = [direction_a, direction_b];
    match [a.undirected, b.undirected] {
        [true, false] => directions[0] = direction_b,
        [false, true] => directions[1] = direction_a,
        _ => {}
    }
    let first = Grid::new(&a, directions[0], origin_a, size);
    // Turn the second cross so that its steps go the same way as those of the first.
    let turned = cross(directions[1], b.normal)
        .into_iter()
        .map(|direction| Grid::new(&b, direction, origin_b, size))
        .max_by(|x, y| {
            let agreement =
                |grid: &Grid| first.steps[0].dot(grid.steps[0]) + first.steps[1].dot(grid.steps[1]);
            agreement(x).total_cmp(&agreement(y))
        });
    let second = turned.expect("four directions");
    let (x, y, distance) = meeting(&first, &second, between(&a, &b));
    ([x[0] - y[0], x[1] - y[1]], distance.sqrt() / size)
}

/// Replace all values by what `step` makes of their neighbors, in rounds.
fn repeat<T: Copy + Send + Sync>(
    groups: &[Vec<u32>],
    values: &mut [T],
    step: impl Fn(usize, &[T]) -> T + Sync,
) {
    for _ in 0..ROUNDS {
        for group in groups {
            if group.len() < SHARE {
                for &v in group {
                    values[v as usize] = step(v as usize, values);
                }
                continue;
            }
            let old = &*values;
            let new: Vec<T> = group
                .par_iter()
                .with_min_len(SHARE)
                .map(|&v| step(v as usize, old))
                .collect();
            for (&v, new) in group.iter().zip(new) {
                values[v as usize] = new;
            }
        }
    }
}

impl Level {
    fn around(&self, vertex: usize) -> &[(u32, f32)] {
        &self.links[self.starts[vertex] as usize..self.starts[vertex + 1] as usize]
    }

    /// Divide the vertices into groups without neighbors.
    fn group(&mut self) {
        let mut colors = vec![u8::MAX; self.places.len()];
        let mut groups: Vec<Vec<u32>> = Vec::new();
        for vertex in 0..self.places.len() {
            let mut used = [0u64; 4];
            for (other, _) in self.around(vertex) {
                let color = colors[*other as usize];
                used[color as usize / 64] |= 1 << (color % 64);
            }
            // More than 254 colors would need as many vertices all joined together.
            let free = (0..254u8).find(|c| used[*c as usize / 64] >> (c % 64) & 1 == 0);
            let color = free.unwrap_or(254);
            colors[vertex] = color;
            if groups.len() <= color as usize {
                groups.resize(color as usize + 1, Vec::new());
            }
            groups[color as usize].push(vertex as u32);
        }
        self.groups = groups;
    }

    fn finest(work: &Work, directions: &[(Vec3, f32)]) -> Self {
        let mesh = &work.mesh;
        let count = mesh.vertex_count();
        let mut level = Self {
            places: Vec::with_capacity(count),
            rules: Vec::with_capacity(count),
            area: vec![0.0; count],
            starts: vec![0],
            links: Vec::with_capacity(mesh.face_count() * 3),
            groups: Vec::new(),
            parents: Vec::new(),
        };
        for v in 0..count as u32 {
            let i = v as usize;
            if !work.closing[i] {
                mesh.for_each_outgoing(v, |edge| {
                    let other = mesh.dest(edge);
                    if !work.closing[other as usize] {
                        level.links.push((other, 1.0));
                    }
                });
            }
            level.starts.push(level.links.len() as u32);
            let around = work.lines.around(v);
            let corner = work.lines.is_corner(v);
            let position = mesh.positions[i];
            level.places.push(Place {
                position,
                normal: mesh.normals[i],
                size: work.sizes[i],
                ridge: around.iter().any(|(_, kind)| kind.is_ridge()),
                undirected: corner,
            });
            level.rules.push(match around.is_empty() {
                true => Rule {
                    direction: directions[i].0,
                    pull: directions[i].1,
                    ..Default::default()
                },
                false if corner => Rule {
                    through: Some(position),
                    ..Default::default()
                },
                false => Rule {
                    direction: work.lines.direction(v, &mesh.positions),
                    pull: 1.0,
                    through: Some(position),
                    slides: true,
                },
            });
        }
        for corners in &mesh.triangles {
            if work.is_surface(*corners) {
                let [a, b, c] = corners.map(|v| mesh.positions[v as usize]);
                let area = (b - a).cross(c - a).length() / 6.0;
                for &v in corners {
                    level.area[v as usize] += area;
                }
            }
        }
        level.group();
        level
    }

    /// A version with about half as many vertices. Neighbors that face the same way
    /// are joined in pairs.
    fn coarser(&mut self) -> Self {
        let this = &*self;
        let count = this.places.len();
        let mut pairs: Vec<(f32, u32, u32)> = (0..count)
            .into_par_iter()
            .flat_map_iter(|a| {
                this.around(a)
                    .iter()
                    .filter(move |(b, _)| (a as u32) < *b)
                    .map(move |&(b, _)| {
                        let (p, q) = (&this.places[a], &this.places[b as usize]);
                        let ratio = this.area[a] / this.area[b as usize].max(1e-12);
                        let ratio = ratio.max(1.0 / ratio.max(1e-12));
                        (p.normal.dot(q.normal) / ratio.max(1.0), a as u32, b)
                    })
            })
            .collect();
        pairs.par_sort_unstable_by(|a, b| b.0.total_cmp(&a.0).then((a.1, a.2).cmp(&(b.1, b.2))));
        let mut parents = vec![u32::MAX; count];
        let mut members: Vec<[u32; 2]> = Vec::with_capacity(count / 2 + 1);
        for (_, a, b) in pairs {
            if parents[a as usize] == u32::MAX && parents[b as usize] == u32::MAX {
                parents[a as usize] = members.len() as u32;
                parents[b as usize] = members.len() as u32;
                members.push([a, b]);
            }
        }
        for (v, parent) in parents.iter_mut().enumerate() {
            if *parent == u32::MAX {
                *parent = members.len() as u32;
                members.push([v as u32; 2]);
            }
        }
        let joined: Vec<(Place, Rule, f32)> = members
            .par_iter()
            .map(|&[a, b]| this.joined(a as usize, b as usize))
            .collect();
        let links: Vec<Vec<(u32, f32)>> = members
            .par_iter()
            .enumerate()
            .map(|(own, &[a, b])| {
                let second = if a == b { &[] } else { this.around(b as usize) };
                let all = this.around(a as usize).iter().chain(second);
                let mut links: Vec<(u32, f32)> = Vec::with_capacity(12);
                for &(other, weight) in all {
                    let other = parents[other as usize];
                    if other as usize == own {
                        continue;
                    }
                    match links.iter_mut().find(|(known, _)| *known == other) {
                        Some((_, sum)) => *sum += weight,
                        None => links.push((other, weight)),
                    }
                }
                links
            })
            .collect();
        let mut next = Self {
            places: joined.iter().map(|(place, ..)| *place).collect(),
            rules: joined.iter().map(|(_, rule, _)| *rule).collect(),
            area: joined.iter().map(|(.., area)| *area).collect(),
            starts: vec![0],
            links: Vec::with_capacity(this.links.len() / 2),
            groups: Vec::new(),
            parents: Vec::new(),
        };
        for links in links {
            next.links.extend(links);
            next.starts.push(next.links.len() as u32);
        }
        next.group();
        self.parents = parents;
        next
    }

    fn joined(&self, a: usize, b: usize) -> (Place, Rule, f32) {
        let (p, q) = (&self.places[a], &self.places[b]);
        if a == b {
            return (*p, self.rules[a], self.area[a]);
        }
        let area = self.area[a] + self.area[b];
        let share = match area > 0.0 {
            true => self.area[a] / area,
            false => 0.5,
        };
        let mix = |x: Vec3, y: Vec3| x * share + y * (1.0 - share);
        let place = Place {
            position: mix(p.position, q.position),
            normal: mix(p.normal, q.normal).normalize_or(p.normal),
            size: p.size * share + q.size * (1.0 - share),
            ridge: p.ridge && q.ridge,
            undirected: p.undirected && q.undirected,
        };
        let (one, two) = (self.rules[a], self.rules[b]);
        // The rule of a line outranks a mere preference.
        let mut rule = match (one.through.is_some(), two.through.is_some()) {
            (true, false) => one,
            (false, true) => two,
            _ if one.pull >= two.pull => one,
            _ => two,
        };
        if one.through.is_some() == two.through.is_some()
            && one.direction != Vec3::ZERO
            && two.direction != Vec3::ZERO
        {
            let (x, y) = matching((one.direction, p.normal), (two.direction, q.normal));
            let sum = x * one.pull.max(1e-3) + y * two.pull.max(1e-3);
            rule.direction = sum.normalize_or(rule.direction);
            rule.pull = one.pull * share + two.pull * (1.0 - share);
        }
        (place, rule, area)
    }

    fn smooth_directions(&self, directions: &mut [Vec3]) {
        repeat(&self.groups, directions, |v, directions| {
            let (place, rule) = (&self.places[v], &self.rules[v]);
            if rule.through.is_some() && rule.slides && rule.pull >= 1.0 {
                return rule.direction;
            }
            let mut sum = Vec3::ZERO;
            let mut total = 0.0;
            for &(other, weight) in self.around(v) {
                let neighbor = &self.places[other as usize];
                if neighbor.undirected {
                    continue;
                }
                let (own, theirs) = seen(place, neighbor);
                let direction = directions[other as usize];
                let direction = flatten(direction, theirs.normal).normalize_or_zero();
                let (x, y) = match total == 0.0 {
                    true => (Vec3::ZERO, direction),
                    false => matching((sum, own.normal), (direction, theirs.normal)),
                };
                sum = flatten(x * total + y * weight, place.normal).normalize_or(sum);
                total += weight;
            }
            if rule.pull > 0.0 && rule.direction != Vec3::ZERO {
                let wanted = flatten(rule.direction, place.normal).normalize_or_zero();
                if total == 0.0 {
                    return wanted;
                }
                let (x, y) = matching((sum, place.normal), (wanted, place.normal));
                sum = (x * (1.0 - rule.pull) + y * rule.pull).normalize_or(x);
            }
            let result = if total == 0.0 { directions[v] } else { sum };
            result.normalize_or(directions[v])
        });
    }

    /// Move a corner of the grid at a vertex so that the grid keeps to its rule.
    fn admitted(&self, v: usize, origin: Vec3) -> Vec3 {
        let rule = &self.rules[v];
        match rule.through {
            None => origin,
            Some(point) if !rule.slides => point,
            Some(point) => point + rule.direction * (origin - point).dot(rule.direction),
        }
    }

    fn smooth_origins(&self, directions: &[Vec3], origins: &mut [Vec3]) {
        repeat(&self.groups, origins, |v, origins| {
            let place = &self.places[v];
            let mut sum = origins[v];
            let mut total = 0.0;
            for &(other, weight) in self.around(v) {
                let neighbor = &self.places[other as usize];
                let size = (place.size + neighbor.size) * 0.5;
                let (own, theirs) = seen(place, neighbor);
                let mut towards = [directions[v], directions[other as usize]];
                match [own.undirected, theirs.undirected] {
                    [true, false] => towards[0] = towards[1],
                    [false, true] => towards[1] = towards[0],
                    _ => {}
                }
                let first = Grid::new(&own, towards[0], sum, size);
                let second = Grid::new(&theirs, towards[1], origins[other as usize], size);
                let (x, y, _) = meeting(&first, &second, between(&own, &theirs));
                let (p, q) = (first.at(x), second.at(y));
                sum = (p * total + q * weight) / (total + weight);
                total += weight;
                sum -= own.normal * own.normal.dot(sum - place.position);
            }
            let origin = self.admitted(v, sum);
            // Name the corner of the grid that is nearest to the vertex.
            let grid = Grid::new(place, directions[v], origin, place.size);
            self.admitted(v, grid.nearest(place.position))
        });
    }
}

/// The field on the working surface.
pub(super) struct Field {
    levels: Vec<Level>,
    pub directions: Vec<Vec3>,
    pub origins: Vec<Vec3>,
    /// The present length of edges against the wanted sizes.
    scale: f32,
    cancel: Cancel,
}

impl Field {
    /// `directions` are the preferred directions by vertex and how much they count.
    pub fn new(work: &Work, directions: &[(Vec3, f32)]) -> Result<Self, OperationError> {
        let mut levels = vec![Level::finest(work, directions)];
        while levels.len() < 40 {
            work.ground.cancel.check()?;
            let last = levels.last_mut().expect("never empty");
            let count = last.places.len();
            let next = last.coarser();
            if next.places.len() == count {
                break;
            }
            levels.push(next);
        }
        let mut field = Self {
            levels,
            directions: Vec::new(),
            origins: Vec::new(),
            scale: 1.0,
            cancel: work.ground.cancel.clone(),
        };
        field.direct()?;
        Ok(field)
    }

    pub fn places(&self) -> &[Place] {
        &self.levels[0].places
    }

    /// Find the directions, coarsest version first.
    fn direct(&mut self) -> Result<(), OperationError> {
        let mut directions: Vec<Vec3> = Vec::new();
        for (index, level) in self.levels.iter().enumerate().rev() {
            directions = level
                .places
                .par_iter()
                .enumerate()
                .map(|(v, place)| {
                    let known = match index + 1 == self.levels.len() {
                        true => level.rules[v].direction,
                        false => directions[level.parents[v] as usize],
                    };
                    let flat = flatten(known, place.normal).try_normalize();
                    flat.unwrap_or_else(|| place.normal.any_orthonormal_vector())
                })
                .collect();
            self.cancel.check()?;
            level.smooth_directions(&mut directions);
        }
        self.directions = directions;
        Ok(())
    }

    /// Find the grids for edges `scale` times as long as the wanted sizes. Returns
    /// how the vertices then see themselves.
    pub fn arrange(&mut self, scale: f32) -> Result<(), OperationError> {
        let change = scale / self.scale;
        self.scale = scale;
        for level in &mut self.levels {
            level
                .places
                .iter_mut()
                .for_each(|place| place.size *= change);
        }
        // Every version needs directions of its own.
        let mut all: Vec<Vec<Vec3>> = vec![self.directions.clone()];
        for (index, level) in self.levels.iter().enumerate().skip(1) {
            let finer = &self.levels[index - 1];
            let below = &all[index - 1];
            let mut directions = vec![Vec3::ZERO; level.places.len()];
            for (v, &parent) in finer.parents.iter().enumerate() {
                let normal = level.places[parent as usize].normal;
                let own = flatten(below[v], normal).normalize_or_zero();
                let sum = &mut directions[parent as usize];
                *sum = match *sum == Vec3::ZERO {
                    true => own,
                    false => {
                        let (x, y) = matching((*sum, normal), (own, normal));
                        (x + y).normalize_or(x)
                    }
                };
            }
            for (direction, place) in directions.iter_mut().zip(&level.places) {
                if *direction == Vec3::ZERO {
                    *direction = place.normal.any_orthonormal_vector();
                }
            }
            all.push(directions);
        }
        let mut origins: Vec<Vec3> = Vec::new();
        for (index, level) in self.levels.iter().enumerate().rev() {
            origins = level
                .places
                .par_iter()
                .enumerate()
                .map(|(v, place)| {
                    let known = match index + 1 == self.levels.len() {
                        true => place.position,
                        false => origins[level.parents[v] as usize],
                    };
                    let flat = known - place.normal * place.normal.dot(known - place.position);
                    let grid = Grid::new(place, all[index][v], flat, place.size);
                    level.admitted(v, grid.nearest(place.position))
                })
                .collect();
            self.cancel.check()?;
            level.smooth_origins(&all[index], &mut origins);
        }
        self.origins = origins;
        Ok(())
    }
}

/// How strongly and in which direction the surface bends at each vertex.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct Bend {
    pub direction: Vec3,
    /// Difference between the strongest and the weakest bend, in radians per edge.
    pub difference: f32,
    /// The strongest bend.
    pub most: f32,
}

/// Bends averaged over about one face of the result, by the normal cycle of
/// Cohen-Steiner and Morvan (2003). Sharp edges do not count.
pub(super) fn bends(mesh: &TriMesh, lines: &Lines, closing: &[bool]) -> Vec<Bend> {
    let mut sums = edge_bends(mesh, lines, closing);
    let around = |v: usize, sums: &[[f32; 7]]| {
        let mut sum = sums[v];
        mesh.for_each_outgoing(v as u32, |edge| {
            let other = mesh.dest(edge) as usize;
            if !closing[other] {
                sum.iter_mut()
                    .zip(sums[other])
                    .for_each(|(a, b)| *a += b * 0.5);
            }
        });
        // Keep the numbers from growing; only their ratio to the area matters.
        sum.map(|x| x * 0.25)
    };
    for _ in 0..6 {
        sums = (0..sums.len())
            .into_par_iter()
            .map(|v| around(v, &sums))
            .collect();
    }
    sums.par_iter()
        .zip(&mesh.normals)
        .map(|(sum, normal)| {
            let [xx, xy, xz, yy, yz, zz, area] = *sum;
            if area <= 0.0 {
                return Bend::default();
            }
            let u = normal.any_orthonormal_vector();
            let v = normal.cross(u);
            let apply = |p: Vec3| {
                Vec3::new(
                    xx * p.x + xy * p.y + xz * p.z,
                    xy * p.x + yy * p.y + yz * p.z,
                    xz * p.x + yz * p.y + zz * p.z,
                ) / area
            };
            let (a, b, c) = (u.dot(apply(u)), u.dot(apply(v)), v.dot(apply(v)));
            let angle = 0.5 * (2.0 * b).atan2(a - c);
            let difference = ((a - c).powi(2) + 4.0 * b * b).sqrt();
            Bend {
                direction: u * angle.cos() + v * angle.sin(),
                difference,
                most: ((a + c).abs() + difference) * 0.5,
            }
        })
        .collect()
}

/// Sum over the edges at each vertex of their bend times their direction squared, and
/// the area around the vertex.
fn edge_bends(mesh: &TriMesh, lines: &Lines, closing: &[bool]) -> Vec<[f32; 7]> {
    let is_surface = |corners: [u32; 3]| corners.iter().all(|&v| !closing[v as usize]);
    let mut sums = vec![[0.0f32; 7]; mesh.vertex_count()];
    let normals: Vec<Vec3> = (0..mesh.face_count() as u32)
        .into_par_iter()
        .map(|face| mesh.face_normal(face))
        .collect();
    for (face, corners) in mesh.triangles.iter().enumerate() {
        if !is_surface(*corners) {
            continue;
        }
        let [a, b, c] = corners.map(|v| mesh.positions[v as usize]);
        let area = (b - a).cross(c - a).length() / 6.0;
        for i in 0..3 {
            let edge = (face * 3 + i) as u32;
            sums[corners[i] as usize][6] += area;
            let Some(twin) = mesh.twin(edge).filter(|twin| edge < *twin) else {
                continue;
            };
            let ends = [mesh.origin(edge), mesh.dest(edge)];
            let kind = lines.joined(ends[0], ends[1]);
            let other = mesh.triangles[twin as usize / 3];
            if kind.is_some_and(|kind| kind.is_ridge()) || !is_surface(other) {
                continue;
            }
            let [from, to] = ends.map(|v| mesh.positions[v as usize]);
            let [n, m] = [normals[face], normals[twin as usize / 3]];
            let along = (to - from).normalize_or_zero();
            let bend = n.cross(m).dot(along).atan2(n.dot(m)) * from.distance(to) * 0.5;
            let d = along;
            let parts = [
                d.x * d.x,
                d.x * d.y,
                d.x * d.z,
                d.y * d.y,
                d.y * d.z,
                d.z * d.z,
            ];
            for v in ends {
                let sum = &mut sums[v as usize];
                sum.iter_mut()
                    .zip(parts)
                    .for_each(|(sum, part)| *sum += part * bend);
            }
        }
    }
    sums
}
