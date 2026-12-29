//! Non-destructive skeleton, shape and curve edits. Each operation starts from
//! a detached rig, so rejected edits leave the original mesh and curves intact.
use super::*;
use crate::project_assets::MeshDocument;
mod curves;
mod skin;
mod timing;
use timing::Transfer;

fn valid_name(name: &str) -> Result<(), String> {
    if name.trim().is_empty() {
        return Err("Enter a name".into());
    }
    Ok(())
}

fn falloff(
    center: [f32; 3],
    radius: f32,
    hardness: f32,
) -> Result<impl Fn(&[f32; 3]) -> f32 + Clone, String> {
    if !(0.0..=1.).contains(&hardness) {
        return Err("Use hardness between zero and one".into());
    }
    let center = Vec3::from(center);
    if !center.is_finite() || !radius.is_finite() || radius <= 0. {
        return Err("Use a finite center and a positive radius in metres".into());
    }
    Ok(move |p: &[f32; 3]| {
        let distance = Vec3::from(*p).distance(center) / radius;
        if distance >= 1. {
            return 0.;
        }
        if distance <= hardness {
            return 1.;
        }
        let t = (1. - distance) / (1. - hardness);
        t * t * (3. - 2. * t)
    })
}

impl Rig {
    fn joint(
        &mut self,
        bind: &[[f32; 3]],
        name: String,
        parent: Option<usize>,
        position: [f32; 3],
        radius: f32,
    ) -> Result<(), String> {
        valid_name(&name)?;
        let weight = falloff(position, radius, 0.)?;
        let Some(parent) = parent else {
            if !self.bones.is_empty() {
                return Err("Choose the parent joint".into());
            }
            self.bones.push(Bone {
                name,
                parent: None,
                rest: Pose {
                    translation: position,
                    ..Default::default()
                },
                inverse_bind: None,
            });
            return Ok(());
        };
        let inverse = *self.bindings()?.get(parent).ok_or("Missing parent joint")?;
        let pivot = inverse.transform_point3(position.into());
        // The new bone has exactly the parent's deformation until it gets keys.
        let new_joint =
            u32::try_from(self.bones.len()).map_err(|_| "Joint index is not representable")?;
        self.redistribute(
            bind.len(),
            parent as u32,
            new_joint,
            bind.iter()
                .enumerate()
                .map(|(index, point)| (index, weight(point))),
        )?;
        self.bones.push(Bone {
            name,
            parent: Some(parent),
            rest: Pose {
                translation: pivot.to_array(),
                ..Default::default()
            },
            inverse_bind: Some((Mat4::from_translation(-pivot) * inverse).to_cols_array()),
        });
        Ok(())
    }

    fn shape(
        &mut self,
        bind: &[[f32; 3]],
        name: String,
        center: [f32; 3],
        radius: f32,
        offset: [f32; 3],
    ) -> Result<(), String> {
        valid_name(&name)?;
        let weight = falloff(center, radius, 0.)?;
        let offset = Vec3::from(offset);
        let deltas: Vec<_> = bind
            .iter()
            .map(|p| (weight(p) * offset).to_array())
            .collect();
        if !offset.is_finite() || deltas.iter().all(|d| *d == [0.; 3]) {
            return Err(
                "Use a nonzero displacement and include vertices in the shape radius".into(),
            );
        }
        // Insert a zero for the new shape into every existing weight tuple,
        // including the incoming and outgoing derivatives of cubic keys.
        let previous = self.shapes.len();
        if previous != 0 {
            for track in self
                .clips
                .iter_mut()
                .flat_map(|c| &mut c.tracks)
                .filter(|t| t.target == Target::Weights)
            {
                track.values = track
                    .values
                    .chunks_exact(previous)
                    .flat_map(|tuple| tuple.iter().copied().chain([0.]))
                    .collect();
            }
        }
        if !self.default_weights.is_empty() {
            self.default_weights.push(0.);
        }
        self.shapes.push(ShapeKey {
            name,
            deltas,
            normals: Vec::new(),
        });
        Ok(())
    }

    fn key(
        &mut self,
        clip: String,
        seconds: f32,
        target: Target,
        values: Vec<f32>,
        interpolation: Option<Interpolation>,
    ) -> Result<(), String> {
        valid_name(&clip)?;
        if !seconds.is_finite() || seconds < 0. {
            return Err("Use nonnegative seconds".into());
        }
        let index = self
            .clips
            .iter()
            .position(|c| c.name == clip)
            .unwrap_or_else(|| {
                self.clips.push(Clip {
                    name: clip,
                    tracks: Vec::new(),
                });
                self.clips.len() - 1
            });
        let tracks = &mut self.clips[index].tracks;
        let index = tracks
            .iter()
            .position(|t| t.target == target)
            .unwrap_or_else(|| {
                tracks.push(Track {
                    target,
                    times: Vec::new(),
                    values: Vec::new(),
                    interpolation: interpolation.unwrap_or_default(),
                });
                tracks.len() - 1
            });
        let track = &mut tracks[index];
        if interpolation.is_some_and(|mode| mode != track.interpolation) {
            return Err(
                "A track has one interpolation mode. Omit it to preserve the existing curve".into(),
            );
        }
        let width = track.width(self.shapes.len());
        if width == 0 || values.len() != width {
            return Err(format!("Expected {width} values for this channel"));
        }
        let stride = if track.interpolation == Interpolation::CubicSpline {
            width * 3
        } else {
            width
        };
        let index = track.times.partition_point(|t| *t < seconds);
        let at = index * stride;
        if track.times.get(index) != Some(&seconds) {
            track.times.insert(index, seconds);
            track.values.splice(at..at, std::iter::repeat_n(0., stride));
        }
        let start = at + (stride - width) / 2;
        track.values[start..start + width].copy_from_slice(&values);
        Ok(())
    }

    fn delete(&mut self, name: &str, seconds: f32, target: Option<Target>) -> Result<(), String> {
        let mut found = false;
        let clip = self
            .clips
            .iter_mut()
            .find(|c| c.name == name)
            .ok_or("Unknown animation clip")?;
        for track in &mut clip.tracks {
            if target.is_some_and(|t| t != track.target) {
                continue;
            }
            if let Some(i) = track.times.iter().position(|t| *t == seconds) {
                let stride = track.values.len() / track.times.len();
                track.times.remove(i);
                track.values.drain(i * stride..(i + 1) * stride);
                found = true;
            }
        }
        if !found {
            return Err("There is no matching key at that time".into());
        }
        clip.tracks.retain(|track| !track.times.is_empty());
        self.clips.retain(|clip| !clip.tracks.is_empty());
        Ok(())
    }
}

impl Animation {
    pub(crate) fn edited(
        old: Option<&Self>,
        mesh: &mut MeshDocument,
        edit: AnimationEdit,
    ) -> Result<Option<Self>, String> {
        if edit == AnimationEdit::Freeze {
            return old
                .map(|_| None)
                .ok_or_else(|| "There is no rig to freeze".into());
        }
        let mut next = old.cloned().unwrap_or_else(|| Self {
            bind: mesh.positions.clone(),
            normals: mesh.normals.clone(),
            cursor: None,
            rig: Rig::default(),
        });
        if next.bind.is_empty() {
            return Err("Choose a mesh with vertices".into());
        }
        let rig = &mut next.rig;
        match edit {
            AnimationEdit::Joint {
                name,
                parent,
                position,
                radius,
            } => rig.joint(&next.bind, name, parent, position, radius)?,
            AnimationEdit::TransferWeights {
                source,
                destination,
                amount,
                region,
            } => {
                rig.transfer_weights(&next.bind, source, destination, amount, region)?;
            }
            AnimationEdit::Shape {
                name,
                center,
                radius,
                offset,
            } => rig.shape(&next.bind, name, center, radius, offset)?,
            AnimationEdit::Key {
                clip,
                seconds,
                target,
                values,
                interpolation,
            } => {
                rig.key(clip.clone(), seconds, target, values, interpolation)?;
                next.cursor = Some(Cursor { clip, seconds });
            }
            AnimationEdit::SetInterpolation {
                clip,
                target,
                interpolation,
            } => {
                rig.curve(&clip, target)?.interpolate(interpolation)?;
            }
            AnimationEdit::SetTangents {
                clip,
                seconds,
                target,
                incoming,
                outgoing,
            } => {
                rig.curve(&clip, target)?
                    .set_tangents(seconds, &incoming, &outgoing)?;
            }
            AnimationEdit::SmoothCurve { clip, target } => {
                rig.curve(&clip, target)?.smooth()?;
            }
            AnimationEdit::DeleteKey {
                clip,
                seconds,
                target,
            } => {
                rig.delete(&clip, seconds, target)?;
                if rig.clips.iter().all(|c| c.name != clip)
                    && next.cursor.as_ref().is_some_and(|c| c.clip == clip)
                {
                    next.cursor = None;
                }
            }
            AnimationEdit::MoveKey {
                clip,
                seconds,
                to_seconds,
                target,
            } => {
                rig.transfer(&clip, seconds, to_seconds, target, Transfer::Move)?;
                next.cursor = Some(Cursor {
                    clip,
                    seconds: to_seconds,
                });
            }
            AnimationEdit::CopyKey {
                clip,
                seconds,
                to_seconds,
                target,
            } => {
                rig.transfer(&clip, seconds, to_seconds, target, Transfer::Copy)?;
                next.cursor = Some(Cursor {
                    clip,
                    seconds: to_seconds,
                });
            }
            AnimationEdit::RetimeClip { clip, duration } => {
                rig.retime(&clip, duration, &mut next.cursor)?;
            }
            AnimationEdit::CopyClip { clip, name } => {
                rig.copy_clip(&clip, &name)?;
                let seconds = next
                    .cursor
                    .as_ref()
                    .filter(|c| c.clip == clip)
                    .map_or(0., |c| c.seconds);
                next.cursor = Some(Cursor {
                    clip: name,
                    seconds,
                });
            }
            AnimationEdit::RenameClip { clip, name } => {
                valid_name(&name)?;
                let chosen = rig
                    .clips
                    .iter_mut()
                    .find(|c| c.name == clip)
                    .ok_or("Unknown animation clip")?;
                chosen.name = name.clone();
                if let Some(cursor) = next.cursor.as_mut().filter(|c| c.clip == clip) {
                    cursor.clip = name;
                }
            }
            AnimationEdit::RemoveClip { clip } => {
                let i = rig
                    .clips
                    .iter()
                    .position(|c| c.name == clip)
                    .ok_or("Unknown animation clip")?;
                rig.clips.remove(i);
                if next.cursor.as_ref().is_some_and(|c| c.clip == clip) {
                    next.cursor = None;
                }
            }
            AnimationEdit::Freeze => unreachable!(),
        }
        mesh.pose(&next)?;
        Ok(Some(next))
    }
}
