// Width of a pixel on a surface. One that is seen from the side is longer than wide,
// and this lies between the two.
fn light_pattern_pixel(P: vec3<f32>, N: vec3<f32>) -> f32 {
    let toward = view_bindings::view.world_position.xyz - P;
    let away = max(length(toward), 1.0e-6);
    let facing = max(abs(dot(N, toward)) / away, 0.05);
    let parallel = view_bindings::view.clip_from_view[3][3] == 1.0;
    let high = abs(view_bindings::view.clip_from_view[1][1]) * view_bindings::view.viewport.w;
    return 2.0 * select(away, 1.0, parallel) / (high * sqrt(facing));
}
