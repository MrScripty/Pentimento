//! How strongly a dab acts on each point of the surface.

use crate::brush::BrushPreset;
use crate::deformation::{DabInfo, perpendicular};
use crate::types::DeformationType;
use glam::{Vec2, Vec3};

/// Reach of the elastic tool in brush radii. Its effect fades out before.
const ELASTIC_REACH: f32 = 3.0;

/// Distance from the center, in brush radii, within which a tool can act.
pub(crate) fn reach(tool: DeformationType) -> f32 {
    match tool {
        DeformationType::ElasticGrab => ELASTIC_REACH,
        DeformationType::ClayStrips => std::f32::consts::SQRT_2,
        _ => 1.0,
    }
}

/// Influence of a dab on a point with a normal, 0 to 1, without the mask.
pub(crate) fn influence(preset: &BrushPreset, dab: &DabInfo, position: Vec3, normal: Vec3) -> f32 {
    let tool = preset.deformation_type;
    let offset = (position - dab.position) / dab.radius;
    let distance = offset.length();
    if distance.is_nan() || distance > reach(tool) {
        return 0.0;
    }
    let falloff = |distance: f32| match distance <= 1.0 {
        true => preset
            .falloff
            .evaluate_with_hardness(distance, preset.hardness),
        false => 0.0,
    };
    let mut weight = match tool {
        DeformationType::ElasticGrab => {
            let edge = ((ELASTIC_REACH - distance) / (0.3 * ELASTIC_REACH)).clamp(0.0, 1.0);
            elastic_strength(distance) * edge * edge * (3.0 - 2.0 * edge)
        }
        // A square that lies along the stroke. The first dab has no direction yet.
        DeformationType::ClayStrips if dab.direction.is_some() => {
            let [along, across] = dab.frame;
            let height = offset.dot(dab.normal).abs();
            match height <= 1.0 {
                true => falloff(offset.dot(along).abs().max(offset.dot(across).abs())),
                false => 0.0,
            }
        }
        // Measured beside the axis, so a cut stays as narrow as it started.
        DeformationType::DrawSharp => match distance <= 1.0 {
            true => falloff(perpendicular(offset, dab.normal).length()),
            false => 0.0,
        },
        _ => falloff(distance),
    };
    if weight <= 0.0 {
        return 0.0;
    }
    if preset.front_faces_only {
        let facing = (normal.dot(dab.normal) / 0.25).clamp(0.0, 1.0);
        weight *= facing * facing * (3.0 - 2.0 * facing);
    }
    if preset.alpha != crate::alpha::Alpha::None && !tool.is_anchored() {
        weight *= preset.alpha.height(unrolled(offset, dab));
    }
    weight
}

/// Place of a point on the pattern of the brush. The surface is unrolled around the
/// center of the dab: the pattern keeps its size where the surface bends away
/// instead of being drawn out into streaks.
fn unrolled(offset: Vec3, dab: &DabInfo) -> Vec2 {
    let [along, across] = dab.frame;
    let beside = Vec2::new(offset.dot(along), offset.dot(across));
    let beside = beside.normalize_or_zero() * offset.length();
    beside + Vec2::X * (dab.travelled / dab.radius)
}

/// Largest part of a pull that arrives at a distance.
pub(crate) fn elastic_strength(distance: f32) -> f32 {
    let (follow, toward) = elastic(distance);
    follow.abs() + toward * distance * distance
}

/// Response of an elastic solid at a distance from a pulled point, in brush radii:
/// the part that follows the pull and the part along the direction to the point
/// (times the square of the distance).
///
/// This combines three regularized Kelvinlets so that the far field cancels
/// (de Goes and James, "Regularized Kelvinlets", 2017). It keeps the volume.
pub(crate) fn elastic(distance: f32) -> (f32, f32) {
    // Stiffness with a Poisson ratio of 0.45, nearly incompressible.
    const A: f32 = 1.0;
    const B: f32 = A / (4.0 * (1.0 - 0.45));
    const SCALES: [f32; 3] = [0.8, 1.05, 1.4];
    let [e1, e2, e3] = SCALES.map(|e| e * e);
    let shares = [1.0, -(e3 - e1) / (e3 - e2), (e2 - e1) / (e3 - e2)];
    let (mut follow, mut toward, mut center) = (0.0, 0.0, 0.0);
    for (scale, share) in SCALES.into_iter().zip(shares) {
        let reach = (distance * distance + scale * scale).sqrt();
        let cube = reach * reach * reach;
        follow += share * ((A - B) / reach + A * 0.5 * scale * scale / cube);
        toward += share * B / cube;
        center += share * (1.5 * A - B) / scale;
    }
    (follow / center, toward / center)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_elastic_pull_follows_at_the_center_and_ends_within_reach() {
        let (follow, _) = elastic(0.0);
        assert!((follow - 1.0).abs() < 1e-5);
        let half = elastic_strength(0.6);
        assert!(half > 0.4 && half < 0.9, "{half}");
        assert!(elastic_strength(ELASTIC_REACH * 0.7) < 0.1);
        assert!(elastic_strength(ELASTIC_REACH) < 0.03);
        let mut last = 1.1;
        for step in 0..30 {
            let (follow, toward) = elastic(step as f32 * 0.1);
            let along = follow + toward * (step as f32 * 0.1).powi(2);
            assert!(along < last, "{step}: {along}");
            last = along;
        }
    }
}
