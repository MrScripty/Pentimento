/// What the material says about light below its surface. `surface_shading.rs` packs it
/// into the fields that depth maps have otherwise.
@if(RELIEF_MAPPING && !PREPASS_PIPELINE)
fn take_surface(
    pbr_input: ptr<function, pbr_types::PbrInput>,
    instance_index: u32,
    slot: u32,
    uv: vec2<f32>,
) {
    @if(BINDLESS)
    let own = pbr_bindings::material_array[material_indices[slot].material];
    @else
    let own = pbr_bindings::material;
    let packed = own.max_relief_mapping_search_steps;
    let far = u32(own.max_parallax_layer_count);
    var scatter = f32(packed >> 24u) / 255.0;
    var reach = three_bytes(packed);
    var glow = own.lightmap_exposure;
    var through = own.diffuse_transmission;
    var finish = vec4<f32>(own.specular_transmission, 0.0, 0.0, 0.0);
    if (glow < 0.0) {
        let weights = u32(-glow) - 1u;
        finish.y = f32((weights >> 18u) & 63u) / 63.0;
        finish.z = f32((weights >> 12u) & 63u) / 63.0;
        finish.w = f32((weights >> 6u) & 63u) / 63.0;
        glow = f32(weights & 63u) / 63.0;
    }
    // Dark colors keep more steps as roots.
    var far_color = three_bytes(far) * three_bytes(far);
    var thickness = own.thickness;

    @if(VERTEX_UVS_A)
    if ((own.flags & pbr_types::STANDARD_MATERIAL_FLAGS_DEPTH_MAP_BIT) != 0u) {
        let tiles = packed >> 24u;
        // WebGL 2 has no bitCount intrinsic. Only these three tile flags exist.
        let count = 1u + (tiles & 1u) + ((tiles >> 1u) & 1u) + ((tiles >> 2u) & 1u);
        let first = surface_tile(slot, uv, 0u, count);
        scatter = first.r;
        glow = saturate(first.g / max(first.r, 0.002));
        through = first.b;
        (*pbr_input).material.reflectance *= first.a;
        // What is stored was multiplied by how much it matters, so that it blends.
        if ((tiles & 1u) != 0u) {
            reach = saturate(surface_tile(slot, uv, 1u, count).rgb / max(scatter, 0.002));
        }
        if ((tiles & 2u) != 0u) {
            let behind = surface_tile(slot, uv, 1u + (tiles & 1u), count);
            far_color = saturate(behind.rgb / max(through, 0.002));
            thickness *= saturate(behind.a / max(through, 0.002));
        }
        if ((tiles & 4u) != 0u) {
            finish = surface_tile(slot, uv, count - 1u, count);
        }
    }

    (*pbr_input).material.specular_transmission = finish.x;
    // Approximate the polished layer with a narrower, stronger highlight.
    let rough = (*pbr_input).material.perceptual_roughness;
    (*pbr_input).material.perceptual_roughness = mix(rough, min(rough, 0.12), finish.y);
    (*pbr_input).material.reflectance *= 1.0 + 0.3 * finish.y;
    let base = max((*pbr_input).material.base_color.rgb, vec3<f32>(0.0));
    let rim = 1.0 - saturate(dot((*pbr_input).N, (*pbr_input).V));
    let fibers = sqrt(base) * rim * rim * finish.w;
    (*pbr_input).material.base_color += vec4<f32>(fibers, 0.0);
    (*pbr_input).material.emissive += vec4<f32>(base * (4.0 * finish.z), 0.0);
    (*pbr_input).scatter = scatter;
    (*pbr_input).reach = reach * own.parallax_depth_scale;
    (*pbr_input).glow = glow;
    (*pbr_input).far_color = far_color;
    (*pbr_input).material.diffuse_transmission = through;
    // Lengths are those of the scene, whatever size the object has.
    (*pbr_input).material.thickness = thickness;
    (*pbr_input).object = object_number(instance_index, slot);
}

@if(RELIEF_MAPPING && !PREPASS_PIPELINE)
fn three_bytes(packed: u32) -> vec3<f32> {
    return vec3<f32>(
        f32((packed >> 16u) & 255u),
        f32((packed >> 8u) & 255u),
        f32(packed & 255u),
    ) / 255.0;
}

/// One tile of the texture. They lie below each other, and none may show at the edge of
/// the next.
@if(RELIEF_MAPPING && !PREPASS_PIPELINE)
fn surface_tile(slot: u32, uv: vec2<f32>, tile: u32, count: u32) -> vec4<f32> {
    @if(BINDLESS)
    let texture = bindless_textures_2d[material_indices[slot].depth_map_texture];
    @else
    let texture = pbr_bindings::depth_map_texture;
    @if(BINDLESS)
    let sampler_ = bindless_samplers_filtering[material_indices[slot].depth_map_sampler];
    @else
    let sampler_ = pbr_bindings::depth_map_sampler;
    let half_texel = 0.5 * f32(count) / f32(textureDimensions(texture).y);
    let across = clamp(uv.y, half_texel, 1.0 - half_texel);
    let place = vec2<f32>(uv.x, (f32(tile) + across) / f32(count));
    return textureSampleLevel(texture, sampler_, place, 0.0);
}

/// Tells objects apart by where they stand. Parts of one object get the same number.
@if(RELIEF_MAPPING && !PREPASS_PIPELINE)
fn object_number(instance_index: u32, slot: u32) -> u32 {
    var place = mesh[instance_index].world_from_local;
    var number = (slot + 1u) * 2654435769u;
    for (var row = 0u; row < 3u; row = row + 1u) {
        var bits = bitcast<vec4<u32>>(place[row]);
        for (var column = 0u; column < 4u; column = column + 1u) {
            number = (number ^ bits[column]) * 16777619u;
            number = number ^ (number >> 15u);
        }
    }
    return number & 31u;
}
