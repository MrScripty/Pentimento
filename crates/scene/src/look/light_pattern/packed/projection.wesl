fn light_word(layer: i32, i: i32) -> u32 {
    let b = vec4<u32>(light_texel(layer, i));
    return b.x | (b.y << 8u) | (b.z << 16u) | (b.w << 24u);
}

fn grid_number(layer: i32, i: i32) -> f32 {
    return bitcast<f32>(light_word(layer, i));
}

// The same coordinates and filter footprint as a native projector. Images
// are consecutive rows in one buffer, with each smaller level following it.
fn light_row(layer: i32, base: i32) -> vec4<f32> {
    return vec4(grid_number(layer, base), grid_number(layer, base + 1), grid_number(layer, base + 2), grid_number(layer, base + 3));
}

fn tile_sample(layer: i32, start: i32, size: vec2<i32>, uv: vec2<f32>) -> vec3<f32> {
    let p = fract(uv) * vec2<f32>(size) - 0.5;
    let t = fract(p);
    let a = (vec2<i32>(floor(p)) + size) % size;
    let b = (a + 1) % size;
    let x = start + a.y * size.x;
    let y = start + b.y * size.x;
    let top = mix(light_texel(layer, x + a.x).rgb, light_texel(layer, x + b.x).rgb, t.x);
    let bottom = mix(light_texel(layer, y + a.x).rgb, light_texel(layer, y + b.x).rgb, t.x);
    return mix(top, bottom, t.y);
}

fn tile_read(layer: i32, first: i32, extent: vec2<i32>, at: vec2<f32>, level: f32) -> vec3<f32> {
    var size = extent;
    var start = first;
    for (var i = 0; i < i32(level); i += 1) {
        if (max(size.x, size.y) <= 1) { break; }
        start += size.x * size.y;
        size = max(size / 2, vec2(1i));
    }
    let a = tile_sample(layer, start, size, at);
    if (max(size.x, size.y) == 1 || fract(level) < 0.00001) {
        return a;
    }
    let b = tile_sample(layer, start + size.x * size.y, max(size / 2, vec2(1i)), at);
    return mix(a, b, fract(level));
}

fn projected_light(layer: i32, index: u32, world: vec3<f32>, wide: f32, now: f32) -> vec3<f32> {
    if (index == 0xFFFFFFFFu || tile_width(layer) < 4i || index >= light_word(layer, 8)) {
        return vec3(1.0f);
    }
    let base = i32(light_word(layer, 9) + 20u * index);
    let position = vec4(world, 1.0);
    let depth = dot(light_row(layer, base + 8), position);
    if (depth <= 0.0) {
        return vec3(1.0f);
    }
    let right = light_row(layer, base);
    let down = light_row(layer, base + 4);
    let uv = vec2(dot(right, position), dot(down, position)) / depth + 0.5;
    let extent = vec2<i32>(i32(light_word(layer, base + 12)), i32(light_word(layer, base + 13)));
    let first = i32(light_word(layer, base + 14));
    let flags = light_word(layer, base + 15);
    let settings = light_row(layer, base + 16);
    let elapsed = settings.w + (now - settings.z) * settings.y;
    let moved = elapsed * vec4<f32>(// SPEEDS
    );
    let level = log2(max(1.0, wide * length(right.xyz) / depth * f32(extent.x)));
    var arriving = vec3(0.0f);
    if ((flags & 2u) != 0u) {
        let net = net_coordinates(uv, moved, elapsed * SWAY_RATE);
        let a = tile_read(layer, first, extent, net.first, level).r;
        let b = tile_read(layer, first, extent, net.second, level + 0.23).r;
        arriving = vec3(mix(a, b, net.blend));
    } else if ((flags & 1u) != 0u) {
        arriving = tile_read(layer, first, extent, uv + moved.xy, level);
    } else if (all(uv >= vec2(0.0f)) && all(uv <= vec2(1.0f))) {
        let edge = min(0.5 * exp2(ceil(level)) / vec2<f32>(extent), vec2(0.5f));
        arriving = tile_read(layer, first, extent, clamp(uv, edge, 1.0 - edge), level);
    }
    return mix(vec3(1.0f), arriving, settings.x);
}
