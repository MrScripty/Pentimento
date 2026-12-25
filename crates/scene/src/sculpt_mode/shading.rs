//! Looks for the sculpted surface that replace the object's material on screen, and
//! the painted height that all of them show.

use bevy::asset::embedded_asset;
use bevy::mesh::MeshVertexBufferLayoutRef;
use bevy::pbr::{ExtendedMaterial, MaterialExtension, MaterialPipeline, MaterialPipelineKey};
use bevy::prelude::*;
use bevy::render::render_resource::{
    AsBindGroup, RenderPipelineDescriptor, ShaderType, SpecializedMeshPipelineError,
};
use bevy::shader::{ShaderRef, load_shader_library};
use pentimento_ipc::SculptShading;

/// How much a value of one in the texture of slopes means, as the shader reads it.
#[derive(ShaderType, Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct HeightUniform {
    pub world_from_local: Mat4,
    pub strength: Vec2,
}

/// Painted height as light and shade. Without `slopes` there is none.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct ShownRelief {
    pub uniform: HeightUniform,
    /// Change of height from texel to texel along the axes of the texture.
    pub slopes: Option<Handle<Image>>,
}

/// Lights the surface by its direction to the viewer, like a matcap.
#[derive(Asset, AsBindGroup, TypePath, Clone)]
pub(crate) struct SculptLook {
    #[uniform(0)]
    kind: u32,
    #[uniform(1)]
    height: HeightUniform,
    #[texture(2)]
    #[sampler(3)]
    slopes: Option<Handle<Image>>,
}

impl SculptLook {
    /// `None` shows the object's own material.
    pub fn of(shading: SculptShading, relief: &ShownRelief) -> Option<Self> {
        let kind = match shading {
            SculptShading::Object => return None,
            SculptShading::Clay => 1,
            SculptShading::Wax => 2,
            SculptShading::Metal => 3,
            SculptShading::Normals => 4,
        };
        Some(Self {
            kind,
            height: relief.uniform,
            slopes: relief.slopes.clone(),
        })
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

/// The object's own material together with its painted height. The normal map which
/// shows it otherwise needs tangents, and those would have to follow every stroke.
pub(crate) type SculptMaterial = ExtendedMaterial<StandardMaterial, SculptRelief>;

#[derive(Asset, AsBindGroup, TypePath, Clone)]
pub(crate) struct SculptRelief {
    #[uniform(100)]
    height: HeightUniform,
    #[texture(101)]
    #[sampler(102)]
    slopes: Option<Handle<Image>>,
}

impl MaterialExtension for SculptRelief {
    fn fragment_shader() -> ShaderRef {
        "embedded://pentimento_scene/sculpt_mode/shaders/sculpt_material.wesl".into()
    }
}

/// `None` if the object's own material shows all there is.
pub(super) fn with_relief(own: &StandardMaterial, relief: &ShownRelief) -> Option<SculptMaterial> {
    let slopes = Some(relief.slopes.clone()?);
    Some(SculptMaterial {
        base: StandardMaterial {
            // Needs tangents, which the sculpted surface has not.
            normal_map_texture: None,
            ..own.clone()
        },
        extension: SculptRelief {
            height: relief.uniform,
            slopes,
        },
    })
}

pub(super) fn plugin(app: &mut App) {
    // Tests of the sculpt logic run without assets.
    if app.world().contains_resource::<AssetServer>() {
        load_shader_library!(app, "shaders/painted_height.wesl");
        embedded_asset!(app, "shaders/sculpt_look.wesl");
        embedded_asset!(app, "shaders/sculpt_material.wesl");
        app.add_plugins((
            MaterialPlugin::<SculptLook>::default(),
            MaterialPlugin::<SculptMaterial>::default(),
        ));
    }
}
