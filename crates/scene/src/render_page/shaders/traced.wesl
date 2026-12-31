// Lays the traced picture and the handles over the view that objects are modeled in.

import bevy_core_pipeline::fullscreen_vertex_shader::FullscreenVertexOutput;

// Left, top, right and bottom edge of the picture, as shares of the view.
@group(0) @binding(0) var<uniform> place: vec4<f32>;
@group(0) @binding(1) var view: texture_2d<f32>;
@group(0) @binding(2) var picture: texture_2d<f32>;
// Lines on nothing, times their own coverage.
@group(0) @binding(3) var handles: texture_2d<f32>;
@group(0) @binding(4) var smooth_sampler: sampler;

@fragment
fn fragment(in: FullscreenVertexOutput) -> @location(0) vec4<f32> {
    let inside = (in.uv - place.xy) / (place.zw - place.xy);
    let below = textureSampleLevel(view, smooth_sampler, in.uv, 0.0);
    let traced = textureSampleLevel(picture, smooth_sampler, inside, 0.0);
    let lines = textureSampleLevel(handles, smooth_sampler, in.uv, 0.0);
    if any(inside < vec2(0.0)) || any(inside > vec2(1.0)) {
        return vec4(below.rgb * (1.0 - lines.a) + lines.rgb, below.a);
    }
    return vec4(traced.rgb * (1.0 - lines.a) + lines.rgb, 1.0);
}
