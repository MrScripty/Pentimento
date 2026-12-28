// Atlas rows follow the native volume's x, y, z order. The first eight
// texels each store one f32 as four exact byte values in half-float channels.
fn tile_width(layer: i32) -> i32 {
    return i32(textureDimensions(lightmaps_texture).x);
}

fn light_texel(layer: i32, i: i32) -> vec4<f32> {
    let width = tile_width(layer);
    return textureLoad(lightmaps_texture, vec2<i32>(i % width, i / width), 0);
}

fn light_cell(p: vec3<i32>, extent: vec3<i32>) -> vec4<f32> {
    return light_texel(0i, 12 + p.x + extent.x * (p.y + 2 * extent.y * p.z));
}

fn grid_light(world: vec3<f32>, N: vec3<f32>) -> vec3<f32> {
    if (textureDimensions(lightmaps_texture).x < 4u || grid_number(0i, 0) < 1.0f) {
        return vec3(-1.0f);
    }
    let resolution = vec3(grid_number(0i, 0), grid_number(0i, 1), grid_number(0i, 2));
    let center = vec3(grid_number(0i, 3), grid_number(0i, 4), grid_number(0i, 5));
    let steps = (world - center) / grid_number(0i, 6) + resolution * 0.5;
    if (any(steps < vec3(0.0f)) || any(steps > resolution)) {
        return vec3(-1.0f);
    }
    let stp = clamp(steps, vec3(0.5f), resolution - vec3(0.5f));
    let intensity = grid_number(0i, 7);
    var total_irradiance = vec3(0.0f);
    // VISIBILITY
    return total_irradiance;
}
