//! glTF skins reference the original positions. The ordinary scene copy keeps
//! the posed positions for rendering and formats that only carry a still.
//! Nodes and weights hold the rest pose, whatever the timeline shows. Other programs take
//! them for the rest pose, and channels that a clip leaves out keep these values.
use super::{Data, FLOAT, Piece};
use crate::animation::{Animation, Interpolation, Target};
use bevy::prelude::{Mat4, Vec3};
use serde_json::{Value, json};
use std::collections::BTreeMap;

const UNSIGNED_SHORT: u32 = 5123;

#[derive(Default)]
struct Clip {
    samplers: Vec<Value>,
    channels: Vec<Value>,
}

#[derive(Default)]
pub(super) struct Motion {
    pub(super) roots: Vec<usize>,
    pub(super) nodes: Vec<Value>,
    skins: Vec<Value>,
    // One action across several objects must play its channels together.
    clips: BTreeMap<String, Clip>,
}

impl Motion {
    pub(super) fn add(
        &mut self,
        data: &mut Data,
        index: usize,
        piece: &Piece,
        mesh: &mut Value,
    ) -> Result<(), String> {
        let base = self.nodes.len();
        self.roots.push(base);
        self.nodes.push(json!({
            "name": piece.name,
            "mesh": index,
            "translation": piece.place.translation.to_array(),
            "rotation": piece.place.rotation.normalize().to_array(),
            "scale": piece.place.scale.to_array(),
        }));
        let Some(animation) = &piece.animation else {
            return Ok(());
        };
        let rig = &animation.rig;
        let rest = rig.sample(piece.positions.len(), None)?;
        if !rig.shapes.is_empty() {
            mesh["weights"] = json!(rest.shapes);
            mesh["extras"] =
                json!({"targetNames":rig.shapes.iter().map(|s|&s.name).collect::<Vec<_>>()});
            let targets = rig
                .shapes
                .iter()
                .map(|s| {
                    let mut target = json!({"POSITION":data.position(&s.deltas)});
                    if !s.normals.is_empty() {
                        target["NORMAL"] = data
                            .attribute(
                                bytemuck::cast_slice(&s.normals),
                                FLOAT,
                                "VEC3",
                                s.normals.len(),
                            )
                            .into();
                    }
                    target
                })
                .collect::<Vec<_>>();
            mesh["primitives"][0]["targets"] = targets.into();
        }

        let bone_start = if !rig.bones.is_empty() {
            // glTF ignores the skinned mesh node's transform. Its skeleton carries
            // the object's placement, outside the animated local joint transforms.
            let root = self.nodes.len();
            let mut placement = std::mem::replace(
                &mut self.nodes[base],
                json!({
                    "name":piece.name, "mesh":index, "skin":self.skins.len(),
                }),
            );
            placement.as_object_mut().unwrap().remove("mesh");
            placement["name"] = format!("{} skeleton", piece.name).into();
            self.roots.push(root);
            self.nodes.push(placement);
            let start = self.nodes.len();
            let mut children = vec![Vec::new(); rig.bones.len() + 1];
            for (i, (bone, pose)) in rig.bones.iter().zip(&rest.bones).enumerate() {
                self.nodes.push(json!({
                    "name":bone.name,"translation":pose.translation,
                    "rotation":pose.rotation,"scale":pose.scale,
                }));
                children[bone.parent.map_or(0, |p| p + 1)].push(start + i);
            }
            for (i, list) in children.into_iter().enumerate() {
                if !list.is_empty() {
                    self.nodes[root + i]["children"] = json!(list);
                }
            }
            self.skins.push(json!({
                "joints":(start..self.nodes.len()).collect::<Vec<_>>(),
                "skeleton":root,
                "inverseBindMatrices":data.skin(animation,mesh)?,
            }));
            start
        } else {
            0
        };

        for clip in &rig.clips {
            let output = self.clips.entry(clip.name.clone()).or_default();
            for track in &clip.tracks {
                let (target, path, kind, n) = match track.target {
                    Target::Translation(i) => (bone_start + i, "translation", "VEC3", 3),
                    Target::Rotation(i) => (bone_start + i, "rotation", "VEC4", 4),
                    Target::Scale(i) => (bone_start + i, "scale", "VEC3", 3),
                    Target::Weights => (base, "weights", "SCALAR", 1),
                };
                let input = data.accessor(
                    bytemuck::cast_slice(&track.times),
                    FLOAT,
                    "SCALAR",
                    track.times.len(),
                );
                data.accessors[input]["min"] = json!([track.times[0]]);
                data.accessors[input]["max"] = json!([track.times.last().unwrap()]);
                let values = data.accessor(
                    bytemuck::cast_slice(&track.values),
                    FLOAT,
                    kind,
                    track.values.len() / n,
                );
                let interpolation = match track.interpolation {
                    Interpolation::Step => "STEP",
                    Interpolation::Linear => "LINEAR",
                    Interpolation::CubicSpline => "CUBICSPLINE",
                };
                output.channels.push(
                    json!({"sampler":output.samplers.len(),"target":{"node":target,"path":path}}),
                );
                output
                    .samplers
                    .push(json!({"input":input,"interpolation":interpolation,"output":values}));
            }
        }
        Ok(())
    }

    pub(super) fn finish(self, root: &mut Value) {
        if !self.skins.is_empty() {
            root["skins"] = self.skins.into();
        }
        if !self.clips.is_empty() {
            root["animations"]=self.clips.into_iter().map(|(name,clip)|
                json!({"name":name,"samplers":clip.samplers,"channels":clip.channels})
            ).collect::<Vec<_>>().into();
        }
    }
}

impl Data {
    pub(super) fn position(&mut self, positions: &[[f32; 3]]) -> usize {
        let at = self.attribute(
            bytemuck::cast_slice(positions),
            FLOAT,
            "VEC3",
            positions.len(),
        );
        let (mut low, mut high) = (Vec3::INFINITY, Vec3::NEG_INFINITY);
        for p in positions {
            low = low.min((*p).into());
            high = high.max((*p).into());
        }
        self.accessors[at]["min"] = json!(low.to_array());
        self.accessors[at]["max"] = json!(high.to_array());
        at
    }

    fn skin(&mut self, animation: &Animation, mesh: &mut Value) -> Result<usize, String> {
        let rig = &animation.rig;
        let count = animation.bind.len();
        let sets = (rig.joints.len() / count).max(1);
        let attributes = &mut mesh["primitives"][0]["attributes"];
        for set in 0..sets {
            let mut joints = Vec::with_capacity(count);
            let mut weights = Vec::with_capacity(count);
            for vertex in 0..count {
                let at = vertex * sets + set;
                let indices = rig.joints.get(at).copied().unwrap_or([0; 4]);
                if indices.iter().any(|i| *i > u16::MAX as u32) {
                    return Err("glTF skin indices must fit an unsigned 16-bit integer. Split the skeleton before export.".into());
                }
                let weight = rig.weights.get(at).copied().unwrap_or([1., 0., 0., 0.]);
                joints.push(std::array::from_fn::<u16, 4, _>(|i| {
                    if weight[i] == 0. {
                        0
                    } else {
                        indices[i] as u16
                    }
                }));
                weights.push(weight);
            }
            attributes[format!("JOINTS_{set}")] = self
                .attribute(bytemuck::cast_slice(&joints), UNSIGNED_SHORT, "VEC4", count)
                .into();
            attributes[format!("WEIGHTS_{set}")] = self
                .attribute(bytemuck::cast_slice(&weights), FLOAT, "VEC4", count)
                .into();
        }
        let matrices = rig.bindings()?;
        let packed: Vec<_> = matrices.iter().map(Mat4::to_cols_array).collect();
        Ok(self.accessor(bytemuck::cast_slice(&packed), FLOAT, "MAT4", packed.len()))
    }
}
