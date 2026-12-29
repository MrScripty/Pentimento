// Additional suns share the native shader's direct BRDF and a packed
// orthographic map. Positive Z points toward the source.
struct Sun {
    direction: vec3<f32>,
    power: vec3<f32>,
    pattern_index: u32,
}

fn sun_count() -> u32 {
    if (tile_width(0i) < 4i) { return 0u; }
    return light_word(0i, 10i);
}

fn sun_visibility(start: i32, world: vec3<f32>) -> f32 {
    let shadow = i32(light_word(0i, start + 7i));
    if (shadow <= 0i) { return 1.0; }
    let h = vec4(world, 1.0);
    let q = vec3(
        dot(light_row(0i, start + 8i), h),
        dot(light_row(0i, start + 12i), h),
        dot(light_row(0i, start + 16i), h),
    );
    if (any(q.xy < vec2(0.0f)) || any(q.xy >= vec2(1.0f))) { return 1.0; }
    let side = SHADOW_EDGE;
    let xy = q.xy * f32(side) - 0.5f;
    let lo = vec2<i32>(floor(xy));
    let part = fract(xy);
    var lit = 0.0f;
    for (var k = 0i; k < 4i; k += 1i) {
        let delta = vec2(k % 2i, k / 2i);
        let p = clamp(lo + delta, vec2(0i), vec2(side - 1i));
        let i = p.x + p.y * side;
        let depth = light_texel(0i, shadow + i / 4i)[i % 4i];
        let weight = select(1.0f - part, part, delta == vec2(1i));
        if (depth <= 0.0 || q.z + (1.5f / f32(side)) >= depth) {
            lit += weight.x * weight.y;
        }
    }
    return lit;
}

fn sun_at(index: u32, world: vec3<f32>, shadows: bool) -> Sun {
    let start = i32(light_word(0i, 11i) + index * 20u);
    let direction = light_row(0i, start).xyz;
    var power = light_row(0i, start + 3i).xyz;
    if (shadows) {
        power *= sun_visibility(start, world);
    }
    return Sun(direction, power, light_word(0i, start + 6i));
}
