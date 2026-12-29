// UI blend shader for transparent Dioxus/Vello overlay
// Samples the Vello-rendered texture and blends it over the 3D scene
// with proper alpha compositing.

import bevy_ui_render::ui_vertex_output::UiVertexOutput;

@group(1) @binding(0) var ui_texture: texture_2d<f32>;
@group(1) @binding(1) var ui_sampler: sampler;

@fragment
fn fragment(in: UiVertexOutput) -> @location(0) vec4<f32> {
    let color = textureSample(ui_texture, ui_sampler, in.uv);

    // Vello stores straight-alpha CSS colors in an unorm texture. Decode
    // sRGB before the linear blend and Bevy's final display conversion.
    let linear = select(
        pow((color.rgb + vec3(0.055)) / 1.055, vec3(2.4)),
        color.rgb / 12.92,
        color.rgb <= vec3(0.04045)
    );
    return vec4(linear, color.a);
}
