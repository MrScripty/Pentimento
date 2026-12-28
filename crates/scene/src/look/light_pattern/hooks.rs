//! Integration points shared by both lighting backends.
/// How the engine reads the texture of a spot light.
pub(in crate::look) const SPOT_TEXTURE: &str = "    var texture_sample = 1f;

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
#[cfg(not(target_arch = "wasm32"))]
pub(in crate::look) const SPOT_PATTERN: &str = "    var texture_sample = vec3<f32>(1.0);
    @if(LIGHT_TEXTURES) {
        texture_sample = light_pattern((*light).decal_index, (*input).P, (*input).layers[LAYER_BASE].N);
    }
";
/// How the engine reads the texture of a directional light.
pub(in crate::look) const SUN_TEXTURE: &str = "    var texture_sample = 1f;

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
#[cfg(not(target_arch = "wasm32"))]
pub(in crate::look) const SUN_PATTERN: &str = "    var texture_sample = vec3<f32>(1.0);
    @if(LIGHT_TEXTURES) {
        texture_sample = light_pattern((*light).decal_index, (*input).P, N);
    }
";
