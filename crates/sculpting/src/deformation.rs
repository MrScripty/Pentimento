//! Displacement of the vertices under a dab.
//!
//! Each tool is a pure function from the brush samples to target positions, in
//! mesh-local units. Two rules hold for every tool:
//!
//! - Displacement is proportional to the brush radius, so a tool feels the same on
//!   a millimetre-sized model and a hundred-metre one.
//! - A dab moves in proportion to the travel it covers (its spacing), so a stroke
//!   has the same effect however densely its dabs are placed.

use crate::region::Sample;
use crate::types::DeformationType;
use glam::{DVec3, Vec3};
use rayon::prelude::*;

/// Spacing at which the tool rates below are expressed.
const REFERENCE_SPACING: f32 = 0.25;
/// Largest displacement of one full-strength dab, as a fraction of the radius.
const DISPLACEMENT_RATE: f32 = 0.1;
/// Fractions of the remaining distance covered by one full-strength dab.
const PULL_RATE: f32 = 0.3;
const PINCH_RATE: f32 = 0.25;
const FLATTEN_RATE: f32 = 0.6;
/// Smoothing passes of one full-strength dab.
const SMOOTH_PASSES: f32 = 4.0;
/// One pass moves at most this far toward the neighbor mean. A full step can
/// oscillate between two alternating states on regular grids.
const SMOOTH_STEP: f32 = 0.8;

/// One dab, in mesh-local space.
#[derive(Debug, Clone, Copy)]
pub struct DabInfo {
    pub position: Vec3,
    pub normal: Vec3,
    pub radius: f32,
    /// 0 to 1.
    pub strength: f32,
    /// Distance between dabs as a fraction of the radius; 0 for one dab per input.
    pub spacing: f32,
    /// Direction of stroke travel, unknown for the first dab.
    pub direction: Option<Vec3>,
    /// Reverse the tool (carve instead of raise, spread instead of gather).
    pub invert: bool,
}

impl DabInfo {
    fn strength(&self) -> f32 {
        self.strength.clamp(0.0, 1.0)
    }

    /// Travel covered by this dab relative to the reference spacing.
    fn travel(&self) -> f32 {
        if self.spacing > 0.0 {
            self.spacing / REFERENCE_SPACING
        } else {
            1.0
        }
    }

    /// Distance moved at the brush center by the displacing tools.
    fn displacement(&self) -> f32 {
        let sign = if self.invert { -1.0 } else { 1.0 };
        sign * DISPLACEMENT_RATE * self.radius * self.strength() * self.travel()
    }

    /// Part of the remaining distance covered by a converging tool. Repeated
    /// partial steps compose, so this never overshoots at any spacing.
    fn fraction(&self, rate: f32, weight: f32) -> f32 {
        1.0 - (1.0 - rate * self.strength() * weight).powf(self.travel())
    }
}

/// Weighted center and normal of the surface under the brush.
///
/// One triangle normal is noisy on detailed surfaces; the average follows the
/// shape at the scale of the brush. The far side of a thin part does not count.
pub(crate) fn area_plane(samples: &[Sample], dab: &DabInfo) -> (Vec3, Vec3) {
    let facing = dab.normal.normalize_or_zero();
    let total: DVec3 = samples
        .iter()
        .map(|s| s.normal.as_dvec3() * f64::from(s.weight))
        .sum();
    // A dab normal opposing the surface is a deliberate inward stroke.
    let side = if total.as_vec3().dot(facing) < 0.0 {
        -1.0
    } else {
        1.0
    };
    let (mut center, mut normal, mut weight) = (DVec3::ZERO, DVec3::ZERO, 0.0);
    for sample in samples {
        if sample.normal.dot(facing) * side > 0.0 {
            let w = f64::from(sample.weight);
            center += sample.position.as_dvec3() * w;
            normal += sample.normal.as_dvec3() * w;
            weight += w;
        }
    }
    let normal = (normal.as_vec3() * side).try_normalize().unwrap_or(facing);
    let center = if weight > 0.0 {
        (center / weight).as_vec3()
    } else {
        dab.position
    };
    (center, normal)
}

/// Target position of every sample, or `None` for tools which are not a function
/// of single samples: Smooth needs neighbors and Grab the stroke's drag.
pub(crate) fn displace(
    tool: DeformationType,
    dab: &DabInfo,
    samples: &[Sample],
) -> Option<Vec<Vec3>> {
    let each = |target: &(dyn Fn(&Sample) -> Vec3 + Sync)| {
        let samples = samples.par_iter().with_min_len(4096);
        Some(samples.map(target).collect())
    };
    // Spreading steps away from the center grow, so they are limited like a
    // displacement instead of a fraction of the distance.
    let limit = dab.displacement().abs();
    let converge = |offset: Vec3, fraction: f32, weight: f32| {
        if dab.invert {
            -(offset * fraction).clamp_length_max(limit * weight)
        } else {
            offset * fraction
        }
    };
    match tool {
        DeformationType::Push => {
            let (_, normal) = area_plane(samples, dab);
            let step = normal * dab.displacement();
            each(&|s| s.position + step * s.weight)
        }
        DeformationType::Inflate => {
            let step = dab.displacement();
            each(&|s| s.position + s.normal.normalize_or_zero() * (step * s.weight))
        }
        DeformationType::Pull => each(&|s| {
            let offset = dab.position - s.position;
            s.position + converge(offset, dab.fraction(PULL_RATE, s.weight), s.weight)
        }),
        DeformationType::Pinch => {
            let (_, normal) = area_plane(samples, dab);
            each(&|s| {
                let offset = perpendicular(dab.position - s.position, normal);
                s.position + converge(offset, dab.fraction(PINCH_RATE, s.weight), s.weight)
            })
        }
        DeformationType::Flatten => {
            let (center, normal) = area_plane(samples, dab);
            each(&|s| {
                let offset = normal * (center - s.position).dot(normal);
                s.position + converge(offset, dab.fraction(FLATTEN_RATE, s.weight), s.weight)
            })
        }
        DeformationType::Crease => {
            let (_, normal) = area_plane(samples, dab);
            let depth = normal * -dab.displacement();
            let along = dab
                .direction
                .map(|d| perpendicular(d, normal))
                .and_then(Vec3::try_normalize);
            each(&|s| {
                // Gather toward the stroke line so the groove stays sharp. The
                // first dab has no line yet and gathers toward its center.
                let mut offset = perpendicular(dab.position - s.position, normal);
                if let Some(along) = along {
                    offset = perpendicular(offset, along);
                }
                s.position + depth * s.weight + offset * dab.fraction(PINCH_RATE, s.weight)
            })
        }
        DeformationType::Smooth | DeformationType::Grab => None,
    }
}

/// Step toward the neighbor mean for each smoothing pass of a Smooth dab.
pub(crate) fn smooth_steps(dab: &DabInfo) -> (usize, f32) {
    let amount = SMOOTH_PASSES * dab.strength() * dab.travel();
    let passes = amount.ceil().clamp(0.0, 2.0 * SMOOTH_PASSES);
    if passes == 0.0 {
        return (0, 0.0);
    }
    (passes as usize, (amount / passes).min(1.0) * SMOOTH_STEP)
}

/// Step toward the neighbor mean for the single pass following another tool. It
/// scales with that tool's strength, so light strokes stay visible.
pub(crate) fn autosmooth_step(dab: &DabInfo, autosmooth: f32) -> f32 {
    dab.fraction(SMOOTH_STEP * autosmooth.clamp(0.0, 1.0), 1.0)
}

/// The part of `v` perpendicular to a unit axis; a zero axis removes nothing.
fn perpendicular(v: Vec3, axis: Vec3) -> Vec3 {
    v - axis * v.dot(axis)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A flat grid in the XY plane with a slight bump, facing +Z.
    fn samples(radius: f32) -> Vec<Sample> {
        let mut samples = Vec::new();
        for x in -10..=10 {
            for y in -10..=10 {
                let p = Vec3::new(x as f32, y as f32, 0.0) * 0.1;
                if p.length() <= 1.0 {
                    let height = 0.05 * (x as f32 * 0.7).sin();
                    samples.push(Sample {
                        position: (p + Vec3::Z * height) * radius,
                        normal: Vec3::Z,
                        weight: 1.0 - p.length(),
                        mask: 0.0,
                        layer: 0.0,
                    });
                }
            }
        }
        samples
    }

    fn dab(radius: f32) -> DabInfo {
        DabInfo {
            position: Vec3::ZERO,
            normal: Vec3::Z,
            radius,
            strength: 1.0,
            spacing: 0.25,
            direction: Some(Vec3::X),
            invert: false,
        }
    }

    const TOOLS: [DeformationType; 6] = [
        DeformationType::Push,
        DeformationType::Pull,
        DeformationType::Flatten,
        DeformationType::Inflate,
        DeformationType::Pinch,
        DeformationType::Crease,
    ];

    #[test]
    fn displacement_scales_with_the_brush_and_is_bounded() {
        for tool in TOOLS {
            for invert in [false, true] {
                let unit = samples(1.0);
                let reference = displace(tool, &DabInfo { invert, ..dab(1.0) }, &unit).unwrap();
                for radius in [1e-3, 1e3] {
                    let scaled = samples(radius);
                    let moved = displace(
                        tool,
                        &DabInfo {
                            invert,
                            ..dab(radius)
                        },
                        &scaled,
                    )
                    .unwrap();
                    for (a, b) in reference.iter().zip(&moved) {
                        assert!(
                            a.distance(*b / radius) < 1e-4,
                            "{tool:?} invert={invert} radius={radius}"
                        );
                    }
                }
                for (sample, target) in unit.iter().zip(&reference) {
                    assert!(sample.position.distance(*target) < 0.35, "{tool:?}");
                }
            }
        }
    }

    #[test]
    fn stroke_effect_does_not_depend_on_spacing() {
        for tool in TOOLS {
            let mut results = Vec::new();
            for divisions in [1, 5] {
                let mut samples = samples(1.0);
                let dab = DabInfo {
                    spacing: 0.25 / divisions as f32,
                    ..dab(1.0)
                };
                for _ in 0..4 * divisions {
                    let targets = displace(tool, &dab, &samples).unwrap();
                    for (sample, target) in samples.iter_mut().zip(targets) {
                        sample.position = target;
                    }
                }
                results.push(samples);
            }
            for (a, b) in results[0].iter().zip(&results[1]) {
                assert!(
                    a.position.distance(b.position) < 0.02,
                    "{tool:?}: {} vs {}",
                    a.position,
                    b.position
                );
            }
        }
    }

    #[test]
    fn tools_do_what_their_descriptions_say() {
        let samples = samples(1.0);
        let run = |tool, invert| displace(tool, &DabInfo { invert, ..dab(1.0) }, &samples).unwrap();
        let height_spread = |points: &[Vec3]| {
            points
                .iter()
                .zip(&samples)
                .filter(|(_, s)| s.weight > 0.5)
                .map(|(p, _)| p.z.abs())
                .fold(0.0, f32::max)
        };
        let before: Vec<_> = samples.iter().map(|s| s.position).collect();
        let radial =
            |points: &[Vec3]| -> f32 { points.iter().map(|p| p.truncate().length()).sum::<f32>() };
        for (i, sample) in samples.iter().enumerate().filter(|(_, s)| s.weight > 0.01) {
            let p = sample.position;
            assert!(run(DeformationType::Push, false)[i].z > p.z);
            assert!(run(DeformationType::Push, true)[i].z < p.z);
            assert!(run(DeformationType::Inflate, false)[i].z > p.z);
            assert!(run(DeformationType::Crease, false)[i].z < p.z);
            assert!(run(DeformationType::Crease, true)[i].z > p.z);
            assert!(run(DeformationType::Pull, false)[i].length() <= p.length());
            // Pinch slides along the surface: it neither raises nor lowers it.
            assert!((run(DeformationType::Pinch, false)[i].z - p.z).abs() < 1e-6);
            // A crease gathers across the stroke, never along it.
            assert!((run(DeformationType::Crease, false)[i].x - p.x).abs() < 1e-6);
        }
        assert!(radial(&run(DeformationType::Pinch, false)) < radial(&before));
        assert!(radial(&run(DeformationType::Pinch, true)) > radial(&before));
        assert!(height_spread(&run(DeformationType::Flatten, false)) < height_spread(&before));
        assert!(height_spread(&run(DeformationType::Flatten, true)) > height_spread(&before));
    }

    #[test]
    fn zero_strength_moves_nothing() {
        let samples = samples(1.0);
        let dab = DabInfo {
            strength: 0.0,
            ..dab(1.0)
        };
        for tool in TOOLS {
            for (sample, target) in samples.iter().zip(displace(tool, &dab, &samples).unwrap()) {
                assert_eq!(sample.position, target, "{tool:?}");
            }
        }
        assert_eq!(smooth_steps(&dab).0, 0);
        assert_eq!(autosmooth_step(&dab, 1.0), 0.0);
    }

    #[test]
    fn an_opposing_dab_normal_pushes_inward() {
        let samples = samples(1.0);
        let dab = DabInfo {
            normal: Vec3::NEG_Z,
            ..dab(1.0)
        };
        assert_eq!(area_plane(&samples, &dab).1, Vec3::NEG_Z);
    }
}
