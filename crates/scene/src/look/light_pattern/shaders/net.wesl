// The shape and drift of reflected water are independent of texture bindings.
struct Net {
    first: vec2<f32>,
    second: vec2<f32>,
    blend: f32,
}

fn net_coordinates(place: vec2<f32>, moved: vec4<f32>, sway: f32) -> Net {
    let turn = 6.283185307179586;
    let bent = place + 0.016 * vec2<f32>(
        sin(turn * (dot(place, vec2<f32>(0.9, 1.7)) + sway)),
        sin(turn * (dot(place, vec2<f32>(1.6, -1.1)) - 2.0 * sway + 0.3)),
    );
    // Turned by 37 degrees and a little smaller.
    let other = 1.17 * vec2<f32>(
        0.7986 * bent.x - 0.6018 * bent.y,
        0.6018 * bent.x + 0.7986 * bent.y,
    );
    let layer = sin(turn * dot(place, vec2<f32>(0.31, 0.17)))
        * sin(turn * dot(place, vec2<f32>(-0.13, 0.37)) + 1.0);
    return Net(bent + moved.xy, other + moved.zw, smoothstep(-0.12, 0.12, layer));
}
