//! What someone else needs to follow rays through an object like [`super::bake`] does.
//!
//! Following millions of rays is what takes longest before a material shows for the
//! first time. A graphics card does it in a fraction of the time. Its results differ a
//! little, so they are never kept as measurements here.

use glam::{IVec3, Vec3};
use std::collections::HashMap;

use super::bake::Probes;
use super::inputs::{Bake, Lamp, SurfaceInputs};

/// A measurement that follows rays, as plain numbers.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Rays {
    Occlusion {
        reach: f32,
    },
    Thickness {
        reach: f32,
    },
    /// `to` is the direction towards the light, or its place if that is near.
    Shadow {
        to: Vec3,
        near: bool,
        /// Tangent of half the angle under which the light is seen.
        wide: f32,
    },
}

impl Rays {
    pub(super) fn of(bake: Bake) -> Option<Self> {
        Some(match bake {
            Bake::Edges { .. } | Bake::Cavities { .. } => return None,
            Bake::Occlusion { reach } => Self::Occlusion { reach },
            Bake::Thickness { reach } => Self::Thickness { reach },
            Bake::Shadow { light, softness } => {
                let (to, near) = match light {
                    Lamp::Far(to) => (to, false),
                    Lamp::Near(at) => (at, true),
                };
                Self::Shadow {
                    to,
                    near,
                    wide: super::bake::width_of(softness),
                }
            }
        })
    }

    /// Whether the rays start at every texel and not at the [`Spread`] only.
    pub fn at_every_texel(&self) -> bool {
        matches!(self, Self::Shadow { .. })
    }
}

/// The triangles of an object in a tree of boxes, in the units of its mesh.
#[derive(Clone, Debug, Default)]
pub struct Tree {
    /// For each box: least x, y and z, a number, greatest x, y and z, another number.
    /// The second number counts the triangles of an outer box, which begin at the first
    /// one. It is zero for an inner box, whose halves are the next box and the one that
    /// the first number names.
    pub boxes: Vec<[u32; 8]>,
    /// Three corners for each triangle, in the order of the boxes.
    pub corners: Vec<[f32; 4]>,
    /// Size of the object's axes: rays are divided by it.
    pub scale: Vec3,
    /// How far rays start from the surface.
    pub clearance: f32,
}

/// Probes on a large surface, and how to find those near a place.
#[derive(Clone, Debug, Default)]
pub struct Spread {
    /// The texel of each probe.
    pub texels: Vec<u32>,
    /// Place of each probe.
    pub places: Vec<[f32; 4]>,
    /// Smooth normal of each probe.
    pub normals: Vec<[f32; 4]>,
    /// Size of the cells of space.
    pub cell: f32,
    /// The cell x, y and z with its first probe and the one after its last. Each lies
    /// at the place that [`slot`] gives or in the next free one after it. The length
    /// is a power of two.
    pub cells: Vec<[i32; 5]>,
}

/// Where to look for a cell first.
fn slot(cell: IVec3, count: usize) -> usize {
    super::noise::hash(cell.x, cell.y, cell.z, 0) as usize & (count - 1)
}

impl SurfaceInputs {
    pub fn tree(&self) -> Tree {
        let (boxes, corners) = self.mesh().tree();
        Tree {
            boxes,
            corners,
            scale: self.sizes() * Vec3::ONE,
            clearance: self.clearance(),
        }
    }

    /// `None` for a small surface, of which each texel is measured.
    pub fn spread(&self) -> Option<Spread> {
        let Probes::Spread {
            cell,
            probes,
            cells,
        } = self.probes()
        else {
            return None;
        };
        let wide = |v: Vec3| v.extend(0.0).to_array();
        Some(Spread {
            texels: probes.iter().map(|p| p.texel).collect(),
            places: probes.iter().map(|p| wide(p.at)).collect(),
            normals: probes.iter().map(|p| wide(p.normal)).collect(),
            cell: *cell,
            cells: table(cells),
        })
    }
}

fn table(cells: &HashMap<IVec3, (u32, u32)>) -> Vec<[i32; 5]> {
    let count = (cells.len() * 2).next_power_of_two();
    // Cells without probes are never looked up by their range.
    let mut table = vec![[0; 5]; count];
    for (cell, (from, to)) in cells {
        let mut at = slot(*cell, count);
        while table[at][4] != 0 {
            at = (at + 1) & (count - 1);
        }
        table[at] = [cell.x, cell.y, cell.z, *from as i32, *to as i32];
    }
    table
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_cell_is_found_in_the_table() {
        let cells: HashMap<_, _> = (0..1000)
            .map(|i| {
                (
                    IVec3::new(i % 10, i / 10 % 10 - 5, -i / 100),
                    (i as u32, i as u32 + 1),
                )
            })
            .collect();
        let table = table(&cells);
        for (cell, (from, to)) in &cells {
            let mut at = slot(*cell, table.len());
            while table[at][..3] != cell.to_array() {
                assert_ne!(table[at][4], 0, "a gap before {cell}");
                at = (at + 1) & (table.len() - 1);
            }
            assert_eq!(table[at][3..], [*from as i32, *to as i32]);
        }
    }
}
