//! Adds shadows of area lights and patterns of other lights to the engine's shaders.
//!
//! The engine lights all materials with one library of shaders, in which area lights
//! have no place for a shadow. It is changed here, when it was read and before anything
//! is made of it. So neither the engine nor any material needs a version of its own.

use crate::look::{light_pattern, medium};
use bevy::prelude::*;
use bevy::shader::{Shader, Source};

/// The tables of the engine, which take in the maps.
const TEXTURE: &str = "view_bindings::area_light_luts";

/// A file of the engine, and what is replaced in it. Each text is there exactly once.
pub(in crate::look) struct Change {
    pub file: &'static str,
    pub texts: &'static [(&'static str, &'static str)],
    /// What is added at the end.
    pub more: fn() -> String,
}

const CHANGES: [Change; 2] = [
    Change {
        file: "bevy_pbr/render/pbr_functions.wesl",
        texts: &[
            // The points that depth is drawn from are lights without light.
            (
                "            i < clusterable_object_index_ranges.first_spot_light_index_offset;
            i = i + 1u) {
        let light_id = clustering::get_clusterable_object_id(i);
",
                "            i < clusterable_object_index_ranges.first_spot_light_index_offset;
            i = i + 1u) {
        let light_id = clustering::get_clusterable_object_id(i);
        if (all(view_bindings::clustered_lights.data[light_id].color_inverse_square_range.rgb
                == vec3<f32>(0.0))) {
            continue;
        }
",
            ),
            (
                "    // This combines a clustered path if AVAILABLE_STORAGE_BUFFER_BINDINGS >= 3\n",
                "    let area_face = area_facing(in.world_position.xyz, in.world_normal);\n",
            ),
            (
                "        direct_light += light_contrib;\n",
                "        var area_arriving = 1.0;
        @if(AVAILABLE_STORAGE_BUFFER_BINDINGS__GE_3)
        if ((in.flags & MESH_FLAGS_SHADOW_RECEIVER_BIT) != 0u
                && any(light_contrib > vec3<f32>(0.0))) {
            area_arriving = area_light_arriving(
                &light,
                clustering::get_clusterable_object_id(i),
                in.world_position.xyz,
                area_face,
                in.world_normal,
                in.N,
                in.frag_coord.xy,
            );
        }
        direct_light += light_contrib * area_arriving;
",
            ),
            (
                "        transmitted_light += transmitted_light_contrib;\n",
                "        var area_transmitted = 1.0;
        @if(AVAILABLE_STORAGE_BUFFER_BINDINGS__GE_3)
        if ((in.flags & MESH_FLAGS_SHADOW_RECEIVER_BIT) != 0u
                && (in.flags & MESH_FLAGS_TRANSMITTED_SHADOW_RECEIVER_BIT) != 0u
                && any(transmitted_light_contrib > vec3<f32>(0.0))) {
            area_transmitted = area_light_arriving(
                &light,
                clustering::get_clusterable_object_id(i),
                diffuse_transmissive_lobe_world_position.xyz,
                area_face,
                in.world_normal,
                -in.N,
                in.frag_coord.xy,
            );
        }
        transmitted_light += transmitted_light_contrib * area_transmitted;
",
            ),
            // Transparent objects go through water or air by themselves.
            (
                "    var output_color = input_color;\n",
                "    var output_color = input_color;
    @if(CLUSTERED_DECALS_ARE_USABLE) {
        output_color = medium_over(
            output_color,
            pbr_input.material.flags,
            pbr_input.world_position.xyz,
        );
    }
",
            ),
        ],
        more: || lookup() + &medium::over(),
    },
    Change {
        file: "bevy_pbr/render/pbr_lighting.wesl",
        texts: &[
            // Its tables may lie in the corner of a larger texture.
            (
                "    let LUT_SCALE = 63.0 / 64.0;
    let LUT_BIAS  =  0.5 / 64.0;
",
                "    let LUT_SIZE = f32(textureDimensions(view_bindings::area_light_luts).x);
    let LUT_SCALE = 63.0 / LUT_SIZE;
    let LUT_BIAS  =  0.5 / LUT_SIZE;
",
            ),
            // Spot and sun lights shine through patterns of our own.
            (SPOT_TEXTURE, SPOT_PATTERN),
            (SUN_TEXTURE, SUN_PATTERN),
        ],
        more: || light_pattern::shader() + &medium::sunlight(),
    },
];

/// How the engine reads the texture of a spot light.
const SPOT_TEXTURE: &str = "    var texture_sample = 1f;

@if(LIGHT_TEXTURES)
    if (*light).decal_index != 0xFFFFFFFFu {
        let local_position = (view_bindings::clustered_decals.decals[(*light).decal_index].local_from_world *
            vec4((*input).P, 1.0)).xyz;
        if local_position.z < 0.0 {
            let decal_uv = (local_position.xy / (local_position.z * (*light).spot_light_tan_angle)) * vec2(-0.5, 0.5) + 0.5;
            let image_index = view_bindings::clustered_decals.decals[(*light).decal_index].base_color_texture_index;

            texture_sample = textureSampleLevel(
                view_bindings::clustered_decal_textures[image_index],
                view_bindings::clustered_decal_sampler,
                decal_uv,
                0.0
            ).r;
        }
    }
";
const SPOT_PATTERN: &str = "    var texture_sample = vec3<f32>(1.0);
    @if(LIGHT_TEXTURES) {
        texture_sample = light_pattern((*light).decal_index, (*input).P, (*input).layers[LAYER_BASE].N);
    }
";
/// How the engine reads the texture of a directional light.
const SUN_TEXTURE: &str = "    var texture_sample = 1f;

@if(LIGHT_TEXTURES)
    if (*light).decal_index != 0xFFFFFFFFu {
        let local_position = (view_bindings::clustered_decals.decals[(*light).decal_index].local_from_world *
            vec4((*input).P, 1.0)).xyz;
        let decal_uv = local_position.xy * vec2(-0.5, 0.5) + 0.5;

        // if tiled or within tile
        if (view_bindings::clustered_decals.decals[(*light).decal_index].tag != 0u)
                || all(clamp(decal_uv, vec2(0.0), vec2(1.0)) == decal_uv)
        {
            let image_index = view_bindings::clustered_decals.decals[(*light).decal_index].base_color_texture_index;

            texture_sample = textureSampleLevel(
                view_bindings::clustered_decal_textures[image_index],
                view_bindings::clustered_decal_sampler,
                decal_uv - floor(decal_uv),
                0.0
            ).r;
        } else {
            texture_sample = 0f;
        }
    }
";
const SUN_PATTERN: &str = "    var texture_sample = vec3<f32>(1.0);
    @if(LIGHT_TEXTURES) {
        texture_sample = light_pattern((*light).decal_index, (*input).P, N);
    }
";

/// A file of this folder, which tests may read anew to try changes.
fn text(name: &str, built_in: &str) -> String {
    #[cfg(test)]
    if let Some(folder) = std::env::var_os("PENTIMENTO_SHADERS") {
        return std::fs::read_to_string(std::path::Path::new(&folder).join(name)).unwrap();
    }
    let _ = name;
    built_in.to_owned()
}

fn rays() -> String {
    text("rays.wesl", include_str!("shaders/rays.wesl"))
}

/// The text for the engine. Without the tables there is no texture to look into.
fn lookup() -> String {
    let own = rays() + &text("lookup.wesl", include_str!("shaders/lookup.wesl"));
    let mut whole = String::from("\n");
    for line in own.replace("AREA_MAPS", TEXTURE).lines() {
        let item = ["fn ", "const ", "struct "];
        if item.iter().any(|start| line.starts_with(start)) {
            whole += "@if(AREA_LIGHT_LUTS)\n";
        }
        whole += line;
        whole += "\n";
    }
    whole
}

/// The program that finds out arriving light for what a light sees.
pub(super) fn resolve() -> Shader {
    let own = rays() + &text("resolve.wesl", include_str!("shaders/resolve.wesl"));
    Shader::from_wesl(
        own.replace("AREA_MAPS", "maps"),
        "area_shadows/resolve.wesl",
    )
}

/// The shader with the changes, or none if it is not what this was written for.
fn changed(change: &Change, source: &str) -> Option<String> {
    let mut source = source.to_owned();
    for (old, new) in change.texts {
        if source.matches(old).count() != 1 {
            return None;
        }
        source = source.replace(old, new);
    }
    Some(source + &(change.more)())
}

/// Whether the engine's shaders know shadows of area lights and patterns of others.
#[derive(Resource, Default)]
pub(crate) struct Shaders {
    ready: [bool; CHANGES.len()],
}

impl Shaders {
    pub fn ready(&self) -> bool {
        self.ready.iter().all(|ready| *ready)
    }
}

/// Change shaders in the frame in which they arrive, before the renderer takes them.
pub(in crate::look) fn change_shaders(
    mut arrived: MessageReader<AssetEvent<Shader>>,
    mut shaders: ResMut<Assets<Shader>>,
    mut done: ResMut<Shaders>,
) {
    let missing = "Area lights have no shadows and lights no patterns";
    apply(
        &CHANGES,
        &mut arrived,
        &mut shaders,
        &mut done.ready,
        missing,
    );
}

/// Make changes to the shaders that arrived. `missing` is what does not work without.
pub(in crate::look) fn apply(
    changes: &[Change],
    arrived: &mut MessageReader<AssetEvent<Shader>>,
    shaders: &mut Assets<Shader>,
    ready: &mut [bool],
    missing: &str,
) {
    for event in arrived.read() {
        let AssetEvent::Added { id } = event else {
            continue;
        };
        let Some(shader) = shaders.get(*id) else {
            continue;
        };
        let known = changes.iter().position(|c| shader.path.ends_with(c.file));
        let (Some(index), Source::Wesl(source)) = (known, &shader.source) else {
            continue;
        };
        let Some(source) = changed(&changes[index], source) else {
            error!("{missing}: {} is unknown", shader.path);
            continue;
        };
        let shader = Shader::from_wesl(source, shader.path.clone());
        // The renderer has not heard of this shader yet, so there is no change to tell.
        if let Some(now) = shaders.get_mut_untracked(*id) {
            *now = shader;
            ready[index] = true;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::render::RenderPlugin;
    use bevy::render::settings::{RenderCreation, WgpuSettings};

    /// Fails when another version of the engine has other shaders.
    #[test]
    fn the_shaders_of_this_engine_are_changed() {
        let mut app = App::new();
        let settings = WgpuSettings {
            backends: None,
            ..default()
        };
        app.add_plugins(
            DefaultPlugins
                .build()
                .disable::<bevy::log::LogPlugin>()
                .set(RenderPlugin {
                    render_creation: RenderCreation::Automatic(Box::new(settings)),
                    ..default()
                }),
        )
        .init_resource::<Shaders>()
        .add_systems(Last, change_shaders);
        app.finish();
        app.cleanup();
        let started = std::time::Instant::now();
        while !app.world().resource::<Shaders>().ready() {
            assert!(started.elapsed().as_secs() < 30, "a shader is unknown");
            app.update();
        }
    }
}
