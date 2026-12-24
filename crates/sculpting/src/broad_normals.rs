//! Direction of the surface at the scale of the brush.
//!
//! Moving every vertex along its own normal amplifies any unevenness from dab to dab
//! until the surface crumples and folds. The averages here change only over a good part
//! of the brush. They come from a coarse grid around the dab, so neither their cost per
//! vertex nor their reach depends on the density of the mesh.

use crate::region::Sample;
use glam::{DVec3, IVec3, Vec3};
use rayon::prelude::*;

/// Distance between grid nodes in brush radii.
const CELL: f32 = 0.4;
/// Nodes on each side of the center. The outermost cells contain the brush border.
const HALF: i32 = 3;
const SIDE: i32 = 2 * HALF + 1;
const NODES: usize = (SIDE * SIDE * SIDE) as usize;

/// Sums of normals at a node, one for each direction along the three axes. A normal
/// counts for the directions it leans to, so the two sides of a thin part, or of a
/// ridge, do not mix.
type Node = [[DVec3; 2]; 3];

struct Place {
    node: IVec3,
    rest: Vec3,
}

impl Place {
    fn new(offset: Vec3) -> Self {
        let at = offset / CELL;
        let node = at
            .floor()
            .clamp(Vec3::splat(-HALF as f32), Vec3::splat((HALF - 1) as f32));
        Self {
            node: node.as_ivec3() + IVec3::splat(HALF),
            rest: (at - node).clamp(Vec3::ZERO, Vec3::ONE),
        }
    }

    /// The nodes of the cell with their shares.
    fn nodes(&self) -> impl Iterator<Item = (usize, f32)> {
        (0..8).map(|corner| {
            let step = IVec3::new(corner & 1, corner >> 1 & 1, corner >> 2);
            let IVec3 { x, y, z } = self.node + step;
            let share = Vec3::select(step.cmpeq(IVec3::ONE), self.rest, Vec3::ONE - self.rest);
            (
                ((z * SIDE + y) * SIDE + x) as usize,
                share.element_product(),
            )
        })
    }
}

/// Averaged unit normal for every sample. Samples without influence do not count.
pub(crate) fn broad_normals(samples: &[Sample], center: Vec3, radius: f32) -> Vec<Vec3> {
    let place = |sample: &Sample| Place::new((sample.position - center) / radius);
    // Blocks of a fixed size keep the sums independent of the number of threads.
    let sums: Vec<Vec<Node>> = samples
        .par_chunks(8192)
        .map(|samples| {
            let mut nodes = vec![Node::default(); NODES];
            for sample in samples.iter().filter(|sample| sample.weight > 0.0) {
                let normal = sample.normal;
                for (node, share) in place(sample).nodes() {
                    for axis in 0..3 {
                        let lean = normal[axis];
                        let sum = &mut nodes[node][axis][usize::from(lean < 0.0)];
                        *sum += (normal * (lean * lean * share)).as_dvec3();
                    }
                }
            }
            nodes
        })
        .collect();
    let mut nodes = vec![Node::default(); NODES];
    for part in &sums {
        for (node, part) in nodes
            .iter_mut()
            .flatten()
            .flatten()
            .zip(part.iter().flatten().flatten())
        {
            *node += *part;
        }
    }
    let gather = |sample: &Sample| {
        let normal = sample.normal;
        let mut sum = DVec3::ZERO;
        for (node, share) in place(sample).nodes() {
            for axis in 0..3 {
                let lean = normal[axis];
                sum += nodes[node][axis][usize::from(lean < 0.0)] * f64::from(lean * lean * share);
            }
        }
        sum.try_normalize().map_or(normal, |sum| sum.as_vec3())
    };
    samples.par_iter().with_min_len(2048).map(gather).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(position: Vec3, normal: Vec3) -> Sample {
        Sample {
            position,
            normal,
            weight: 1.0,
            mask: 0.0,
            layer: 0.0,
        }
    }

    #[test]
    fn ripples_vanish_and_thin_parts_keep_two_sides() {
        let mut samples = Vec::new();
        for x in -20..=20 {
            for y in -20..=20 {
                let at = Vec3::new(x as f32, y as f32, 0.0) * 0.045;
                if at.length() > 0.95 {
                    continue;
                }
                let lean = Vec3::new((x as f32 * 1.7).sin(), (y as f32 * 1.3).cos(), 0.0);
                for side in [1.0, -1.0] {
                    let normal = (Vec3::Z * side + lean).normalize();
                    samples.push(sample(at + Vec3::Z * side * 0.02, normal));
                }
            }
        }
        for (sample, normal) in samples.iter().zip(broad_normals(&samples, Vec3::ZERO, 1.0)) {
            let side = sample.position.z.signum();
            assert!(
                normal.dot(Vec3::Z * side) > 0.85,
                "{} {normal}",
                sample.position
            );
        }
    }

    #[test]
    fn a_ball_swells_in_every_direction() {
        let mut samples = Vec::new();
        for i in 0..2000 {
            let z = 1.0 - (i as f32 + 0.5) / 1000.0;
            let turn = i as f32 * 2.399_963;
            let flat = (1.0 - z * z).sqrt();
            let normal = Vec3::new(flat * turn.cos(), flat * turn.sin(), z);
            samples.push(sample(normal * 0.5, normal));
        }
        for (sample, normal) in samples.iter().zip(broad_normals(&samples, Vec3::ZERO, 1.0)) {
            assert!(normal.dot(sample.normal) > 0.9, "{normal}");
        }
    }
}
