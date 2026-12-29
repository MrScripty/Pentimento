//! Teaches the engine's own shaders to scatter light.
//!
//! All materials share one library of shaders, which is changed when it arrives, like
//! `area_shadows/engine.rs` does. What is added belongs to materials with relief
//! mapping, which nothing else in Pentimento uses. The programs of all others stay as
//! they were, to the letter.

use crate::look::shaders::{self as engine, Change};
use bevy::prelude::*;
use bevy::shader::Shader;

/// Draws the light that enters instead of the surface.
pub(super) const LIGHT: &str = "SCATTER_LIGHT";
/// The same for the side that is turned away.
pub(super) const BACK: &str = "SCATTER_BACK";

const CHANGES: [Change; 5] = [
    Change {
        file: "bevy_pbr/render/pbr_types.wesl",
        texts: &[(
            "    directional_shadow_factor: f32,
};
",
            "    directional_shadow_factor: f32,
    /// Share of the light that spreads below the surface.
    scatter: f32,
    /// How far it goes there, in metres.
    reach: vec3<f32>,
    /// How much light from behind shows through thin parts.
    glow: f32,
    /// Color of light that goes through a sheet.
    far_color: vec3<f32>,
    /// Tells objects apart.
    object: u32,
};
",
        )],
        more: String::new,
    },
    Change {
        file: "bevy_pbr/render/pbr_fragment.wesl",
        texts: &[
            // There is no depth in the depth map.
            (
                "@if(VERTEX_UVS && VERTEX_TANGENTS)
    if ((flags & pbr_types::STANDARD_MATERIAL_FLAGS_DEPTH_MAP_BIT) != 0u) {
",
                "@if(VERTEX_UVS && VERTEX_TANGENTS && !RELIEF_MAPPING)
    if ((flags & pbr_types::STANDARD_MATERIAL_FLAGS_DEPTH_MAP_BIT) != 0u) {
",
            ),
            (
                "        pbr_input.material.diffuse_transmission = diffuse_transmission;
",
                "        pbr_input.material.diffuse_transmission = diffuse_transmission;
@if(RELIEF_MAPPING && !PREPASS_PIPELINE && VERTEX_UVS && VERTEX_UVS_A)
        take_surface(&pbr_input, in.instance_index, slot, uv);
@if(RELIEF_MAPPING && !PREPASS_PIPELINE && !(VERTEX_UVS && VERTEX_UVS_A))
        take_surface(&pbr_input, in.instance_index, slot, vec2<f32>(0.0));
",
            ),
        ],
        more: surface,
    },
    Change {
        file: "bevy_pbr/render/pbr_functions.wesl",
        texts: &[
            (
                "    in: pbr_types::PbrInput,
) -> vec4<f32> {
    var output_color: vec4<f32> = in.material.base_color;
",
                "    given: pbr_types::PbrInput,
) -> vec4<f32> {
    var in = given;
    // Light that comes from below, and the share that does not.
    @if(RELIEF_MAPPING)
    var from_below = vec3<f32>(0.0);
    @if(RELIEF_MAPPING)
    var local_share = 1.0;
@if(RELIEF_MAPPING) {
    // Light through a sheet is stopped by what stands behind it.
    in.flags |= MESH_FLAGS_TRANSMITTED_SHADOW_RECEIVER_BIT;
}
@if(SCATTER_LIGHT) {
    @if(SCATTER_BACK)
    if (in.scatter < LEAST_SCATTER && in.material.specular_transmission > 0.0) {
        // The opposite face of a transparent solid supplies the exit depth.
        return packed_light(vec3<f32>(0.0), in);
    }
    if (in.scatter < LEAST_SCATTER) {
        discard;
    }
    // All light that enters, whatever becomes of it.
    in.material.base_color = vec4<f32>(1.0, 1.0, 1.0, in.material.base_color.a);
    in.material.emissive = vec4<f32>(0.0);
    in.material.metallic = 0.0;
    in.material.reflectance = vec3<f32>(0.0);
    in.material.diffuse_transmission = 0.0;
    in.material.specular_transmission = 0.0;
    in.material.clearcoat = 0.0;
}
@if(SCATTER_BACK) {
    // Seen from outside, not through the object.
    if (dot(in.world_normal, in.V) > 0.0) {
        in.world_normal = -in.world_normal;
        in.N = -in.N;
    }
    in.V = in.N;
}
@if(RELIEF_MAPPING && VIEW_TRANSMISSION_TEXTURE && !SCATTER_LIGHT) {
    @if(STANDARD_MATERIAL_SPECULAR_TRANSMISSION)
    if (in.material.specular_transmission > 0.0) {
        in.material.thickness = glass_distance(in);
    }
    let spreading = saturate((in.scatter - LEAST_SCATTER) / (1.0 - LEAST_SCATTER));
    if (spreading > 0.0) {
        let found = light_from_below(in);
        local_share = 1.0 - spreading * found.a;
        from_below = found.rgb * spreading * found.a;
    }
}
    var output_color: vec4<f32> = in.material.base_color;
",
            ),
            (
                "    let diffuse_color = calculate_diffuse_color(
        output_color.rgb,
        metallic,
        specular_transmission,
        diffuse_transmission
    );
",
                "    var diffuse_color = calculate_diffuse_color(
        output_color.rgb,
        metallic,
        specular_transmission,
        diffuse_transmission
    );
    @if(RELIEF_MAPPING)
    from_below *= diffuse_color;
    @if(RELIEF_MAPPING)
    diffuse_color *= local_share;
",
            ),
            (
                "    let diffuse_transmissive_color = output_color.rgb * (1.0 - metallic) * (1.0 - specular_transmission) * diffuse_transmission;
",
                "    @if(RELIEF_MAPPING)
    let transmissive_color = in.far_color;
    @else
    let transmissive_color = output_color.rgb;
    let diffuse_transmissive_color = transmissive_color * (1.0 - metallic) * (1.0 - specular_transmission) * diffuse_transmission;
",
            ),
            // Reflections do not enter, not even at grazing angles.
            (
                "    if (!use_ssr) {
        indirect_light += environment_light.specular * specular_occlusion;
",
                "    @if(SCATTER_LIGHT)
    let reflects = false;
    @else
    let reflects = !use_ssr;
    if (reflects) {
        indirect_light += environment_light.specular * specular_occlusion;
",
            ),
            (
                "    output_color = clustering::cluster_debug_visualization(
",
                "    @if(SCATTER_LIGHT)
    output_color = packed_light(output_color.rgb, in);
    @if(RELIEF_MAPPING && !SCATTER_LIGHT)
    output_color = vec4<f32>(output_color.rgb + from_below, output_color.a);

    output_color = clustering::cluster_debug_visualization(
",
            ),
        ],
        more: light,
    },
    Change {
        file: "bevy_pbr/transmission.wesl",
        texts:&[
            // A rough glass sample must stay inside screen color, even
            // when the texture contains adjacent subsurface light planes.
            ("let offset_position = (subview_position * viewport_size + viewport_origin) / full_size;",
             "let edge = clamp(subview_position * viewport_size, vec2<f32>(0.5), viewport_size - 0.5);
    let offset_position = (edge + viewport_origin) / full_size;"),
            ("let modified_offset_position = offset_position + rotated_spiral_offset * blur_intensity * (1.0 - f32(pixel_checkboard) * 0.1);",
             "let full_size = vec2<f32>(textureDimensions(view_bindings::view_transmission_texture));
        let viewport = view_bindings::view.viewport;
        let offset_pixels = rotated_spiral_offset * viewport.zw * blur_intensity * (1.0 - f32(pixel_checkboard) * 0.1);
        let modified_offset_position = clamp(offset_position * full_size + offset_pixels,
            viewport.xy + 0.5, viewport.xy + viewport.zw - 0.5) / full_size;"),
            ("offset_position * view_bindings::view.viewport.zw, 0.0, 0.0), 0u) > frag_coord.z {
        background_color",
             "offset_position * vec2<f32>(textureDimensions(view_bindings::view_transmission_texture)), 0.0, 0.0), 0u) > frag_coord.z {
        background_color"),
            ("modified_offset_position * view_bindings::view.viewport.zw, 0.0, 0.0), 0u)",
             "modified_offset_position * full_size, 0.0, 0.0), 0u)"),
            // Bevy looks down -Z. With a negative radius the limiter
            // divides black by zero. NaNs then erase reflections on WebGL.
            ("(transmission_roughness * transmission_roughness) / view_z;",
             "(transmission_roughness * transmission_roughness) / max(abs(view_z), 0.000001);"),
            ("let normalized_rgb = normalize(sample.rgb);
        result += vec4(min(sample.rgb, normalized_rgb / saturate(blur_intensity / 2.0)), sample.a);",
             "let limit = max(1.0, length(sample.rgb) * saturate(blur_intensity / 2.0));
        result += vec4(sample.rgb / limit, sample.a);"),
            // In a low dynamic range target, the inverse tone curve
            // estimates its multiplier from the ratio of two lengths.
            ("background_color = approximate_inverse_tone_mapping(background_color, view_bindings::view.color_grading);",
             "if (any(background_color.rgb > vec3<f32>(0.0))) {
        background_color = approximate_inverse_tone_mapping(background_color, view_bindings::view.color_grading);
    }"),
            ("result = approximate_inverse_tone_mapping(result, view_bindings::view.color_grading);",
             "if (any(result.rgb > vec3<f32>(0.0))) {
        result = approximate_inverse_tone_mapping(result, view_bindings::view.color_grading);
    }"),
        ],
        more:String::new,
    },
    Change {
        file: "bevy_pbr/render/pbr_lighting.wesl",
        texts: &[(
            "    let spec_weight = F0 * t2.x + (1.0 - F0) * t2.y;
",
            "    @if(SCATTER_LIGHT)
    let spec_weight = vec3<f32>(0.0);
    @else
    let spec_weight = F0 * t2.x + (1.0 - F0) * t2.y;
",
        )],
        more: String::new,
    },
];

/// A file of this folder, which tests may read anew to try changes.
fn text(name: &str, built_in: &str) -> String {
    #[cfg(test)]
    if let Some(folder) = std::env::var_os("PENTIMENTO_SCATTER_SHADERS") {
        let text = std::fs::read_to_string(std::path::Path::new(&folder).join(name)).unwrap();
        return format!("\n{text}");
    }
    let _ = name;
    format!("\n{built_in}")
}

fn surface() -> String {
    text("surface.wesl", include_str!("shaders/surface.wesl"))
}
fn light() -> String {
    text("light.wesl", include_str!("shaders/light.wesl"))
}

/// Which of the engine's shaders know how to scatter light.
#[derive(Resource, Default)]
pub(super) struct Shaders {
    ready: [bool; CHANGES.len()],
}

impl Shaders {
    pub fn ready(&self) -> bool {
        self.ready.iter().all(|ready| *ready)
    }
}

/// Change shaders in the frame in which they arrive, before the renderer takes them.
pub(super) fn change_shaders(
    mut arrived: MessageReader<AssetEvent<Shader>>,
    mut shaders: ResMut<Assets<Shader>>,
    mut done: ResMut<Shaders>,
) {
    let missing = "Light does not spread below surfaces";
    let ready = &mut done.ready;
    engine::apply(&CHANGES, &mut arrived, &mut shaders, ready, missing);
}
