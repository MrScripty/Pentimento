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

/// Vertices that one thread smooths at a time. They are neighbors for the most part.
const BLOCK: usize = 1024;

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

/// The two directions of a cross in the plane of a normal.
fn steps(direction: Vec3, normal: Vec3) -> [Vec3; 2] {
    let first = flatten(direction, normal).normalize_or(direction);
    [first, normal.cross(first)]
}

impl Grid {
    fn new(place: &Place, direction: Vec3, origin: Vec3, size: f32) -> Self {
        Self::along(steps(direction, place.normal), origin, size)
    }

    fn along(steps: [Vec3; 2], origin: Vec3, size: f32) -> Self {
        Self {
            origin,
            steps: steps.map(|step| step * size),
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

/// The values that a vertex sees: those of its own block as they are now, all others as
/// they were before the round. So no block waits for another, and the result does not depend
/// on how many threads there are.
struct Seen<'a, T> {
    start: usize,
    own: &'a [T],
    before: &'a [T],
}

impl<T: Copy> Seen<'_, T> {
    fn at(&self, vertex: usize) -> T {
        match self.own.get(vertex.wrapping_sub(self.start)) {
            Some(value) => *value,
            None => self.before[vertex],
        }
    }
}

/// Replace all values by what `step` makes of their neighbors, in rounds.
fn repeat<T: Copy + Send + Sync>(
    rounds: usize,
    values: &mut [T],
    step: impl Fn(usize, &Seen<T>) -> T + Sync,
) {
    let mut before = values.to_vec();
    for round in 0..rounds {
        before.copy_from_slice(values);
        let blocks = values.par_chunks_mut(BLOCK).enumerate();
        blocks.for_each(|(index, own)| {
            let start = index * BLOCK;
            for i in 0..own.len() {
                // There and back, so that agreement spreads both ways.
                let i = if round % 2 == 0 { i } else { own.len() - 1 - i };
                let before = &before;
                own[i] = step(start + i, &Seen { start, own, before });
            }
        });
    }
}

impl Level {
    fn around(&self, vertex: usize) -> &[(u32, f32)] {
        &self.links[self.starts[vertex] as usize..self.starts[vertex + 1] as usize]
    }

    fn finest(work: &Work, directions: &[(Vec3, f32)]) -> Self {
        let mesh = &work.mesh;
        let count = mesh.vertex_count();
        let mut level = Self {
            places: Vec::new(),
            rules: Vec::new(),
            area: vec![0.0; count],
            starts: vec![0],
            links: Vec::with_capacity(mesh.face_count() * 3),
            parents: Vec::new(),
        };
        let known = |v: u32| {
            let i = v as usize;
            let around = work.lines.around(v);
            let corner = work.lines.is_corner(v);
            let position = mesh.positions[i];
            let place = Place {
                position,
                normal: mesh.normals[i],
                size: work.sizes[i],
                ridge: around.iter().any(|(_, kind)| kind.is_ridge()),
                undirected: corner,
            };
            let rule = match around.is_empty() {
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
            };
            (place, rule)
        };
        let known = (0..count as u32).into_par_iter().map(known);
        (level.places, level.rules) = known.unzip();
        for v in 0..count as u32 {
            if !work.closing[v as usize] {
                mesh.for_each_outgoing(v, |edge| {
                    let other = mesh.dest(edge);
                    if !work.closing[other as usize] {
                        level.links.push((other, 1.0));
                    }
                });
            }
            level.starts.push(level.links.len() as u32);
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
        level
    }

    /// A version with about half as many vertices. Neighbors that face the same way
    /// are joined in pairs.
    fn coarser(&mut self) -> Self {
        let this = &*self;
        let count = this.places.len();
        // The best neighbor that is still alone.
        let choice = |partner: &[u32], v: usize| {
            let own = &this.places[v];
            let mut best = ((f32::NEG_INFINITY, 0), v as u32);
            if partner[v] as usize != v {
                return best.1;
            }
            for &(other, _) in this.around(v) {
                if partner[other as usize] != other {
                    continue;
                }
                let [a, b] = [this.area[v], this.area[other as usize]].map(|area| area.max(1e-12));
                let turned = own.normal.dot(this.places[other as usize].normal);
                // Of equal pairs both ends have to prefer the same one.
                let mix = (v as u32 ^ other).wrapping_mul(0x9e37_79b9);
                let score = (turned * a.min(b) / a.max(b), mix);
                if score > best.0 {
                    best = (score, other);
                }
            }
            best.1
        };
        // First those that are the best for each other, then what is left in order.
        let mut partner: Vec<u32> = (0..count as u32).collect();
        for _ in 0..3 {
            let wanted: Vec<u32> = (0..count)
                .into_par_iter()
                .with_min_len(1024)
                .map(|v| choice(&partner, v))
                .collect();
            for (v, &other) in wanted.iter().enumerate() {
                if other as usize != v && wanted[other as usize] as usize == v {
                    partner[v] = other;
                }
            }
        }
        for v in 0..count {
            if partner[v] as usize == v {
                let other = choice(&partner, v);
                partner[v] = other;
                partner[other as usize] = v as u32;
            }
        }
        // Neighbors keep numbers close to each other.
        let mut parents = vec![0; count];
        let mut members: Vec<[u32; 2]> = Vec::with_capacity(count / 2 + 1);
        for (v, &other) in (0..).zip(&partner) {
            if v <= other {
                parents[v as usize] = members.len() as u32;
                parents[other as usize] = members.len() as u32;
                members.push([v, other]);
            }
        }
        let joined: Vec<(Place, Rule, f32)> = members
            .par_iter()
            .map(|&[a, b]| this.joined(a as usize, b as usize))
            .collect();
        /// Members handled one after the other.
        const RUN: usize = 1024;
        let runs = members.par_chunks(RUN).enumerate();
        let runs: Vec<_> = runs
            .map(|(run, members)| {
                let mut links: Vec<(u32, f32)> = Vec::with_capacity(RUN * 8);
                let mut ends = Vec::with_capacity(RUN);
                for (own, &[a, b]) in (run * RUN..).zip(members) {
                    let from = links.len();
                    let second = if a == b { &[] } else { this.around(b as usize) };
                    for &(other, weight) in this.around(a as usize).iter().chain(second) {
                        let other = parents[other as usize];
                        if other as usize == own {
                            continue;
                        }
                        let mut known = links[from..].iter_mut();
                        match known.find(|(known, _)| *known == other) {
                            Some((_, sum)) => *sum += weight,
                            None => links.push((other, weight)),
                        }
                    }
                    ends.push(links.len() as u32);
                }
                (links, ends)
            })
            .collect();
        let mut next = Self {
            places: joined.iter().map(|(place, ..)| *place).collect(),
            rules: joined.iter().map(|(_, rule, _)| *rule).collect(),
            area: joined.iter().map(|(.., area)| *area).collect(),
            starts: vec![0],
            links: Vec::with_capacity(this.links.len() / 2),
            parents: Vec::new(),
        };
        for (links, ends) in runs {
            let first = next.links.len() as u32;
            next.links.extend(links);
            next.starts.extend(ends.into_iter().map(|end| first + end));
        }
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

    fn smooth_directions(&self, rounds: usize, directions: &mut Vec<Vec3>) {
        repeat(rounds, directions, |v, directions| {
            let (place, rule) = (&self.places[v], &self.rules[v]);
            if rule.through.is_some() && rule.slides && rule.pull >= 1.0 {
                return rule.direction;
            }
            let mut sum = Vec3::ZERO;
            for &(other, weight) in self.around(v) {
                let neighbor = &self.places[other as usize];
                if neighbor.undirected {
                    continue;
                }
                let direction = directions.at(other as usize);
                let (own, theirs, direction) = match place.ridge != neighbor.ridge {
                    false => (place.normal, neighbor.normal, direction),
                    // On a ridge the normal of the other one counts.
                    true => {
                        let normal = if place.ridge {
                            neighbor.normal
                        } else {
                            place.normal
                        };
                        (
                            normal,
                            normal,
                            flatten(direction, normal).normalize_or_zero(),
                        )
                    }
                };
                let (x, y) = match sum == Vec3::ZERO {
                    true => (Vec3::ZERO, direction),
                    false => matching((sum, own), (direction, theirs)),
                };
                sum = x + y * weight;
            }
            let mut sum = flatten(sum, place.normal).normalize_or_zero();
            if rule.pull > 0.0 && rule.direction != Vec3::ZERO {
                let wanted = flatten(rule.direction, place.normal).normalize_or_zero();
                if sum == Vec3::ZERO {
                    return wanted;
                }
                let (x, y) = matching((sum, place.normal), (wanted, place.normal));
                sum = (x * (1.0 - rule.pull) + y * rule.pull).normalize_or(x);
            }
            sum.normalize_or(directions.at(v))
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

    fn smooth_origins(&self, rounds: usize, directions: &[Vec3], origins: &mut Vec<Vec3>) {
        repeat(rounds, origins, |v, origins| {
            let place = &self.places[v];
            let mut sum = origins.at(v);
            let mut total = 0.0;
            // The steps of the own grid are the same for almost all neighbors.
            let usual = steps(directions[v], place.normal);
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
                let is_usual = !place.undirected && (!place.ridge || neighbor.ridge);
                let steps = match is_usual {
                    true => usual,
                    false => steps(towards[0], own.normal),
                };
                let first = Grid::along(steps, sum, size);
                let second = Grid::new(&theirs, towards[1], origins.at(other as usize), size);
                let (x, y, _) = meeting(&first, &second, between(&own, &theirs));
                let (p, q) = (first.at(x), second.at(y));
                sum = (p * total + q * weight) / (total + weight);
                total += weight;
                sum -= own.normal * own.normal.dot(sum - place.position);
            }
            let origin = self.admitted(v, sum);
            // Name the corner of the grid that is nearest to the vertex.
            let grid = Grid::along(usual, origin, place.size);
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
    /// Rounds of smoothing on each version of the surface.
    rounds: usize,
    cancel: Cancel,
}

impl Field {
    /// `directions` are the preferred directions by vertex and how much they count.
    pub fn new(
        work: &Work,
        directions: &[(Vec3, f32)],
        rounds: usize,
    ) -> Result<Self, OperationError> {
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
            rounds,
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
            level.smooth_directions(self.rounds, &mut directions);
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
            level.smooth_origins(self.rounds, &all[index], &mut origins);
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
