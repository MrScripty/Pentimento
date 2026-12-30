//! The shape that live layers are worked out on.
//!
//! Patterns lie on an object as it is at rest. If they were worked out on the shape that
//! a pose gives it, they would slide over the surface while a joint moves it, and every
//! frame of an animation would have to work them out again.

use crate::animation::{Animation, Rig};
use crate::surface_cache::{bare, mix, with_attribute, with_bytes, with_indices};
use bevy::prelude::Mesh;
#[cfg(all(feature = "atmosphere", not(target_arch = "wasm32")))]
use std::borrow::Cow;

/// Everything that the resting shape of a posed object is made from.
pub(crate) struct RestShape {
    rig: Rig,
    bind: Vec<[f32; 3]>,
    /// Has the pose of the moment, until the thread replaces it.
    layout: Mesh,
}

impl RestShape {
    /// `None` if the mesh is at rest itself.
    pub(crate) fn of(animation: Option<&Animation>, mesh: &Mesh) -> Option<Self> {
        let animation = animation.filter(|a| a.cursor.is_some())?;
        let rig = &animation.rig;
        Some(Self {
            rig: Rig {
                bones: rig.bones.clone(),
                joints: rig.joints.clone(),
                weights: rig.weights.clone(),
                shapes: rig.shapes.clone(),
                default_weights: rig.default_weights.clone(),
                clips: Vec::new(),
            },
            bind: animation.bind.clone(),
            layout: bare(mesh),
        })
    }

    /// The mesh with its texture layout. It has no normals.
    pub(crate) fn mesh(self) -> Result<Mesh, String> {
        laid(&self.rig, &self.bind, self.layout)
    }
}

fn laid(rig: &Rig, bind: &[[f32; 3]], mut layout: Mesh) -> Result<Mesh, String> {
    let positions = rig.deform(bind, None)?;
    if positions.len() != layout.count_vertices() {
        return Err("Rig no longer fits this mesh".into());
    }
    layout.insert_attribute(Mesh::ATTRIBUTE_POSITION, positions);
    Ok(layout)
}

/// The same where nobody waits for the next frame, so nothing has to be copied first.
#[cfg(all(feature = "atmosphere", not(target_arch = "wasm32")))]
pub(crate) fn at_rest<'a>(
    animation: Option<&Animation>,
    mesh: &'a Mesh,
) -> Result<Cow<'a, Mesh>, String> {
    match animation.filter(|a| a.cursor.is_some()) {
        Some(a) => laid(&a.rig, &a.bind, bare(mesh)).map(Cow::Owned),
        None => Ok(Cow::Borrowed(mesh)),
    }
}

/// Identity of the resting shape and its texture layout. It is the same in every pose.
pub(crate) fn contents(animation: &Animation, mesh: &Mesh) -> u64 {
    let rig = &animation.rig;
    let mut hash = with_bytes(1, bytemuck::cast_slice(&animation.bind));
    for bone in &rig.bones {
        let rest = &bone.rest;
        hash = mix(hash, bone.parent.map_or(0, |parent| parent as u64 + 1));
        hash = with_bytes(hash, bytemuck::cast_slice(&rest.translation));
        hash = with_bytes(hash, bytemuck::cast_slice(&rest.rotation));
        hash = with_bytes(hash, bytemuck::cast_slice(&rest.scale));
        let inverse = bone.inverse_bind.as_ref().map_or(&[][..], |m| &m[..]);
        hash = with_bytes(hash, bytemuck::cast_slice(inverse));
    }
    hash = with_bytes(hash, bytemuck::cast_slice(&rig.joints));
    hash = with_bytes(hash, bytemuck::cast_slice(&rig.weights));
    // Shape keys that rest at zero move nothing.
    for (shape, weight) in rig.shapes.iter().zip(&rig.default_weights) {
        if *weight != 0.0 {
            hash = mix(hash, weight.to_bits().into());
            hash = with_bytes(hash, bytemuck::cast_slice(&shape.deltas));
        }
    }
    with_indices(with_attribute(hash, mesh, Mesh::ATTRIBUTE_UV_0), mesh)
}
