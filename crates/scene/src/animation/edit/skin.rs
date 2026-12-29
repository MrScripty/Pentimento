//! Transfer normalized influence between joints without trimming the other
//! channels. Only grow the glTF groups of four when a row actually needs one.
use super::{Animation, Rig, WeightRegion, falloff};
use pentimento_ipc::{WeightBrush, WeightPreview};

impl Rig {
    fn pair(&self, source: usize, destination: usize, amount: f32) -> Result<(u32, u32), String> {
        if source == destination || source >= self.bones.len() || destination >= self.bones.len() {
            return Err("Choose two different existing joints".into());
        }
        if !(amount > 0. && amount <= 1.) {
            return Err("Use a weight fraction greater than zero and at most one".into());
        }
        let joint = |i| u32::try_from(i).map_err(|_| "Joint index is not representable");
        Ok((joint(source)?, joint(destination)?))
    }

    pub(super) fn transfer_weights(
        &mut self,
        bind: &[[f32; 3]],
        source: usize,
        destination: usize,
        amount: f32,
        region: WeightRegion,
    ) -> Result<(), String> {
        let (source, destination) = self.pair(source, destination, amount)?;
        match region {
            WeightRegion::Sphere {
                center,
                radius,
                hardness,
            } => {
                let influence = falloff(center, radius, hardness)?;
                self.redistribute(
                    bind.len(),
                    source,
                    destination,
                    bind.iter()
                        .enumerate()
                        .map(|(i, point)| (i, amount * influence(point))),
                )
            }
            WeightRegion::Vertices { mut indices } => {
                indices.sort_unstable();
                if indices.last().is_none_or(|&i| i as usize >= bind.len())
                    || indices.windows(2).any(|pair| pair[0] == pair[1])
                {
                    return Err("Select at least one bind vertex and list each index once".into());
                }
                self.redistribute(
                    bind.len(),
                    source,
                    destination,
                    indices.iter().map(|&i| (i as usize, amount)),
                )
            }
        }
    }

    pub(super) fn redistribute(
        &mut self,
        count: usize,
        source: u32,
        destination: u32,
        samples: impl Iterator<Item = (usize, f32)> + Clone,
    ) -> Result<(), String> {
        let mut sets = self.joints.len() / count;
        // A rigid root uses an implicit unit weight until the first child.
        if sets == 0
            || samples.clone().any(|(i, amount)| {
                if amount == 0. || amount == 1. {
                    return false;
                }
                let row = i * sets..(i + 1) * sets;
                let joints = &self.joints[row.clone()];
                self.weights[row].iter().flatten().all(|w| *w > 0.)
                    && joints.iter().any(|v| v.contains(&source))
                    && !joints.iter().any(|v| v.contains(&destination))
            })
        {
            self.add_group(count, sets)?;
            sets += 1;
        }
        let mut affected = false;
        for (i, amount) in samples {
            if amount == 0. {
                continue;
            }
            let row = i * sets..(i + 1) * sets;
            let joints = self.joints[row.clone()].as_flattened_mut();
            let weights = self.weights[row].as_flattened_mut();
            let mut moved = 0.;
            for (&joint, weight) in joints.iter().zip(&mut *weights) {
                if joint == source {
                    let next = *weight * (1. - amount);
                    moved += *weight - next;
                    *weight = next;
                }
            }
            if moved == 0. {
                continue;
            }
            let slot = joints
                .iter()
                .zip(&*weights)
                .position(|(j, w)| *j == destination && *w > 0.)
                .or_else(|| weights.iter().position(|w| *w == 0.))
                .ok_or("Cannot allocate an influence for the target joint")?;
            joints[slot] = destination;
            weights[slot] = (weights[slot] + moved).min(1.);
            affected = true;
        }
        if !affected {
            return Err(
                "Include vertices weighted to the source joint or increase the amount".into(),
            );
        }
        Ok(())
    }

    fn add_group(&mut self, count: usize, sets: usize) -> Result<(), String> {
        let next = self
            .joints
            .len()
            .checked_add(count)
            .ok_or("Skin data size overflow")?;
        painting::memory::room_for((next as u64).saturating_mul(32)).map_err(|e| e.to_string())?;
        self.joints
            .try_reserve_exact(count)
            .map_err(|_| "Insufficient memory for skin joints")?;
        self.weights
            .try_reserve_exact(count)
            .map_err(|_| "Insufficient memory for skin weights")?;
        self.joints.resize(next, [0; 4]);
        self.weights.resize(next, [0.; 4]);
        // Work backwards so moving an old row never overwrites the next one.
        for i in (0..count).rev() {
            let before = i * sets;
            let after = before + i;
            self.joints.copy_within(before..before + sets, after);
            self.weights.copy_within(before..before + sets, after);
            self.joints[after + sets] = [0; 4];
            self.weights[after + sets] = if sets == 0 { [1., 0., 0., 0.] } else { [0.; 4] };
        }
        Ok(())
    }
}

impl Animation {
    pub(in crate::animation) fn check_brush(&self, brush: WeightBrush) -> Result<(), String> {
        self.rig
            .pair(brush.source, brush.destination, brush.amount)?;
        let _ = falloff(brush.center, brush.radius, brush.hardness)?;
        Ok(())
    }

    pub(crate) fn weight_preview(&self, brush: WeightBrush) -> Result<WeightPreview, String> {
        let (source, _) = self
            .rig
            .pair(brush.source, brush.destination, brush.amount)?;
        let influence = falloff(brush.center, brush.radius, brush.hardness)?;
        let sets = self.rig.joints.len() / self.bind.len();
        let mut affected = 0;
        let mut max_transfer = 0f32;
        let mut total = 0f64;
        for (i, point) in self.bind.iter().enumerate() {
            let amount = brush.amount * influence(point);
            if amount == 0. {
                continue;
            }
            let row = i * sets..(i + 1) * sets;
            let moved = self.rig.joints[row.clone()]
                .iter()
                .flatten()
                .zip(self.rig.weights[row].iter().flatten())
                .filter(|(joint, _)| **joint == source)
                .map(|(_, weight)| weight - weight * (1. - amount))
                .sum::<f32>();
            if moved > 0. {
                affected += 1;
                max_transfer = max_transfer.max(moved);
                total += f64::from(moved);
            }
        }
        Ok(WeightPreview {
            brush,
            vertices: self.bind.len(),
            affected,
            max_transfer,
            mean_transfer: (total / affected.max(1) as f64) as f32,
        })
    }
}
