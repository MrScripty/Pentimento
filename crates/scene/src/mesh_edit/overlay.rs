//! Material of the wires, points and tinted faces over an edited object.

use bevy::asset::embedded_asset;
use bevy::mesh::MeshVertexBufferLayoutRef;
use bevy::pbr::{MaterialPipeline, MaterialPipelineKey};
use bevy::prelude::*;
use bevy::render::render_resource::{
    AsBindGroup, CompareFunction, RenderPipelineDescriptor, SpecializedMeshPipelineError,
};
use bevy::shader::ShaderRef;

const SHADER: &str = "embedded://pentimento_scene/mesh_edit/shaders/overlay.wesl";

#[derive(Asset, AsBindGroup, TypePath, Clone)]
#[bind_group_data(Look)]
pub(super) struct Overlay {
    #[uniform(0)]
    strength: f32,
    look: Look,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(super) struct Look {
    /// Surfaces in front do not hide the overlay.
    see_through: bool,
    /// All of a surface has the color of selected faces.
    tint: bool,
}

impl From<&Overlay> for Look {
    fn from(overlay: &Overlay) -> Self {
        overlay.look
    }
}

impl Overlay {
    pub fn new(see_through: bool) -> Self {
        Self {
            strength: if see_through { 0.7 } else { 1.0 },
            look: Look {
                see_through,
                tint: false,
            },
        }
    }
    /// For showing the mesh of a surface once more, all of it selected.
    pub fn tint(see_through: bool) -> Self {
        let mut out = Self::new(see_through);
        out.look.tint = true;
        out
    }
}

impl Material for Overlay {
    fn vertex_shader() -> ShaderRef {
        SHADER.into()
    }
    fn fragment_shader() -> ShaderRef {
        SHADER.into()
    }
    fn alpha_mode(&self) -> AlphaMode {
        AlphaMode::Blend
    }
    fn enable_prepass() -> bool {
        false
    }
    fn enable_shadows() -> bool {
        false
    }

    fn specialize(
        _: &MaterialPipeline,
        descriptor: &mut RenderPipelineDescriptor,
        layout: &MeshVertexBufferLayoutRef,
        key: MaterialPipelineKey<Self>,
    ) -> Result<(), SpecializedMeshPipelineError> {
        let look = key.bind_group_data;
        let mut attributes = vec![Mesh::ATTRIBUTE_POSITION.at_shader_location(0)];
        if look.tint {
            descriptor.vertex.shader_defs.push("TINT".into());
        } else {
            // The normal holds the other end of a wide edge.
            if layout.0.contains(Mesh::ATTRIBUTE_NORMAL) {
                attributes.push(Mesh::ATTRIBUTE_NORMAL.at_shader_location(1));
            }
            attributes.push(Mesh::ATTRIBUTE_UV_0.at_shader_location(2));
        }
        descriptor.vertex.buffers = vec![layout.0.get_layout(&attributes)?];
        descriptor.primitive.cull_mode = None;
        if let Some(depth) = &mut descriptor.depth_stencil {
            depth.depth_write_enabled = Some(false);
            if look.see_through {
                depth.depth_compare = Some(CompareFunction::Always);
            }
        }
        Ok(())
    }
}

pub(super) fn plugin(app: &mut App) {
    // Tests of the editing logic run without assets.
    if app.world().contains_resource::<AssetServer>() {
        embedded_asset!(app, "shaders/overlay.wesl");
        app.add_plugins(MaterialPlugin::<Overlay>::default());
    }
}
