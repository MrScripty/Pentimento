//! Soft light and blurred reflections of a panorama.
//!
//! The renderer looks both up in cube textures. The reflections have one level for each
//! of some roughnesses, in which every texel is a mean of the panorama weighted by how
//! much such a surface reflects from there. Lamps are small and very bright, so a mean
//! of few samples would show as blotches. Here everything but the sharpest part of a
//! reflection is a sum over the whole panorama, which has no such noise.

mod cube;
mod lobe;

use super::environment::{Environment, HalfPixel, Level, PreviewPixel, cube_image};
use bevy::image::Image;
use bevy::math::Vec3;
use cube::{Cube, Sum};
use lobe::Lobe;
use rayon::prelude::*;

/// Edge of the sharpest level. The levels below it are still fine enough for what they
/// show, down to the roughest surface.
// WebGL builds these on the browser event loop. Only the viewport uses
// these reduced maps. A saved render samples the original panorama.
const EDGE: usize = if cfg!(target_arch = "wasm32") {
    128
} else {
    1024
};
/// The engine spreads the roughness from zero to one evenly over the levels.
const LEVELS: usize = EDGE.ilog2() as usize;
/// Edge of the soft light.
const SOFT_EDGE: usize = if cfg!(target_arch = "wasm32") { 8 } else { 32 };
/// Edge of what is summed up in full.
const SUM_EDGE: usize = 2 * SOFT_EDGE;
/// Angle around the mirrored direction, in radians, outside of which even a sharp
/// reflection is smooth enough to be summed up from `SUM_EDGE`.
const NEAR: f32 = 0.1;
/// Samples within that angle.
const SAMPLES: usize = if cfg!(target_arch = "wasm32") {
    32
} else {
    128
};

/// What the renderer needs to light a scene from all around.
pub(super) struct Lighting {
    pub diffuse: Image,
    pub specular: Image,
}

/// Work out the light of a panorama. This takes some processor seconds.
pub(super) fn lighting(environment: &Environment) -> Lighting {
    if environment.managed() {
        lighting_as::<HalfPixel>(environment)
    } else {
        lighting_as::<u32>(environment)
    }
}

fn lighting_as<P: PreviewPixel>(environment: &Environment) -> Lighting {
    let panorama = environment.level();
    let (sharp, reduced) = sharpest::<P>(&panorama);
    drop(panorama);
    let levels = reduced_levels(reduced);
    let small = levels.iter().find(|level| level.edge() == SUM_EDGE);
    let sum = Sum::new(small.expect("there is a level of every size"));
    let soft = Cube::new(SOFT_EDGE, |normal| sum.mean(normal, |facing| facing));
    let blurred = (1..LEVELS).map(|level| {
        let edge = EDGE >> level;
        let lobe = Lobe::new(level as f32 / (LEVELS - 1) as f32);
        blurred(&levels, &sum, &lobe, edge).packed()
    });
    let specular: Vec<Vec<P>> = std::iter::once(sharp).chain(blurred).collect();
    Lighting {
        diffuse: cube_image(SOFT_EDGE as u32, &[soft.packed::<P>()]),
        specular: cube_image(EDGE as u32, &specular),
    }
}

/// The mirrored panorama, and the same at half its size.
fn sharpest<P: PreviewPixel>(panorama: &Level) -> (Vec<P>, Cube) {
    let half = EDGE / 2;
    let groups: Vec<([P; 4], Vec3)> = (0..half * half * 6)
        .into_par_iter()
        .map(|i| {
            let (face, x, y) = (i / (half * half), i % half * 2, i / half % half * 2);
            let light = [(0, 0), (1, 0), (0, 1), (1, 1)].map(|(right, down)| {
                let direction = cube::direction(face, EDGE, x + right, y + down);
                panorama.at(cube::in_the_world(direction))
            });
            (light.map(P::encode), light.iter().sum::<Vec3>() / 4.0)
        })
        .collect();
    let texel = |i: usize| {
        let (face, x, y) = (i / (EDGE * EDGE), i % EDGE, i / EDGE % EDGE);
        groups[(face * half + y / 2) * half + x / 2].0[y % 2 * 2 + x % 2]
    };
    let sharp = (0..EDGE * EDGE * 6).into_par_iter().map(texel).collect();
    let reduced = groups.into_par_iter().map(|(_, light)| light).collect();
    (sharp, Cube::from_texels(half, reduced))
}

/// The cube and its halves down to a single texel on each side.
fn reduced_levels(first: Cube) -> Vec<Cube> {
    let mut levels = vec![first];
    while let Some(next) = levels.last().and_then(Cube::half) {
        levels.push(next);
    }
    levels
}

/// The panorama as a surface of one roughness reflects it.
fn blurred(levels: &[Cube], sum: &Sum, lobe: &Lobe, edge: usize) -> Cube {
    // Several texels across what a point of light becomes. The rest only fills in.
    let across = std::f32::consts::FRAC_PI_2 / lobe.width();
    let own = ((across * 5.0) as usize).next_power_of_two();
    let own = own.clamp(SOFT_EDGE, levels[0].edge()).min(edge);
    let made = if lobe.width() < NEAR * 2.0 {
        let far = Cube::new(SUM_EDGE, |normal| {
            sum.mean(normal, |facing| lobe.far(facing))
        });
        let samples = lobe.samples(SAMPLES, levels[0].edge());
        let near = lobe.near_part();
        Cube::new(own, |normal| {
            let light = cube::blend(levels, &samples, normal);
            far.at(normal).lerp(light, near)
        })
    } else {
        Cube::new(own, |normal| sum.mean(normal, |facing| lobe.whole(facing)))
    };
    match own == edge {
        true => made,
        false => Cube::new(edge, |direction| made.at(direction)),
    }
}

#[cfg(test)]
pub(super) mod tests;
