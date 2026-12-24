//! Filters over the complete surface. They keep its triangles.

use super::{Filter, MaskOperation};
use crate::chunking::ChunkedMesh;
use crate::deformation::perpendicular;
use crate::region::{Neighbors, Region};
use glam::{IVec3, Vec3};
use rayon::prelude::*;

/// Smoothing passes of a full filter.
const PASSES: f32 = 12.0;
/// Largest displacement of a full Inflate or Noise, as a share of the object size.
const HEIGHT: f32 = 0.05;
/// Features of the noise across the object.
const NOISE_SCALE: f32 = 40.0;

/// Every vertex, weighted by how free it is.
fn everything(mesh: &ChunkedMesh, masked_too: bool) -> Region {
    let bounds = mesh.bounds;
    let all = [(bounds.center(), bounds.size().length() + 1.0)];
    Region::gather(
        mesh,
        &all,
        |_, _, mask| {
            if masked_too { 1.0 } else { 1.0 - mask }
        },
    )
}

pub(super) fn mask(mesh: &ChunkedMesh, operation: MaskOperation) -> ChunkedMesh {
    let mut mesh = mesh.clone();
    let mut region = everything(&mesh, true);
    let around = |region: &mut Region, mesh: &ChunkedMesh, pick: fn(f32, f32) -> f32| {
        let neighbors = region.neighbors(mesh);
        let masks = region.map_neighbors(&neighbors, |sample, around| {
            around.fold(sample.mask, |mask, (.., other)| pick(mask, other))
        });
        for (sample, mask) in region.samples.iter_mut().zip(masks) {
            sample.mask = mask;
        }
    };
    let each = |region: &mut Region, change: fn(f32) -> f32| {
        let samples = region.samples.par_iter_mut();
        samples.for_each(|sample| sample.mask = change(sample.mask));
    };
    match operation {
        MaskOperation::Clear => each(&mut region, |_| 0.0),
        MaskOperation::Fill => each(&mut region, |_| 1.0),
        MaskOperation::Invert => each(&mut region, |mask| 1.0 - mask),
        MaskOperation::Sharpen => each(&mut region, |mask| {
            ((mask - 0.5) * 1.6 + 0.5).clamp(0.0, 1.0)
        }),
        MaskOperation::Grow => around(&mut region, &mesh, f32::max),
        MaskOperation::Shrink => around(&mut region, &mesh, f32::min),
        MaskOperation::Blur => {
            let neighbors = region.neighbors(&mesh);
            for _ in 0..3 {
                let means = region.neighbor_masks(&neighbors);
                for (sample, mean) in region.samples.iter_mut().zip(means) {
                    sample.mask += (mean - sample.mask) * 0.5;
                }
            }
        }
    }
    region.write_masks(&mut mesh);
    if matches!(
        operation,
        MaskOperation::Clear | MaskOperation::Invert | MaskOperation::Shrink
    ) {
        mesh.drop_empty_masks();
    }
    mesh
}

pub(super) fn filter(mesh: &ChunkedMesh, filter: Filter, amount: f32) -> ChunkedMesh {
    let mut mesh = mesh.clone();
    let amount = if amount.is_finite() {
        amount.clamp(0.0, 1.0)
    } else {
        0.0
    };
    if amount == 0.0 {
        return mesh;
    }
    let size = mesh.bounds.size().max_element();
    let mut region = everything(&mesh, false);
    let passes = (amount * PASSES).ceil();
    let step = amount * PASSES / passes;
    match filter {
        Filter::Smooth => {
            let neighbors = region.neighbors(&mesh);
            for _ in 0..passes as usize {
                toward_means(&mut region, &neighbors, |offset, _| offset * (0.6 * step));
            }
        }
        Filter::Relax => {
            let neighbors = region.neighbors(&mesh);
            for _ in 0..passes as usize {
                toward_means(&mut region, &neighbors, |offset, normal| {
                    perpendicular(offset, normal) * (0.6 * step)
                });
            }
        }
        Filter::Sharpen => {
            // Compare with a copy that lost its fine detail.
            let sharp: Vec<Vec3> = region.samples.iter().map(|s| s.position).collect();
            let neighbors = region.neighbors(&mesh);
            for _ in 0..4 {
                toward_means(&mut region, &neighbors, |offset, _| offset * 0.6);
            }
            let limit = size * HEIGHT;
            let targets: Vec<_> = sharp
                .iter()
                .zip(&region.samples)
                .map(|(sharp, s)| {
                    let detail = along(*sharp - s.position, s.normal);
                    *sharp + (detail * (amount * s.weight)).clamp_length_max(limit)
                })
                .collect();
            region.place(&targets);
        }
        Filter::Inflate => {
            displace(&mut region, |_| amount * size * HEIGHT);
        }
        Filter::Noise => {
            let scale = NOISE_SCALE / size.max(f32::MIN_POSITIVE);
            displace(&mut region, |at| {
                let value = noise(at * scale) + 0.5 * noise(at * (scale * 2.1));
                value / 1.5 * amount * size * HEIGHT * 0.4
            });
        }
    }
    region.write(&mut mesh);
    mesh
}

/// The part of a vector along a unit axis.
fn along(v: Vec3, axis: Vec3) -> Vec3 {
    axis * v.dot(axis)
}

fn displace(region: &mut Region, height: impl Fn(Vec3) -> f32 + Sync) {
    region.samples.par_iter_mut().for_each(|s| {
        s.position += s.normal * (height(s.position) * s.weight);
    });
}

/// Move every sample by a function of its offset to the mean of its neighbors and
/// its normal.
fn toward_means(
    region: &mut Region,
    neighbors: &Neighbors,
    step: impl Fn(Vec3, Vec3) -> Vec3 + Sync,
) {
    let targets: Vec<_> = region
        .neighbor_means(neighbors)
        .into_par_iter()
        .zip(&region.samples)
        .map(|(mean, s)| s.position + step(mean - s.position, s.normal) * s.weight)
        .collect();
    region.place(&targets);
}

/// Smooth noise in space from -1 to 1.
fn noise(at: Vec3) -> f32 {
    let cell = at.floor();
    let t = at - cell;
    let t = t * t * (3.0 - 2.0 * t);
    let cell = cell.as_ivec3();
    let value = |x, y, z| {
        let corner = (cell + IVec3::new(x, y, z)).as_uvec3();
        let mut hash = corner.x.wrapping_mul(0x8da6_b343)
            ^ corner.y.wrapping_mul(0xd816_3841)
            ^ corner.z.wrapping_mul(0xcb1a_b31f);
        hash = (hash ^ (hash >> 15)).wrapping_mul(0x2c1b_3c6d);
        hash = (hash ^ (hash >> 12)).wrapping_mul(0x297a_2d39);
        (hash ^ (hash >> 15)) as f32 / u32::MAX as f32 * 2.0 - 1.0
    };
    let mix = |a: f32, b: f32, t: f32| a + (b - a) * t;
    let row = |y, z| mix(value(0, y, z), value(1, y, z), t.x);
    let plane = |z| mix(row(0, z), row(1, z), t.y);
    mix(plane(0), plane(1), t.z)
}
