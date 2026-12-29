//! Paint and UV attributes remain independent of the world-space atlas.
//! The native backend patches the area shadow library first. On adapters
//! without texture arrays we replace just its two inactive pattern hooks.
use super::super::{OTHER_PACE, PACE, SWAYS, hooks};
use crate::look::shaders::{self, Change};
use bevy::pbr::Lightmap;
use bevy::prelude::*;
use bevy::render::{Extract, camera::DirtySpecializations, sync_world::MainEntity};
use bevy::shader::Shader;

#[cfg(not(target_arch = "wasm32"))]
use hooks::{SPOT_PATTERN as SPOT, SUN_PATTERN as SUN};
#[cfg(target_arch = "wasm32")]
use hooks::{SPOT_TEXTURE as SPOT, SUN_TEXTURE as SUN};

// Bevy tracks material and mesh changes for pipeline specialization. A
// lightmap alone also changes the layout of bind group 2, in every pass.
pub(super) fn invalidate_bindings(
    added: Extract<Query<Entity, Changed<Lightmap>>>,
    mut removed: Extract<RemovedComponents<Lightmap>>,
    mut dirty: ResMut<DirtySpecializations>,
) {
    dirty
        .changed_renderables
        .extend(added.iter().chain(removed.read()).map(MainEntity::from));
}

#[derive(Resource, Default)]
pub(super) struct Shaders([bool; CHANGES.len()]);

impl Shaders {
    pub fn ready(&self) -> bool {
        self.0.iter().all(|ready| *ready)
    }
}

fn light_grid() -> String {
    // The depth test and weights are shared with the native shader. Only
    // addressing of the texels and the location of the intensity differ.
    let visibility = include_str!("../../bounce/visibility.wesl")
        .replace("textureLoad(irradiance_volume_texture, ", "light_cell(")
        .replace(", 0);", ", extent);")
        .replace("query_result.intensity * query_result.weight", "intensity");
    include_str!("atlas.wesl").replace("// VISIBILITY", &visibility)
        + include_str!("../shaders/net.wesl")
        + &projectors()
        + &include_str!("sun.wesl").replace("SHADOW_EDGE", &format!("{}i", super::shadow::EDGE))
}

fn projectors() -> String {
    let speeds = format!("{}, {}, {}, {}", PACE.x, PACE.y, OTHER_PACE.x, OTHER_PACE.y);
    include_str!("projection.wesl")
        .replace("// SPEEDS", &speeds)
        .replace("SWAY_RATE", &SWAYS.to_string())
}

#[cfg(not(target_arch = "wasm32"))]
pub(in crate::look::light_pattern) fn array() -> String {
    (include_str!("array.wesl").to_owned() + &projectors())
        .replace("\nfn ", "\n@if(LIGHT_TEXTURES)\nfn ")
}

// An empty UV rectangle identifies this renderer's world-space lightmap.
// Continue to use the regular lightmap for any other rectangle.
const CHANGES: [Change; 5] = [
    Change {
        file: "bevy_pbr/render/pbr_lighting.wesl",
        texts: &[
            ("import package::{", "@if(LIGHTMAP) import package::lightmap::{projected_light, sun_count, sun_at};\nimport package::{"),
            // Keep the engine's whole directional BRDF in one function.
            // Both a hardware slot and an atlas record can provide its inputs.
            ("    let light = &view_bindings::lights.directional_lights[light_id];\n\n    let L = (*light).direction_to_light.xyz;",""),
            ("fn directional_light(\n    light_id: u32,\n    input: ptr<function, LightingInput>,\n    enable_diffuse: bool\n) -> vec3<f32> {",
             "fn directional_light(light_id: u32, input: ptr<function, LightingInput>, enable_diffuse: bool) -> vec3<f32> {
    let light = &view_bindings::lights.directional_lights[light_id];
    return directional_energy(input, enable_diffuse, (*light).direction_to_light.xyz, (*light).color.rgb, (*light).decal_index, (*light).sun_disk_angular_size);
}

fn directional_energy(
    input: ptr<function, LightingInput>, enable_diffuse: bool, L: vec3<f32>,
    power: vec3<f32>, pattern_index: u32, disk: f32
) -> vec3<f32> {"),
            ("color *= (*light).color.rgb * texture_sample;", "color *= power * texture_sample;"),
            ("calculate_visible_sun_ratio(atmosphere, r, mu_light, (*light).sun_disk_angular_size)", "calculate_visible_sun_ratio(atmosphere, r, mu_light, disk)"),
            (SPOT, "    var texture_sample = vec3<f32>(1.0);
    @if(LIGHTMAP) {
        let span = light_pattern_pixel((*input).P, (*input).layers[LAYER_BASE].N);
        texture_sample = projected_light(0i, (*light).decal_index, (*input).P, span, view_bindings::globals.time);
    }
"),
            (SUN, "    var texture_sample = vec3<f32>(1.0);
    @if(LIGHTMAP) {
        let span = light_pattern_pixel((*input).P, N);
        texture_sample = projected_light(0i, pattern_index, (*input).P, span, view_bindings::globals.time);
    }
"),
        ],
        more: || include_str!("../shaders/pixel.wesl").to_owned() + include_str!("direct.wesl"),
    },
    Change {
        // The single-texture environment path exposes this flag as u32.
        file: "bevy_pbr/light_probe/environment_map.wesl",
        texts: &[(
            "light_probes.view_environment_map_affects_lightmapped_mesh_diffuse;",
            "(light_probes.view_environment_map_affects_lightmapped_mesh_diffuse != 0u);",
        )],
        more: String::new,
    },
    Change {
        // A fragment outside the grid keeps its environment lighting.
        file: "bevy_pbr/render/pbr_functions.wesl",
        texts: &[
            ("    // directional lights (direct)\n",
            "    @if(LIGHTMAP) {
        direct_light += lighting::other_suns(&lighting_input, (in.flags & MESH_FLAGS_SHADOW_RECEIVER_BIT) != 0u);
        @if(STANDARD_MATERIAL_DIFFUSE_TRANSMISSION)
        transmitted_light += lighting::other_suns(&transmissive_lighting_input, (in.flags & (MESH_FLAGS_SHADOW_RECEIVER_BIT | MESH_FLAGS_TRANSMITTED_SHADOW_RECEIVER_BIT)) != 0u);
    }
    // directional lights (direct)\n"),
            (
            "    indirect_light += in.lightmap_light * diffuse_color;\n    found_diffuse_indirect = true;",
            "    if (in.lightmap_light.x >= 0.0f) {\n        indirect_light += in.lightmap_light * diffuse_color;\n        found_diffuse_indirect = true;\n    }",
        )],
        more: String::new,
    },
    Change {
        file: "bevy_pbr/lightmap.wesl",
        texts: &[(
            "fn lightmap(uv: vec2<f32>, exposure: f32, instance_index: u32) -> vec3<f32> {",
            r#"fn lightmap(uv: vec2<f32>, exposure: f32, instance_index: u32, world: vec3<f32>, N: vec3<f32>, occlusion: vec3<f32>) -> vec3<f32> {
    if (all(mesh[instance_index].lightmap_uv_rect == vec2(0u))) {
        let indirect = grid_light(world, N);
        return select(indirect * occlusion, indirect, indirect.x < 0.0f);
    }"#,
        )],
        more: light_grid,
    },
    Change {
        file: "bevy_pbr/render/pbr_fragment.wesl",
        texts: &[(
            "pbr_input.lightmap_light = lightmap(in.uv_b, lightmap_exposure, in.instance_index);",
            r#"@if(VERTEX_UVS_B)
        let baked_uv = in.uv_b;
        @else
        let baked_uv = vec2(0.0f);
        pbr_input.lightmap_light = lightmap(baked_uv, lightmap_exposure, in.instance_index, pbr_input.world_position.xyz, pbr_input.N, pbr_input.diffuse_occlusion);"#,
        )],
        more: String::new,
    },
];

pub(super) fn prepare_library(
    mut arrived: MessageReader<AssetEvent<Shader>>,
    mut library: ResMut<Assets<Shader>>,
    mut ready: ResMut<Shaders>,
) {
    shaders::apply(
        &CHANGES,
        &mut arrived,
        &mut library,
        &mut ready.0,
        "The light atlas is unavailable",
    );
}
