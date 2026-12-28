// If the number of different images exceeds the available bindings, one
// array slot holds the same atlas used on single-texture devices.
fn tile_width(layer: i32) -> i32 {
    return i32(textureDimensions(view_bindings::clustered_decal_textures[layer]).x);
}

fn light_texel(layer: i32, i: i32) -> vec4<f32> {
    let width = tile_width(layer);
    return textureLoad(view_bindings::clustered_decal_textures[layer], vec2<i32>(i % width, i / width), 0);
}
