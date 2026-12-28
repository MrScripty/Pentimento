//! Object-local deformation in metres. Apply shape keys before linear blend
//! skinning. Joint transforms are relative to their parents, rotations XYZW.
//! Evaluation always starts from the bind mesh, including after a project reload.
use bevy::prelude::{Component, Mat4, Quat, Vec3};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

#[cfg(feature = "atmosphere")]
mod edit;
#[cfg(feature = "atmosphere")]
pub(crate) mod timeline;
pub use pentimento_ipc::{AnimationEdit, WeightRegion};
mod track;
pub use track::{Interpolation, Target, Track};

#[cfg_attr(feature = "agent", derive(schemars::JsonSchema))]
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields, default)]
pub struct Pose {
    pub translation: [f32; 3],
    pub rotation: [f32; 4],
    pub scale: [f32; 3],
}

impl Default for Pose {
    fn default() -> Self {
        Self {
            translation: [0.; 3],
            rotation: [0., 0., 0., 1.],
            scale: [1.; 3],
        }
    }
}

impl Pose {
    pub(crate) fn matrix(&self) -> Result<Mat4, String> {
        let rotation = Quat::from_array(self.rotation);
        if !rotation.is_finite()
            || (rotation.length_squared() - 1.).abs() > 1e-4
            || self.scale.contains(&0.)
        {
            return Err("A joint requires a unit quaternion and nonzero scale".into());
        }
        let matrix = Mat4::from_scale_rotation_translation(
            self.scale.into(),
            rotation.normalize(),
            self.translation.into(),
        );
        if !matrix.is_finite() || !matrix.inverse().is_finite() {
            return Err(
                "A joint requires finite translation, unit rotation and nonzero scale".into(),
            );
        }
        Ok(matrix)
    }
}

#[cfg_attr(feature = "agent", derive(schemars::JsonSchema))]
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Bone {
    pub name: String,
    /// Index of a preceding bone. Omit for a root.
    pub parent: Option<usize>,
    #[serde(default)]
    pub rest: Pose,
    /// Column-major glTF inverse bind matrix. Defaults to inverse world rest pose.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inverse_bind: Option<[f32; 16]>,
}

#[cfg_attr(feature = "agent", derive(schemars::JsonSchema))]
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct ShapeKey {
    pub name: String,
    #[serde(with = "painting::pixel_codec::array")]
    #[cfg_attr(feature = "agent", schemars(with = "Vec<[f32; 3]>"))]
    pub deltas: Vec<[f32; 3]>,
    /// Optional linear normal offsets, in bind vertex order.
    #[serde(
        default,
        with = "painting::pixel_codec::array",
        skip_serializing_if = "Vec::is_empty"
    )]
    #[cfg_attr(feature = "agent", schemars(with = "Vec<[f32; 3]>"))]
    pub normals: Vec<[f32; 3]>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Frame {
    pub seconds: f32,
    #[serde(default)]
    pub bones: Vec<Pose>,
    #[serde(default)]
    pub shapes: Vec<f32>,
}

#[cfg_attr(feature = "agent", derive(schemars::JsonSchema))]
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Clip {
    pub name: String,
    pub tracks: Vec<Track>,
}

impl Clip {
    pub fn duration(&self) -> f32 {
        self.tracks
            .iter()
            .filter_map(|track| track.times.last())
            .copied()
            .fold(0., f32::max)
    }
}

/// Each vertex has consecutive groups of four joint indices and weights.
/// All its weights together must sum to one.
/// A single rigid bone can omit both arrays. Shape keys need no skeleton.
#[cfg_attr(feature = "agent", derive(schemars::JsonSchema))]
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields, default)]
pub struct Rig {
    pub bones: Vec<Bone>,
    #[serde(with = "painting::pixel_codec::array")]
    #[cfg_attr(feature = "agent", schemars(with = "Vec<[u32; 4]>"))]
    pub joints: Vec<[u32; 4]>,
    #[serde(with = "painting::pixel_codec::array")]
    #[cfg_attr(feature = "agent", schemars(with = "Vec<[f32; 4]>"))]
    pub weights: Vec<[f32; 4]>,
    pub shapes: Vec<ShapeKey>,
    /// Empty means all shape keys start at zero.
    pub default_weights: Vec<f32>,
    pub clips: Vec<Clip>,
}

#[cfg_attr(feature = "agent", derive(schemars::JsonSchema))]
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Cursor {
    pub clip: String,
    pub seconds: f32,
}

impl Rig {
    fn matrices(&self, poses: &[Pose]) -> Result<Vec<Mat4>, String> {
        let mut out: Vec<Mat4> = Vec::with_capacity(self.bones.len());
        for (i, bone) in self.bones.iter().enumerate() {
            let local = poses.get(i).unwrap_or(&bone.rest).matrix()?;
            let parent = match bone.parent {
                None => Mat4::IDENTITY,
                Some(p) => *out
                    .get(p)
                    .ok_or("Joint parents must precede their children")?,
            };
            let global = parent * local;
            if !global.is_finite() || !global.inverse().is_finite() {
                return Err("Invalid joint hierarchy transform".into());
            }
            out.push(global);
        }
        Ok(out)
    }

    pub(crate) fn bindings(&self) -> Result<Vec<Mat4>, String> {
        self.matrices(&[])?
            .into_iter()
            .zip(&self.bones)
            .map(|(rest, bone)| {
                let bind = bone
                    .inverse_bind
                    .as_ref()
                    .map(Mat4::from_cols_array)
                    .unwrap_or_else(|| rest.inverse());
                if !bind.is_finite()
                    || !bind.inverse().is_finite()
                    || !bind.row(3).abs_diff_eq(bevy::prelude::Vec4::W, 1e-5)
                {
                    return Err("Invalid inverse bind matrix".into());
                }
                Ok(bind)
            })
            .collect()
    }

    pub fn validate(&self, count: usize) -> Result<(), String> {
        if count == 0 || (self.bones.is_empty() && self.shapes.is_empty()) {
            return Err("Choose a mesh and at least one bone or shape key".into());
        }
        self.bindings()?;
        if self.bones.len() > 1 || !self.joints.is_empty() || !self.weights.is_empty() {
            if self.joints.is_empty()
                || !self.joints.len().is_multiple_of(count)
                || self.joints.len() != self.weights.len()
                || self
                    .joints
                    .iter()
                    .flatten()
                    .any(|j| *j as usize >= self.bones.len())
                || self
                    .weights
                    .chunks_exact(self.joints.len() / count)
                    .any(|w| {
                        w.iter().flatten().any(|x| !(0.0..=1.0).contains(x))
                            || (w.iter().flatten().sum::<f32>() - 1.).abs() > 1e-4
                    })
            {
                return Err(
                    "Joint indices and normalized skin weights must fit the mesh and skeleton"
                        .into(),
                );
            }
        }
        for shape in &self.shapes {
            if !shape.normals.is_empty()
                && (shape.normals.len() != count
                    || !shape.normals.iter().flatten().all(|x| x.is_finite()))
                || shape.deltas.len() != count
                || !shape.deltas.iter().flatten().all(|v| v.is_finite())
            {
                return Err(format!("Shape {} does not fit the bind mesh", shape.name));
            }
        }
        if !self.default_weights.is_empty()
            && (self.default_weights.len() != self.shapes.len()
                || !self.default_weights.iter().all(|v| v.is_finite()))
        {
            return Err("The initial shape weights must match the shape keys".into());
        }
        let mut names = HashSet::new();
        for clip in &self.clips {
            if clip.name.trim().is_empty() || !names.insert(&clip.name) || clip.tracks.is_empty() {
                return Err("Use distinct clip names and at least one track per clip".into());
            }
            let mut targets = HashSet::new();
            for track in &clip.tracks {
                if !targets.insert(track.target) {
                    return Err("Two tracks target the same channel".into());
                }
                track.validate(self)?;
            }
        }
        Ok(())
    }

    fn sample_checked(&self, cursor: Option<&Cursor>) -> Result<Frame, String> {
        let mut frame = Frame {
            seconds: cursor.map_or(0., |c| c.seconds),
            bones: self.bones.iter().map(|b| b.rest.clone()).collect(),
            shapes: if self.default_weights.is_empty() {
                vec![0.; self.shapes.len()]
            } else {
                self.default_weights.clone()
            },
        };
        if let Some(cursor) = cursor {
            if !cursor.seconds.is_finite() {
                return Err("Invalid timeline position".into());
            }
            let clip = self
                .clips
                .iter()
                .find(|c| c.name == cursor.clip)
                .ok_or("Unknown animation clip")?;
            for track in &clip.tracks {
                track.apply(&mut frame)?;
            }
        }
        Ok(frame)
    }

    /// Evaluate each track at the same time. Outside the clip the nearest endpoint holds.
    pub fn sample(&self, vertices: usize, cursor: Option<&Cursor>) -> Result<Frame, String> {
        self.validate(vertices)?;
        self.sample_checked(cursor)
    }

    /// Produce a detached pose. The caller can discard it without undoing edits.
    pub fn deform(
        &self,
        bind: &[[f32; 3]],
        cursor: Option<&Cursor>,
    ) -> Result<Vec<[f32; 3]>, String> {
        self.validate(bind.len())?;
        let frame = self.sample_checked(cursor)?;
        let groups = self.joints.len() / bind.len();
        let skin: Vec<_> = self
            .matrices(&frame.bones)?
            .into_iter()
            .zip(self.bindings()?)
            .map(|(global, inverse)| global * inverse)
            .collect();
        bind.iter()
            .enumerate()
            .map(|(i, base)| {
                let mut p = Vec3::from(*base);
                for (shape, weight) in self.shapes.iter().zip(&frame.shapes) {
                    p += Vec3::from(shape.deltas[i]) * *weight;
                }
                if !self.joints.is_empty() {
                    let range = i * groups..(i + 1) * groups;
                    p = self.joints[range.clone()]
                        .iter()
                        .flatten()
                        .zip(self.weights[range].iter().flatten())
                        .map(|(j, w)| skin[*j as usize].transform_point3(p) * *w)
                        .sum();
                } else if let Some(matrix) = skin.first() {
                    p = matrix.transform_point3(p);
                }
                if !p.is_finite() {
                    return Err("The pose produced a non-finite vertex".into());
                }
                Ok(p.to_array())
            })
            .collect()
    }
}

#[derive(Component, Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Animation {
    pub rig: Rig,
    pub cursor: Option<Cursor>,
    #[serde(with = "painting::pixel_codec::array")]
    pub bind: Vec<[f32; 3]>,
    #[serde(default, with = "painting::pixel_codec::optional")]
    pub normals: Option<Vec<[f32; 3]>>,
}

pub(crate) const DETACH: &str = "Detach the rig to freeze this pose before changing its mesh.";

/// Reindex one optional vertex channel using the new-to-old correspondence.
pub(crate) fn take_vertices<T: Copy + Send + Sync>(values: &mut Vec<T>, from: &[u32]) {
    use rayon::prelude::*;
    if !values.is_empty() {
        *values = from.par_iter().map(|v| values[*v as usize]).collect();
    }
}

impl Animation {
    /// The document has already validated topology, weights and array widths.
    /// A pose query needs only the curves and joint hierarchy.
    #[cfg(all(feature = "agent", not(target_arch = "wasm32")))]
    pub(crate) fn sample_pose(
        &self,
        cursor: Option<&Cursor>,
    ) -> Result<(Frame, Vec<Mat4>), String> {
        let frame = self.rig.sample_checked(cursor)?;
        if frame.shapes.iter().any(|value| !value.is_finite()) {
            return Err("The requested time produces non-finite shape weights".into());
        }
        let transforms = self.rig.matrices(&frame.bones)?;
        Ok((frame, transforms))
    }

    /// Array payload copied when a host keeps an earlier revision alive.
    pub(crate) fn byte_count(&self) -> u64 {
        fn bytes<T>(items: &[T]) -> u64 {
            std::mem::size_of_val(items) as u64
        }
        let rig = &self.rig;
        let mut total = bytes(&self.bind)
            + bytes(self.normals.as_deref().unwrap_or_default())
            + bytes(&rig.bones)
            + bytes(&rig.joints)
            + bytes(&rig.weights)
            + bytes(&rig.shapes)
            + bytes(&rig.default_weights)
            + bytes(&rig.clips);
        for key in &rig.shapes {
            total += bytes(&key.deltas) + bytes(&key.normals);
        }
        for clip in &rig.clips {
            total += bytes(&clip.tracks);
            for track in &clip.tracks {
                total += bytes(&track.times) + bytes(&track.values);
            }
        }
        total
    }

    /// UV charts and hard edges can make several copies of one vertex.
    /// Keep every joint weight, bind value and shape delta aligned with it.
    pub(crate) fn remap_vertices(&mut self, from: &[u32]) {
        let groups = self
            .rig
            .joints
            .len()
            .checked_div(self.bind.len())
            .unwrap_or_default();
        if groups != 0 {
            let expand = |&vertex: &u32| {
                let start = vertex as usize * groups;
                start..start + groups
            };
            self.rig.joints = from
                .iter()
                .flat_map(expand)
                .map(|i| self.rig.joints[i])
                .collect();
            self.rig.weights = from
                .iter()
                .flat_map(expand)
                .map(|i| self.rig.weights[i])
                .collect();
        }
        take_vertices(&mut self.bind, from);
        if let Some(normals) = &mut self.normals {
            take_vertices(normals, from);
        }
        for shape in &mut self.rig.shapes {
            take_vertices(&mut shape.deltas, from);
            take_vertices(&mut shape.normals, from);
        }
    }

    /// Morph normals before transforming them with the inverse transpose of
    /// the blended skin matrix. Reconstruct normals from faces if absent.
    pub(crate) fn posed_normals(&self) -> Result<Option<Vec<[f32; 3]>>, String> {
        self.normals_at(self.cursor.as_ref())
    }

    pub(crate) fn normals_at(&self, at: Option<&Cursor>) -> Result<Option<Vec<[f32; 3]>>, String> {
        let Some(normals) = &self.normals else {
            return Ok(None);
        };
        if normals.len() != self.bind.len() {
            return Err("Bind normals do not fit the mesh".into());
        }
        let rig = &self.rig;
        let frame = rig.sample(self.bind.len(), at)?;
        if rig
            .shapes
            .iter()
            .zip(&frame.shapes)
            .any(|(shape, w)| *w != 0. && shape.normals.is_empty())
        {
            return Ok(None);
        }
        let skin: Vec<_> = rig
            .matrices(&frame.bones)?
            .into_iter()
            .zip(rig.bindings()?)
            .map(|(global, inverse)| global * inverse)
            .collect();
        let groups = rig.joints.len() / self.bind.len();
        let mut posed = Vec::with_capacity(normals.len());
        for (i, normal) in normals.iter().enumerate() {
            let mut normal = Vec3::from(*normal);
            for (shape, weight) in rig.shapes.iter().zip(&frame.shapes) {
                if *weight != 0. {
                    normal += Vec3::from(shape.normals[i]) * *weight;
                }
            }
            let matrix = if groups == 0 {
                skin.first().copied().unwrap_or(Mat4::IDENTITY)
            } else {
                let range = i * groups..(i + 1) * groups;
                rig.joints[range.clone()]
                    .iter()
                    .flatten()
                    .zip(rig.weights[range].iter().flatten())
                    .fold(Mat4::ZERO, |m, (j, w)| m + skin[*j as usize] * *w)
            };
            if matrix.determinant() == 0. {
                return Ok(None);
            }
            let normal = matrix.inverse().transpose().transform_vector3(normal);
            let Some(normal) = normal.try_normalize() else {
                return Ok(None);
            };
            posed.push(normal.to_array());
        }
        Ok(Some(posed))
    }

    pub(crate) fn check_mesh(&self, positions: &[[f32; 3]]) -> Result<(), String> {
        if self.bind.len() != positions.len()
            || self.normals.as_ref().is_some_and(|n| {
                n.len() != positions.len() || !n.iter().flatten().all(|v| v.is_finite())
            })
        {
            return Err("The bind geometry does not match the animated mesh".into());
        }
        let posed = self.rig.deform(&self.bind, self.cursor.as_ref())?;
        if posed.iter().zip(positions).any(|(a, b)| {
            let (a, b) = (Vec3::from(*a), Vec3::from(*b));
            (a - b).abs().max_element() > 1.0e-5_f32 * a.abs().max_element().max(1.)
        }) {
            return Err("Animated vertex positions changed outside the rig".into());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_morph_precedes_skinning_and_repeated_sampling_does_not_accumulate() {
        let bone = |parent| Bone {
            name: "joint".into(),
            parent,
            rest: Pose::default(),
            inverse_bind: None,
        };
        let track = |target, values| Track {
            target,
            interpolation: Interpolation::Linear,
            times: vec![0., 1.],
            values,
        };
        let mut rig = Rig {
            bones: vec![bone(None), bone(Some(0))],
            joints: vec![[0, 1, 0, 0]],
            weights: vec![[0.5, 0.5, 0., 0.]],
            shapes: vec![ShapeKey {
                name: "stretch".into(),
                normals: Vec::new(),
                deltas: vec![[2., 0., 0.]],
            }],
            clips: vec![Clip {
                name: "turn".into(),
                tracks: vec![
                    track(Target::Rotation(1), vec![0., 0., 0., 1., 0., 0., 1., 0.]),
                    track(Target::Weights, vec![0., 1.]),
                ],
            }],
            ..Default::default()
        };
        let at = Cursor {
            clip: "turn".into(),
            seconds: 0.5,
        };
        for _ in 0..2 {
            let p = rig.deform(&[[1., 0., 0.]], Some(&at)).unwrap()[0];
            assert!(Vec3::from(p).distance(Vec3::new(1., 1., 0.)) < 1e-5);
        }
        rig.bones[0].parent = Some(1);
        assert!(rig.validate(1).is_err());
        rig.bones[0].parent = None;
        rig.clips[0].tracks[1].times[1] = 0.;
        assert!(rig.validate(1).is_err());
    }
}
