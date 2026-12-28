//! Pose queries scale with the number of joints and channels. They never
//! construct a posed mesh or install a cursor into the caller's document.
use super::*;
use crate::animation::{Cursor, Pose};

#[derive(schemars::JsonSchema, Debug, Serialize)]
pub struct RigInfo {
    pub joints: usize,
    pub shapes: usize,
}

/// Joints are returned in rig order. Both matrices are column-major with
/// translations in metres. Neither includes the inverse bind matrix.
#[derive(schemars::JsonSchema, Debug, Serialize)]
pub struct JointSample {
    pub name: String,
    pub parent: Option<usize>,
    pub local: Pose,
    pub object_from_joint: [f32; 16],
    pub world_from_joint: [f32; 16],
}

#[derive(schemars::JsonSchema, Debug, Serialize)]
pub struct ShapeSample {
    pub name: String,
    pub weight: f32,
}

impl ProjectDocument {
    pub(super) fn sample_animation(
        &self,
        id: String,
        cursor: Option<Cursor>,
        include_tracks: bool,
    ) -> Result<Outcome, String> {
        let object = &self.objects[self.index_of(&id)?];
        let animation = object
            .animation
            .as_ref()
            .ok_or("Choose an object with a rig")?;
        if cursor.as_ref().is_some_and(|c| c.seconds < 0.) {
            return Err("Use a nonnegative time in seconds".into());
        }
        let (frame, matrices) = animation.sample_pose(cursor.as_ref())?;
        let world = Mat4::from_scale_rotation_translation(
            object.scale.into(),
            Quat::from_array(object.rotation),
            object.translation.into(),
        );
        let joints = animation
            .rig
            .bones
            .iter()
            .zip(frame.bones)
            .zip(matrices)
            .map(|((bone, local), object)| {
                let placed = world * object;
                if !placed.is_finite() {
                    return Err("The joint position exceeds world coordinates");
                }
                Ok(JointSample {
                    name: bone.name.clone(),
                    parent: bone.parent,
                    local,
                    object_from_joint: object.to_cols_array(),
                    world_from_joint: placed.to_cols_array(),
                })
            })
            .collect::<Result<_, _>>()?;
        let shapes = animation
            .rig
            .shapes
            .iter()
            .zip(frame.shapes)
            .map(|(shape, weight)| ShapeSample {
                name: shape.name.clone(),
                weight,
            })
            .collect();
        let tracks = cursor
            .as_ref()
            .filter(|_| include_tracks)
            .and_then(|c| animation.rig.clips.iter().find(|clip| clip.name == c.clip))
            .map(|clip| clip.tracks.clone());
        Ok(Outcome::AnimationSample {
            id,
            cursor,
            joints,
            shapes,
            tracks,
        })
    }
}

#[derive(schemars::JsonSchema, Debug, Serialize)]
pub struct JointWeight {
    pub joint: u32,
    pub weight: f32,
}

#[derive(schemars::JsonSchema, Debug, Serialize)]
pub struct SkinVertex {
    pub index: u32,
    /// Both positions are in object-local metres.
    pub bind: [f32; 3],
    pub position: [f32; 3],
    pub weights: Vec<JointWeight>,
}

impl ProjectDocument {
    pub(super) fn sample_skin(&self, id: String, indices: Vec<u32>) -> Result<Outcome, String> {
        let object = &self.objects[self.index_of(&id)?];
        let animation = object.animation.as_ref().ok_or("Choose a rigged mesh")?;
        let rig = &animation.rig;
        if rig.bones.is_empty() || indices.is_empty() {
            return Err("Choose a mesh with joints and at least one vertex".into());
        }
        let mesh = object.mesh.as_ref().ok_or("Missing rigged mesh")?;
        let groups = rig.joints.len() / animation.bind.len();
        let bytes = size_of::<SkinVertex>()
            .saturating_add(groups.max(1).saturating_mul(4 * size_of::<JointWeight>()));
        painting::memory::room_for((indices.len() as u64).saturating_mul(bytes as u64))
            .map_err(|e| e.to_string())?;
        let mut vertices = Vec::new();
        vertices
            .try_reserve_exact(indices.len())
            .map_err(|e| e.to_string())?;
        for index in indices {
            let i = index as usize;
            let bind = *animation
                .bind
                .get(i)
                .ok_or_else(|| format!("No bind vertex with index {index}"))?;
            let weights = if groups == 0 {
                vec![JointWeight {
                    joint: 0,
                    weight: 1.,
                }]
            } else {
                let row = i * groups..(i + 1) * groups;
                rig.joints[row.clone()]
                    .iter()
                    .flatten()
                    .zip(rig.weights[row].iter().flatten())
                    .filter(|(_, weight)| **weight > 0.)
                    .map(|(&joint, &weight)| JointWeight { joint, weight })
                    .collect()
            };
            vertices.push(SkinVertex {
                index,
                bind,
                position: mesh.positions[i],
                weights,
            });
        }
        Ok(Outcome::SkinSample { id, vertices })
    }
}
