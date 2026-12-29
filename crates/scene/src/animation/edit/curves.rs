//! Editing interpolation and derivatives of a single channel on a detached rig.
//! Cubic keys store input slope, value and output slope in that order.
use super::{Interpolation, Rig, Target, Track};
use bevy::prelude::Quat;
use pentimento_ipc::KeyTangents;

impl Rig {
    pub(super) fn curve(&mut self, clip: &str, target: Target) -> Result<&mut Track, String> {
        self.clip_mut(clip)?
            .tracks
            .iter_mut()
            .find(|t| t.target == target)
            .ok_or_else(|| "Set a key on this channel first".into())
    }
}

impl Track {
    pub(super) fn interpolate(&mut self, interpolation: Interpolation) -> Result<(), String> {
        if self.interpolation == interpolation {
            return Ok(());
        }
        let stride = self.values.len() / self.times.len();
        if interpolation == Interpolation::CubicSpline {
            let count = self
                .values
                .len()
                .checked_mul(3)
                .ok_or("Too many cubic key values")?;
            painting::memory::room_for((count as u64).saturating_mul(4))
                .map_err(|e| e.to_string())?;
            let mut next = Vec::new();
            next.try_reserve_exact(count)
                .map_err(|_| "Insufficient memory for cubic keys")?;
            next.resize(count, 0.);
            let mut previous = Quat::IDENTITY;
            for (i, value) in self.values.chunks_exact(stride).enumerate() {
                let first = (3 * i + 1) * stride;
                let out = &mut next[first..first + stride];
                if matches!(self.target, Target::Rotation(_)) {
                    // Linear playback follows the short arc. Choose equivalent
                    // quaternion signs before cubic component interpolation so
                    // a pair q and -q cannot collapse to zero at the midpoint.
                    let rotation = Quat::from_slice(value);
                    previous = if i > 0 && previous.dot(rotation) < 0. {
                        -rotation
                    } else {
                        rotation
                    };
                    out.copy_from_slice(&previous.to_array());
                } else {
                    out.copy_from_slice(value);
                }
            }
            self.values = next;
        } else if self.interpolation == Interpolation::CubicSpline {
            let width = stride / 3;
            for i in 0..self.times.len() {
                let start = i * stride + width;
                self.values.copy_within(start..start + width, i * width);
            }
            self.values.truncate(width * self.times.len());
        }
        self.interpolation = interpolation;
        Ok(())
    }

    fn cubic_key(&self, seconds: f32) -> Option<(usize, usize)> {
        if self.interpolation != Interpolation::CubicSpline {
            return None;
        }
        let i = self.times.partition_point(|t| *t < seconds);
        if self.times.get(i) != Some(&seconds) {
            return None;
        }
        let stride = self.values.len() / self.times.len();
        Some((i * stride, stride / 3))
    }

    pub(in crate::animation) fn tangents(&self, seconds: f32) -> Option<KeyTangents> {
        let (at, width) = self.cubic_key(seconds)?;
        Some(KeyTangents {
            incoming: self.values[at..at + width].to_vec(),
            outgoing: self.values[at + 2 * width..at + 3 * width].to_vec(),
        })
    }

    pub(super) fn set_tangents(
        &mut self,
        seconds: f32,
        incoming: &[f32],
        outgoing: &[f32],
    ) -> Result<(), String> {
        let (at, width) = self
            .cubic_key(seconds)
            .ok_or("Choose an existing cubic key")?;
        if incoming.len() != width
            || outgoing.len() != width
            || !incoming.iter().chain(outgoing).all(|v| v.is_finite())
        {
            return Err(format!(
                "Use {width} finite values for each tangent, in units per second"
            ));
        }
        self.values[at..at + width].copy_from_slice(incoming);
        self.values[at + 2 * width..at + 3 * width].copy_from_slice(outgoing);
        Ok(())
    }

    /// A shared slope for both sides keeps the first derivative continuous.
    /// Zero at extrema and a harmonic mean elsewhere keep each component
    /// monotone between its keys, even with uneven intervals.
    pub(super) fn smooth(&mut self) -> Result<(), String> {
        if matches!(self.target, Target::Rotation(_)) {
            return Err("For rotations, choose cubic and edit the XYZW tangents directly".into());
        }
        self.interpolate(Interpolation::CubicSpline)?;
        let stride = self.values.len() / self.times.len();
        let width = stride / 3;
        for i in 0..self.times.len() {
            for channel in 0..width {
                let offset = i * stride + channel;
                let derivative = if i == 0 || i + 1 == self.times.len() {
                    0.
                } else {
                    let speed = |n: usize| {
                        let start = n * stride + channel + width;
                        let delta =
                            f64::from(self.values[start + stride]) - f64::from(self.values[start]);
                        delta / (f64::from(self.times[n + 1]) - f64::from(self.times[n]))
                    };
                    let a = speed(i - 1);
                    let b = speed(i);
                    if a * b > 0. {
                        (2. * a * b / (a + b)) as f32
                    } else {
                        0.
                    }
                };
                if !derivative.is_finite() {
                    return Err("The curve is too steep. Move adjacent keys farther apart.".into());
                }
                self.values[offset] = derivative;
                self.values[offset + 2 * width] = derivative;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::animation::{Frame, Pose};

    #[test]
    fn cubic_conversion_cannot_collapse_opposite_quaternion_signs() {
        let mut t = Track {
            target: Target::Rotation(0),
            interpolation: Interpolation::Linear,
            times: vec![0., 1.],
            values: vec![0., 1., 0., 0., 0., -1., 0., 0.],
        };
        t.interpolate(Interpolation::CubicSpline).unwrap();
        let mut frame = Frame {
            seconds: 0.5,
            bones: vec![Pose::default()],
            shapes: vec![],
        };
        t.apply(&mut frame).unwrap();
        assert_eq!(frame.bones[0].rotation, [0., 1., 0., 0.]);
        assert!(t.smooth().is_err());
    }

    #[test]
    fn uneven_keys_keep_local_extrema_and_each_shape_stays_in_bounds() {
        let mut t = Track {
            target: Target::Weights,
            interpolation: Interpolation::Step,
            times: vec![0., 0.01, 0.6, 2.],
            values: vec![0., 0.25, 0.2, 0.1, 0.21, 0.4, 1., 0.5],
        };
        let original = t.clone();
        t.smooth().unwrap();
        let tangent = t.tangents(0.01).unwrap();
        assert!(tangent.incoming[0] > 0.);
        assert_eq!(tangent.incoming[1], 0.);
        assert_eq!(tangent.incoming, tangent.outgoing);
        for i in 0..2001 {
            let mut frame = Frame {
                seconds: i as f32 / 1000.,
                bones: vec![],
                shapes: vec![0.; 2],
            };
            t.apply(&mut frame).unwrap();
            let next = t.times.partition_point(|s| *s < frame.seconds).max(1);
            for c in 0..2 {
                let a = original.values[2 * (next - 1) + c];
                let b = original.values[2 * next + c];
                assert!(
                    (a.min(b)..=a.max(b)).contains(&frame.shapes[c]),
                    "{frame:?}"
                );
            }
        }
        t.interpolate(Interpolation::Step).unwrap();
        assert_eq!(t, original);
    }
}
