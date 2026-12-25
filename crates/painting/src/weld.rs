//! Joining the points of a render mesh that lie at the same place.
//!
//! Nearly all copies of a point equal it to the last bit, and all others are far
//! apart. Several threads find that out with a shared table. What is left are the few
//! points close to another one, which are joined one after the other.

use crate::threads;
use glam::{I64Vec3, Vec3};
use std::collections::HashMap;
use std::hash::{BuildHasherDefault, Hasher};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};

/// Vertices closer than this fraction of the mesh extent are one vertex.
/// Generated primitives do not close their seams bit-exactly.
pub(crate) const WELD_FRACTION: f32 = 1.0e-5;
/// Points that are worth a thread.
const SHARE: usize = 1 << 15;
const NONE: u32 = u32::MAX;

/// The different places, in the order in which they first come, and the number of the
/// place of every point.
pub(crate) fn weld(input: &[[f32; 3]]) -> (Vec<Vec3>, Vec<u32>) {
    let mut min = Vec3::splat(f32::INFINITY);
    let mut max = Vec3::splat(f32::NEG_INFINITY);
    for p in input {
        min = min.min(Vec3::from(*p));
        max = max.max(Vec3::from(*p));
    }
    let tolerance = ((max - min).max_element() * WELD_FRACTION).max(f32::MIN_POSITIVE);
    let point = |i: u32| Vec3::from(input[i as usize]);
    let first = first_equal(input);
    let close = close_to_others(input, &first, min, tolerance);
    let is_close = |i: u32| close[first[i as usize] as usize].load(Relaxed);

    // The first point at the place of every point.
    let mut leader = first.clone();
    let count = input.len() as u32;
    join_in_turn((0..count).filter(|i| is_close(*i)), point, min, tolerance)
        .into_iter()
        .for_each(|(i, joined)| leader[i as usize] = joined);
    drop((first, close));

    let leaders = threads::parts(count as usize, SHARE, |range| {
        let own = range.filter(|i| leader[*i as usize] == *i);
        own.collect::<Vec<u32>>()
    })
    .concat();
    let positions = threads::each(leaders.len(), |i| point(leaders[i as usize]));
    let mut number = vec![0; input.len()];
    for (i, leader) in leaders.iter().enumerate() {
        number[*leader as usize] = i as u32;
    }
    let remap = threads::each(input.len(), |i| number[leader[i as usize] as usize]);
    (positions, remap)
}

fn mixed(words: [u64; 3]) -> u64 {
    let mix =
        |hash: u64, word: u64| (hash.rotate_left(23) ^ word).wrapping_mul(0x9E37_79B9_7F4A_7C15);
    let hash = words.into_iter().fold(0, mix);
    hash ^ (hash >> 29)
}

/// Numbers by something that they have in common. Several threads fill it at once.
struct Table {
    /// One more than a number, or zero.
    slots: Vec<AtomicU32>,
}

impl Table {
    fn new(count: usize) -> Self {
        let size = (2 * count).next_power_of_two();
        Self {
            slots: (0..size).map(|_| AtomicU32::new(0)).collect(),
        }
    }
    /// The place of a number that `same` accepts, and that number. If there is none, a
    /// free place.
    fn find(&self, hash: u64, same: impl Fn(u32) -> bool) -> (&AtomicU32, u32) {
        let mask = self.slots.len() - 1;
        let mut at = hash as usize & mask;
        loop {
            let slot = &self.slots[at];
            match slot.load(Relaxed) {
                0 => return (slot, NONE),
                taken if same(taken - 1) => return (slot, taken - 1),
                _ => at = (at + 1) & mask,
            }
        }
    }
    /// Let `number` follow what `same` accepts. `link` gets the number that it takes
    /// the place of, or [`NONE`], and says which of the two is to stand there.
    fn add(&self, number: u32, hash: u64, same: impl Fn(u32) -> bool, link: impl Fn(u32) -> u32) {
        loop {
            let (slot, known) = self.find(hash, &same);
            let old = if known == NONE { 0 } else { known + 1 };
            let new = link(known) + 1;
            debug_assert!(known != NONE || new == number + 1);
            if slot.compare_exchange(old, new, Relaxed, Relaxed).is_ok() {
                return;
            }
        }
    }
}

/// For every point the first one with the same coordinates.
fn first_equal(input: &[[f32; 3]]) -> Vec<u32> {
    // Zero has two signs that mean the same place.
    let bits = |i: u32| input[i as usize].map(|v| (v + 0.0).to_bits());
    let hash = |bits: [u32; 3]| mixed(bits.map(u64::from));
    let table = Table::new(input.len());
    threads::parts(input.len(), SHARE, |range| {
        for i in range {
            let own = bits(i);
            table.add(
                i,
                hash(own),
                |other| bits(other) == own,
                |known| known.min(i),
            );
        }
    });
    threads::each(input.len(), |i| {
        let own = bits(i);
        table.find(hash(own), |other| bits(other) == own).1
    })
}

/// Which of the first points have another one within the tolerance.
fn close_to_others(
    input: &[[f32; 3]],
    first: &[u32],
    min: Vec3,
    tolerance: f32,
) -> Vec<AtomicBool> {
    // So large that most points need a look at one cell only, and so small that few
    // share it.
    let size = tolerance * 16.0;
    let point = |i: u32| Vec3::from(input[i as usize]);
    let cell = |p: Vec3| ((p - min) / size).floor().as_i64vec3();
    let hash = |cell: I64Vec3| mixed(cell.to_array().map(|v| v as u64));
    let firsts = |range: std::ops::Range<u32>| range.filter(|i| first[*i as usize] == *i);
    // The points of a cell form a chain that begins in the table.
    let table = Table::new(input.len());
    let next: Vec<AtomicU32> = (0..input.len()).map(|_| AtomicU32::new(NONE)).collect();
    threads::parts(input.len(), SHARE, |range| {
        for i in firsts(range) {
            let own = cell(point(i));
            table.add(
                i,
                hash(own),
                |other| cell(point(other)) == own,
                |known| {
                    next[i as usize].store(known, Relaxed);
                    i
                },
            );
        }
    });
    let is_close = |i: u32| {
        let p = point(i);
        let reach = Vec3::splat(tolerance);
        let (low, high) = (cell(p - reach), cell(p + reach));
        let mut cells = (low.x..=high.x).flat_map(|x| {
            (low.y..=high.y).flat_map(move |y| (low.z..=high.z).map(move |z| I64Vec3::new(x, y, z)))
        });
        cells.any(|near| {
            let mut other = table.find(hash(near), |o| cell(point(o)) == near).1;
            while other != NONE {
                if other != i && point(other).distance_squared(p) <= tolerance * tolerance {
                    return true;
                }
                other = next[other as usize].load(Relaxed);
            }
            false
        })
    };
    let close: Vec<AtomicBool> = (0..input.len()).map(|_| AtomicBool::new(false)).collect();
    threads::parts(input.len(), SHARE, |range| {
        for i in firsts(range) {
            if is_close(i) {
                close[i as usize].store(true, Relaxed);
            }
        }
    });
    close
}

/// Hashing for grid cells. Their coordinates come from the mesh, not from outside
/// the program, and the standard hasher would take most of the time.
#[derive(Default)]
struct CellHasher(u64);

impl Hasher for CellHasher {
    fn finish(&self) -> u64 {
        self.0 ^ (self.0 >> 29)
    }
    fn write(&mut self, bytes: &[u8]) {
        for byte in bytes {
            self.write_i64(i64::from(*byte));
        }
    }
    fn write_i64(&mut self, value: i64) {
        self.0 = (self.0.rotate_left(23) ^ value as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15);
    }
}

/// Join points with an earlier one within the tolerance. Points that joined another one
/// attract no further ones. Returns each point with the one that it stands for.
fn join_in_turn(
    points: impl Iterator<Item = u32>,
    place: impl Fn(u32) -> Vec3,
    min: Vec3,
    tolerance: f32,
) -> Vec<(u32, u32)> {
    let size = tolerance * 4.0;
    let key = |p: Vec3| ((p - min) / size).floor().as_i64vec3();
    let mut cells: HashMap<I64Vec3, Vec<u32>, BuildHasherDefault<CellHasher>> = HashMap::default();
    let mut out = Vec::new();
    for i in points {
        let p = place(i);
        let reach = Vec3::splat(tolerance);
        let (low, high) = (key(p - reach), key(p + reach));
        let near = (low.x..=high.x).flat_map(|x| {
            (low.y..=high.y).flat_map(move |y| (low.z..=high.z).map(move |z| I64Vec3::new(x, y, z)))
        });
        let found = near
            .filter_map(|cell| cells.get(&cell))
            .flatten()
            .find(|other| place(**other).distance_squared(p) <= tolerance * tolerance)
            .copied();
        if found.is_none() {
            cells.entry(key(p)).or_default().push(i);
        }
        out.push((i, found.unwrap_or(i)));
    }
    out
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// The plain version that the fast one must agree with.
    pub(crate) fn weld_reference(input: &[[f32; 3]]) -> (Vec<Vec3>, Vec<u32>) {
        let mut min = Vec3::splat(f32::INFINITY);
        let mut max = Vec3::splat(f32::NEG_INFINITY);
        for p in input {
            min = min.min(Vec3::from(*p));
            max = max.max(Vec3::from(*p));
        }
        let tolerance = ((max - min).max_element() * WELD_FRACTION).max(f32::MIN_POSITIVE);
        let cell = tolerance * 4.0;
        let key = |p: Vec3| ((p - min) / cell).floor().as_i64vec3();
        let mut cells: HashMap<glam::I64Vec3, Vec<u32>> = HashMap::with_capacity(input.len());
        let mut positions: Vec<Vec3> = Vec::with_capacity(input.len());
        let mut remap = Vec::with_capacity(input.len());
        for p in input {
            let p = Vec3::from(*p);
            let (low, high) = (
                key(p - Vec3::splat(tolerance)),
                key(p + Vec3::splat(tolerance)),
            );
            let mut found = None;
            'search: for x in low.x..=high.x {
                for y in low.y..=high.y {
                    for z in low.z..=high.z {
                        let Some(ids) = cells.get(&glam::I64Vec3::new(x, y, z)) else {
                            continue;
                        };
                        found = ids.iter().copied().find(|&i| {
                            positions[i as usize].distance_squared(p) <= tolerance * tolerance
                        });
                        if found.is_some() {
                            break 'search;
                        }
                    }
                }
            }
            remap.push(found.unwrap_or_else(|| {
                let id = positions.len() as u32;
                positions.push(p);
                cells.entry(key(p)).or_default().push(id);
                id
            }));
        }
        (positions, remap)
    }

    #[test]
    fn close_points_join_as_if_one_came_after_the_other() {
        let mut state = 7u64;
        let mut roll = |sides: u64| {
            state = state.wrapping_mul(0x5851_F42D_4C95_7F2D).wrapping_add(11);
            (state >> 33) % sides
        };
        for (cells, step) in [(3, 0.4), (40, 0.6), (3000, 0.7), (3, 4.0)] {
            // Steps in parts of the tolerance around places that come again and again.
            let mut input = vec![[0.0; 3], [-0.0, 0.0, -0.0], [1.0, 1.0, 1.0]];
            input.extend((0..90_000).map(|_| {
                let place = roll(cells) as f32 / cells as f32;
                [0.2, 0.3, 0.5].map(|scale| {
                    place * scale + roll(5) as f32 * step * WELD_FRACTION - 2.0 * WELD_FRACTION
                })
            }));
            let (positions, remap) = weld(&input);
            let (expected, places) = weld_reference(&input);
            assert_eq!(positions.len(), expected.len());
            assert!(positions == expected && remap == places);
        }
    }
}
