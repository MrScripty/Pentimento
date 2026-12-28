//! Independent curves keep the timing and interpolation of imported channels.
use super::{Frame, Rig};
use bevy::prelude::Quat;
use serde::{Deserialize, Serialize};

pub use pentimento_ipc::{AnimationTarget as Target, Interpolation};

#[cfg_attr(feature = "agent", derive(schemars::JsonSchema))]
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Track {
    pub target: Target,
    #[serde(default)]
    pub interpolation: Interpolation,
    /// Nonnegative seconds, one per key, strictly increasing.
    #[serde(with = "painting::pixel_codec::array")]
    #[cfg_attr(feature = "agent", schemars(with = "Vec<f32>"))]
    pub times: Vec<f32>,
    /// Packed tuples. Cubic keys hold incoming tangent, value and outgoing
    /// tangent, in that order. Tangents are derivatives per second.
    #[serde(with = "painting::pixel_codec::array")]
    #[cfg_attr(feature = "agent", schemars(with = "Vec<f32>"))]
    pub values: Vec<f32>,
}

impl Track {
    pub(super) fn width(&self, shapes: usize) -> usize {
        match self.target {
            Target::Rotation(_) => 4,
            Target::Weights => shapes,
            _ => 3,
        }
    }

    pub(super) fn validate(&self, rig: &Rig) -> Result<(), String> {
        if let Target::Translation(i) | Target::Rotation(i) | Target::Scale(i) = self.target
            && i >= rig.bones.len()
        {
            return Err("The track refers to a missing bone".into());
        }
        if self.times.is_empty()
            || self.times[0] < 0.
            || !self.times.iter().all(|v| v.is_finite())
            || self.times.windows(2).any(|w| w[0] >= w[1])
        {
            return Err("Use increasing nonnegative keyframe times in seconds".into());
        }
        let width = self.width(rig.shapes.len());
        let per_key = if self.interpolation == Interpolation::CubicSpline {
            3
        } else {
            1
        };
        if width == 0
            || width
                .checked_mul(per_key)
                .and_then(|n| n.checked_mul(self.times.len()))
                != Some(self.values.len())
            || !self.values.iter().all(|v| v.is_finite())
        {
            return Err("The number or type of values does not match the animation keys".into());
        }
        if let Target::Rotation(_) = self.target {
            for value in self
                .values
                .chunks_exact(4)
                .skip(per_key / 2)
                .step_by(per_key)
            {
                if (Quat::from_slice(value).length_squared() - 1.).abs() > 1e-4 {
                    return Err("Animation rotations must be unit XYZW quaternions".into());
                }
            }
        }
        Ok(())
    }

    /// Called after the owning rig has checked all indices and tuple widths.
    pub(super) fn apply(&self, frame: &mut Frame) -> Result<(), String> {
        let seconds = frame.seconds;
        let width = self.width(frame.shapes.len());
        let destination: &mut [f32] = match self.target {
            Target::Translation(i) => &mut frame.bones[i].translation,
            Target::Rotation(i) => &mut frame.bones[i].rotation,
            Target::Scale(i) => &mut frame.bones[i].scale,
            Target::Weights => &mut frame.shapes,
        };
        let next = self.times.partition_point(|time| *time <= seconds);
        let previous = next.saturating_sub(1);
        let cubic = self.interpolation == Interpolation::CubicSpline;
        let at = |index: usize| {
            if cubic {
                (3 * index + 1) * width
            } else {
                index * width
            }
        };
        let a = at(previous);
        if next == 0
            || next == self.times.len()
            || self.interpolation == Interpolation::Step
            || self.times[previous] == seconds
        {
            destination.copy_from_slice(&self.values[a..a + width]);
            return Ok(());
        }
        let b = at(next);
        let duration = self.times[next] - self.times[previous];
        let t = (seconds - self.times[previous]) / duration;
        let rotation = matches!(self.target, Target::Rotation(_));
        if cubic {
            let u = 1. - t;
            let blend = t * t * (3. - 2. * t);
            for (i, out) in destination.iter_mut().enumerate() {
                let old = self.values[a + i] * (1. - blend)
                    + self.values[a + width + i] * (duration * t * u * u);
                let new = self.values[b + i] * blend
                    - self.values[b - width + i] * (duration * u * t * t);
                *out = old + new;
            }
            if rotation {
                let q = Quat::from_slice(destination);
                if !q.is_finite() || q.length_squared() <= f32::MIN_POSITIVE {
                    return Err("The cubic rotation is undefined at this time".into());
                }
                destination.copy_from_slice(&q.normalize().to_array());
            }
        } else if rotation {
            let from = Quat::from_slice(&self.values[a..a + 4]).normalize();
            let to = Quat::from_slice(&self.values[b..b + 4]).normalize();
            destination.copy_from_slice(&from.slerp(to, t).normalize().to_array());
        } else {
            for (i, out) in destination.iter_mut().enumerate() {
                *out = self.values[a + i] * (1. - t) + self.values[b + i] * t;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn step_clamps_both_ends_and_takes_the_new_value_on_the_key() {
        let track = Track {
            target: Target::Weights,
            interpolation: Interpolation::Step,
            times: vec![1., 3.],
            values: vec![0.25, 0.5, 1., 0.],
        };
        for (time, expected) in [
            (0., [0.25, 0.5]),
            (2.99, [0.25, 0.5]),
            (3., [1., 0.]),
            (99., [1., 0.]),
        ] {
            let mut frame = Frame {
                seconds: time,
                bones: vec![],
                shapes: vec![0.; 2],
            };
            track.apply(&mut frame).unwrap();
            assert_eq!(frame.shapes, expected);
        }
    }
    #[test]
    fn cubic_tangents_are_in_units_per_second() {
        let track = Track {
            target: Target::Weights,
            interpolation: Interpolation::CubicSpline,
            times: vec![0., 2.],
            values: vec![0., 0., 1., 0., 1., 0.],
        };
        let mut frame = Frame {
            seconds: 1.,
            bones: vec![],
            shapes: vec![0.],
        };
        track.apply(&mut frame).unwrap();
        assert_eq!(frame.shapes, [0.75]);
    }
}
