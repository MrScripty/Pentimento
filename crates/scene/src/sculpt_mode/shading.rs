//! Looks for the sculpted surface that replace the object's material on screen.

use bevy::asset::embedded_asset;
use bevy::mesh::MeshVertexBufferLayoutRef;
use bevy::pbr::{MaterialPipeline, MaterialPipelineKey};
use bevy::prelude::*;
use bevy::render::render_resource::{
    AsBindGroup, RenderPipelineDescriptor, SpecializedMeshPipelineError,
};
use bevy::shader::ShaderRef;
use pentimento_ipc::SculptShading;

/// Lights the surface by its direction to the viewer, like a matcap.
#[derive(Asset, AsBindGroup, TypePath, Clone)]
pub(crate) struct SculptLook {
    #[uniform(0)]
    kind: u32,
}

impl SculptLook {
    /// `None` shows the object's own material.
    pub fn of(shading: SculptShading) -> Option<Self> {
        let kind = match shading {
            SculptShading::Object => return None,
            SculptShading::Clay => 1,
            SculptShading::Wax => 2,
            SculptShading::Metal => 3,
            SculptShading::Normals => 4,
        };
        Some(Self { kind })
    }
}

impl Material for SculptLook {
    fn fragment_shader() -> ShaderRef {
        "embedded://pentimento_scene/sculpt_mode/shaders/sculpt_look.wesl".into()
    }

    fn specialize(
        _: &MaterialPipeline,
        descriptor: &mut RenderPipelineDescriptor,
        _: &MeshVertexBufferLayoutRef,
        _: MaterialPipelineKey<Self>,
    ) -> Result<(), SpecializedMeshPipelineError> {
        // Open and turned over surfaces are visible from both sides.
        descriptor.primitive.cull_mode = None;
        Ok(())
    }
}

pub(super) fn plugin(app: &mut App) {
    // Tests of the sculpt logic run without assets.
    if app.world().contains_resource::<AssetServer>() {
        embedded_asset!(app, "shaders/sculpt_look.wesl");
        app.add_plugins(MaterialPlugin::<SculptLook>::default());
    }
}
