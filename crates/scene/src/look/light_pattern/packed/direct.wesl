@if(LIGHTMAP)
fn other_suns(input: ptr<function, LightingInput>, shadows: bool) -> vec3<f32> {
    var light = vec3(0.0f);
    let count = sun_count();
    for (var i = 0u; i < count; i += 1u) {
        let sun = sun_at(i, (*input).P, shadows);
        light += directional_energy(input, true, sun.direction, sun.power, sun.pattern_index, 0.0);
    }
    return light;
}
