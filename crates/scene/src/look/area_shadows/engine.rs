//! Adds shadows of area lights and patterns of other lights to the engine's shaders.
//!
//! The engine lights all materials with one library of shaders, in which area lights
//! have no place for a shadow. It is changed here, when it was read and before anything
//! is made of it. So neither the engine nor any material needs a version of its own.

pub(in crate::look) use crate::look::shaders::{Change, apply};
use crate::look::{light_pattern, medium};
use bevy::prelude::*;
use bevy::shader::Shader;
use light_pattern::hooks::{SPOT_PATTERN, SPOT_TEXTURE, SUN_PATTERN, SUN_TEXTURE};

/// The tables of the engine, which take in the maps.
const TEXTURE: &str = "view_bindings::area_light_luts";

const CHANGES: [Change; 3] = [
    // Distinguish a fragment beyond all volumes from a dark one inside.
    Change {
        file: "bevy_pbr/light_probe/irradiance_volume.wesl",
        texts:&[
            (r#"        let uvw = stp / atlas_resolution;

        // The bottom half of each cube slice is the negative part, so choose it if applicable on each
        // slice.
        let neg_offset = select(vec3(0.0f), vec3(0.5f), N < vec3(0.0f));

        let uvw_x = uvw + vec3(0.0f, neg_offset.x, 0.0f);
        let uvw_y = uvw + vec3(0.0f, neg_offset.y, 1.0f / 3.0f);
        let uvw_z = uvw + vec3(0.0f, neg_offset.z, 2.0f / 3.0f);

        let rgb_x = textureSampleLevel(irradiance_volume_texture, irradiance_volume_sampler, uvw_x, 0.0).rgb;
        let rgb_y = textureSampleLevel(irradiance_volume_texture, irradiance_volume_sampler, uvw_y, 0.0).rgb;
        let rgb_z = textureSampleLevel(irradiance_volume_texture, irradiance_volume_sampler, uvw_z, 0.0).rgb;

        // Use Valve's formula to sample.
        let NN = N * N;
        total_irradiance += (rgb_x * NN.x + rgb_y * NN.y + rgb_z * NN.z) * query_result.intensity *
            query_result.weight;

"#,include_str!("../bounce/visibility.wesl")),
            ("    return total_irradiance;",
            "    return select(vec3<f32>(-1.0), total_irradiance, total_weight > 0.0);")],
        more:String::new,
    },
    Change {
        file: "bevy_pbr/render/pbr_functions.wesl",
        texts: &[
            (
                "        indirect_light += irradiance_volume_light * diffuse_color * diffuse_occlusion;
        found_diffuse_indirect = true;",
                "        if (irradiance_volume_light.x >= 0.0) {
            indirect_light += irradiance_volume_light * diffuse_color * diffuse_occlusion;
            found_diffuse_indirect = true;
        }",
            ),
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
    let missing = "Area shadows, light patterns or the sky outside bounced light may be missing";
    apply(
        &CHANGES,
        &mut arrived,
        &mut shaders,
        &mut done.ready,
        missing,
    );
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
        crate::offscreen::graphics(
            &mut app,
            RenderPlugin {
                render_creation: RenderCreation::Automatic(Box::new(settings)),
                ..default()
            },
        )
        .init_resource::<Shaders>()
        .add_systems(Last, change_shaders);
        app.finish();
        app.cleanup();
        let started = web_time::Instant::now();
        while !app.world().resource::<Shaders>().ready() {
            assert!(started.elapsed().as_secs() < 30, "a shader is unknown");
            app.update();
        }
    }
}
