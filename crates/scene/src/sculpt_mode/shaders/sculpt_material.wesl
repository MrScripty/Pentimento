// The object's own material on the sculpted surface, with its painted height.

import bevy_pbr::render::{
    forward_io::{FragmentOutput, VertexOutput},
    pbr_fragment::pbr_input_from_standard_material,
    pbr_functions::{alpha_discard, apply_pbr_lighting, main_pass_post_lighting_processing},
    pbr_types::STANDARD_MATERIAL_FLAGS_UNLIT_BIT,
};
import package::sculpt_mode::shaders::painted_height::{PaintedHeight, shown_normal};

@group(constants::MATERIAL_BIND_GROUP) @binding(100)
var<uniform> height: PaintedHeight;
@group(constants::MATERIAL_BIND_GROUP) @binding(101)
var slopes: texture_2d<f32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(102)
var slopes_sampler: sampler;

@fragment
fn fragment(vertex_output: VertexOutput, @builtin(front_facing) is_front: bool) -> FragmentOutput {
    var in = vertex_output;
@if(VERTEX_UVS_A) {
    let change = textureSample(slopes, slopes_sampler, in.uv).xy;
    in.world_normal = shown_normal(in, height, change, dpdx(in.uv), dpdy(in.uv));
}
    var pbr_input = pbr_input_from_standard_material(in, is_front);
    pbr_input.material.base_color = alpha_discard(
        pbr_input.material.flags,
        pbr_input.material.alpha_cutoff,
        pbr_input.material.base_color
    );
    var out: FragmentOutput;
    if (pbr_input.material.flags & STANDARD_MATERIAL_FLAGS_UNLIT_BIT) == 0u {
        out.color = apply_pbr_lighting(pbr_input);
    } else {
        out.color = pbr_input.material.base_color;
    }
    out.color = main_pass_post_lighting_processing(pbr_input, out.color);
    return out;
}
