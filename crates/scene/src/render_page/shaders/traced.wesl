// Lays the traced picture and the handles over the view that objects are modeled in.

import bevy_core_pipeline::fullscreen_vertex_shader::FullscreenVertexOutput;

struct Places {
    // Left, top, right and bottom edge of the picture, as shares of the view.
    picture: vec4<f32>,
    snapshot: vec4<f32>,
    // The snapshot is shown at the left of the first number.
    divider: vec4<f32>,
}
@group(0) @binding(0) var<uniform> places: Places;
@group(0) @binding(1) var view: texture_2d<f32>;
@group(0) @binding(2) var picture: texture_2d<f32>;
// Lines on nothing, times their own coverage.
@group(0) @binding(3) var handles: texture_2d<f32>;
@group(0) @binding(4) var smooth_sampler: sampler;
@group(0) @binding(5) var snapshot: texture_2d<f32>;

@fragment
fn fragment(in: FullscreenVertexOutput) -> @location(0) vec4<f32> {
    let compared = in.uv.x < places.divider.x;
    let place = select(places.picture, places.snapshot, compared);
    let inside = (in.uv - place.xy) / (place.zw - place.xy);
    let below = textureSampleLevel(view, smooth_sampler, in.uv, 0.0);
    let now = textureSampleLevel(picture, smooth_sampler, inside, 0.0);
    let kept = textureSampleLevel(snapshot, smooth_sampler, inside, 0.0);
    let lines = textureSampleLevel(handles, smooth_sampler, in.uv, 0.0);
    if any(inside < vec2(0.0)) || any(inside > vec2(1.0)) {
        return vec4(below.rgb * (1.0 - lines.a) + lines.rgb, below.a);
    }
    let light = select(now.rgb, kept.rgb, compared);
    return vec4(light * (1.0 - lines.a) + lines.rgb, 1.0);
}
