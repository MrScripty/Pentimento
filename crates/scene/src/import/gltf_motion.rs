//! Keep the hierarchy needed by each primitive, including animated ancestors.
//! Vertex data uses the original bind coordinates. The scene mesh shows the
//! model's initial pose and remains usable by hosts without playback controls.
use super::{Buffers, Document, Mat4, Node, Primitive, Semantic, Surface};
use crate::animation::{Animation, Bone, Clip, Interpolation, Pose, Rig, ShapeKey, Target, Track};
use gltf::animation::Property;
use std::collections::{HashMap, HashSet};

pub(super) struct Hierarchy<'a> {
    nodes: HashMap<usize, (Node<'a>, Mat4)>,
    parents: HashMap<usize, usize>,
    moving: HashSet<usize>,
}

impl<'a> Hierarchy<'a> {
    pub fn new(doc: &Document, places: &[(Node<'a>, Mat4)]) -> Self {
        let mut parents = HashMap::new();
        let nodes = places
            .iter()
            .cloned()
            .map(|(node, global)| {
                for child in node.children() {
                    parents.entry(child.index()).or_insert(node.index());
                }
                (node.index(), (node, global))
            })
            .collect();
        let moving = doc
            .animations()
            .flat_map(|clip| clip.channels())
            .filter_map(|channel| {
                let target = channel.target();
                (!matches!(target.property(), Property::MorphTargetWeights))
                    .then(|| target.node().index())
            })
            .collect();
        Self {
            nodes,
            parents,
            moving,
        }
    }

    fn ancestors(&self, node: usize, stop: Option<usize>) -> Result<Vec<usize>, String> {
        let mut path = Vec::new();
        let mut at = Some(node);
        while let Some(id) = at {
            if Some(id) == stop {
                return Ok(path);
            }
            if path.len() >= self.nodes.len() {
                return Err("Cyclic glTF skeleton".into());
            }
            if !self.nodes.contains_key(&id) {
                return Err("A glTF joint is outside the active scene".into());
            }
            path.push(id);
            at = self.parents.get(&id).copied();
        }
        if stop.is_some() {
            return Err("A joint is outside its glTF skeleton".into());
        }
        Ok(path)
    }

    /// Return the object placement. The transform of a skinned mesh belongs
    /// to its joints. A rigid animated object uses one influence per vertex.
    pub fn attach(
        &self,
        doc: &Document,
        buffers: &Buffers,
        node: &Node,
        primitive: &Primitive,
        surface: &mut Surface,
        place: Mat4,
    ) -> Result<Mat4, String> {
        let mut rig = Rig::default();
        let count = surface.positions.len();
        let names = shape_names(node);
        for (index, target) in primitive.morph_targets().enumerate() {
            let deltas = match target.positions() {
                Some(a) => buffers.read::<3>(&a)?,
                None => vec![[0.; 3]; count],
            };
            let normals = target
                .normals()
                .map(|a| buffers.read::<3>(&a))
                .transpose()?
                .unwrap_or_default();
            rig.shapes.push(ShapeKey {
                name: names
                    .get(index)
                    .cloned()
                    .unwrap_or_else(|| format!("Shape {}", index + 1)),
                deltas,
                normals,
            });
        }
        if !rig.shapes.is_empty() {
            rig.default_weights = node
                .weights()
                .or_else(|| node.mesh().and_then(|m| m.weights()))
                .unwrap_or_default()
                .to_vec();
        }
        let mut indexed = HashMap::new();
        let mut placement = place;
        if let Some(skin) = node.skin() {
            let joints: Vec<_> = skin.joints().map(|joint| joint.index()).collect();
            let binds = skin
                .inverse_bind_matrices()
                .map(|a| buffers.read::<16>(&a))
                .transpose()?;
            if joints.is_empty()
                || binds
                    .as_ref()
                    .is_some_and(|values| values.len() < joints.len())
            {
                return Err("Missing glTF joints or inverse bind matrices".into());
            }
            // A stationary skeleton container can remain the editable object transform.
            let anchor = skin
                .skeleton()
                .map(|n| n.index())
                .filter(|n| !joints.contains(n));
            let anchor = if let Some(id) = anchor
                && self
                    .ancestors(id, None)?
                    .iter()
                    .all(|i| !self.moving.contains(i))
                && super::super::transform(&self.nodes[&id].1).is_some()
            {
                Some(id)
            } else {
                None
            };
            placement = anchor.map_or(Mat4::IDENTITY, |id| self.nodes[&id].1);
            let mut order = Vec::new();
            for (i, joint) in joints.iter().enumerate() {
                let bone = self.include(*joint, anchor, &mut rig, &mut indexed)?;
                let matrix = binds
                    .as_ref()
                    .map_or(Mat4::IDENTITY.to_cols_array(), |v| v[i]);
                rig.bones[bone].inverse_bind = Some(matrix);
                order.push(u32::try_from(bone).map_err(|_| "Too many glTF joints for this mesh")?);
            }
            influences(buffers, primitive, &order, count, &mut rig)?;
        } else if !self.moving.is_empty()
            && self
                .ancestors(node.index(), None)?
                .iter()
                .any(|i| self.moving.contains(i))
        {
            placement = Mat4::IDENTITY;
            let bone = self.include(node.index(), None, &mut rig, &mut indexed)?;
            rig.bones[bone].inverse_bind = Some(Mat4::IDENTITY.to_cols_array());
            if bone != 0 {
                let joint = u32::try_from(bone).map_err(|_| "Too many glTF ancestors")?;
                rig.joints = vec![[joint, 0, 0, 0]; count];
                rig.weights = vec![[1., 0., 0., 0.]; count];
            }
        }
        if rig.shapes.is_empty() && rig.bones.is_empty() {
            return Ok(place);
        }
        if super::super::transform(&placement).is_none() {
            return Err(
                "Animated meshes need an invertible placement without shear or reflection".into(),
            );
        }
        rig.clips = clips(doc, buffers, &indexed, node.index())?;
        let bind = std::mem::take(&mut surface.positions);
        let normals = (!surface.normals.is_empty()).then(|| std::mem::take(&mut surface.normals));
        let animation = Animation {
            rig,
            cursor: None,
            bind,
            normals,
        };
        surface.positions = animation.rig.deform(&animation.bind, None)?;
        surface.normals = animation.posed_normals()?.unwrap_or_default();
        surface.animation = Some(animation);
        Ok(placement)
    }

    fn include(
        &self,
        joint: usize,
        anchor: Option<usize>,
        rig: &mut Rig,
        indices: &mut HashMap<usize, usize>,
    ) -> Result<usize, String> {
        let mut parent = None;
        for id in self.ancestors(joint, anchor)?.into_iter().rev() {
            if let Some(index) = indices.get(&id) {
                parent = Some(*index);
                continue;
            }
            let node = &self.nodes[&id].0;
            let (translation, rotation, scale) = node.transform().decomposed();
            let rest = Pose {
                translation,
                rotation,
                scale,
            };
            let matrix = Mat4::from_cols_array_2d(&node.transform().matrix());
            if !rest.matrix()?.abs_diff_eq(matrix, 1e-4) {
                return Err("An animated glTF node has a sheared transform".into());
            }
            let index = rig.bones.len();
            rig.bones.push(Bone {
                name: node
                    .name()
                    .map(str::to_owned)
                    .unwrap_or_else(|| format!("Joint {id}")),
                parent,
                rest,
                inverse_bind: None,
            });
            indices.insert(id, index);
            parent = Some(index);
        }
        parent.ok_or("A glTF joint cannot be its own ancestor".into())
    }
}

fn shape_names(node: &Node) -> Vec<String> {
    let Some(mesh) = node.mesh() else {
        return Vec::new();
    };
    let Some(extras) = mesh.extras() else {
        return Vec::new();
    };
    serde_json::from_str::<serde_json::Value>(extras.get())
        .ok()
        .and_then(|json| serde_json::from_value(json.get("targetNames")?.clone()).ok())
        .unwrap_or_default()
}

fn influences(
    buffers: &Buffers,
    primitive: &Primitive,
    order: &[u32],
    count: usize,
    rig: &mut Rig,
) -> Result<(), String> {
    let sets = primitive
        .attributes()
        .filter(|(s, _)| matches!(s, Semantic::Joints(_)))
        .count();
    if sets == 0
        || sets
            != primitive
                .attributes()
                .filter(|(s, _)| matches!(s, Semantic::Weights(_)))
                .count()
    {
        return Err("Missing glTF joint or weight set".into());
    }
    let records = sets.checked_mul(count).ok_or("Skin data size overflow")?;
    painting::memory::room_for((records as u64).saturating_mul(32)).map_err(|e| e.to_string())?;
    rig.joints = vec![[0; 4]; records];
    rig.weights = vec![[0.; 4]; records];
    for set in 0..sets {
        let get = |s| primitive.get(&s).ok_or("Missing glTF skin attributes");
        let indices = buffers.read_joints(&get(Semantic::Joints(set as u32))?)?;
        let weights = buffers.read::<4>(&get(Semantic::Weights(set as u32))?)?;
        if indices.len() != count || weights.len() != count {
            return Err("Skin attributes do not fit the mesh".into());
        }
        for (i, indices) in indices.iter().enumerate() {
            for (k, source) in indices.iter().enumerate() {
                rig.joints[i * sets + set][k] = *order
                    .get(*source as usize)
                    .ok_or("Skin refers to a missing glTF joint")?;
            }
            rig.weights[i * sets + set] = weights[i];
        }
    }
    for weights in rig.weights.chunks_exact_mut(sets) {
        if weights.iter().flatten().any(|w| !w.is_finite() || *w < 0.) {
            return Err("Invalid glTF skin weight".into());
        }
        let sum: f32 = weights.iter().flatten().sum();
        if sum == 0. {
            weights[0][0] = 1.;
        } else {
            for w in weights.iter_mut().flatten() {
                *w /= sum;
            }
        }
    }
    Ok(())
}

fn clips(
    doc: &Document,
    buffers: &Buffers,
    bones: &HashMap<usize, usize>,
    object: usize,
) -> Result<Vec<Clip>, String> {
    let mut clips = Vec::new();
    let mut names = HashSet::new();
    for animation in doc.animations() {
        let mut tracks = Vec::new();
        for channel in animation.channels() {
            let target = channel.target();
            let node = target.node().index();
            let sampler = channel.sampler();
            let source = sampler.output();
            let (target, values) = match (target.property(), bones.get(&node)) {
                (Property::Translation, Some(&i)) => (
                    Target::Translation(i),
                    buffers.read::<3>(&source)?.into_flattened(),
                ),
                (Property::Rotation, Some(&i)) => (
                    Target::Rotation(i),
                    buffers.read::<4>(&source)?.into_flattened(),
                ),
                (Property::Scale, Some(&i)) => (
                    Target::Scale(i),
                    buffers.read::<3>(&source)?.into_flattened(),
                ),
                (Property::MorphTargetWeights, _) if object == node => (
                    Target::Weights,
                    buffers.read::<1>(&source)?.into_flattened(),
                ),
                _ => continue,
            };
            let interpolation = match sampler.interpolation() {
                gltf::animation::Interpolation::Linear => Interpolation::Linear,
                gltf::animation::Interpolation::Step => Interpolation::Step,
                gltf::animation::Interpolation::CubicSpline => Interpolation::CubicSpline,
            };
            let times = buffers.read::<1>(&sampler.input())?.into_flattened();
            tracks.push(Track {
                target,
                times,
                values,
                interpolation,
            });
        }
        if tracks.is_empty() {
            continue;
        }
        let base = animation
            .name()
            .filter(|s| !s.trim().is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| format!("Clip {}", animation.index() + 1));
        let mut name = base.clone();
        let mut suffix = 2;
        while !names.insert(name.clone()) {
            name = format!("{base} {suffix}");
            suffix += 1;
        }
        clips.push(Clip { name, tracks });
    }
    Ok(clips)
}
