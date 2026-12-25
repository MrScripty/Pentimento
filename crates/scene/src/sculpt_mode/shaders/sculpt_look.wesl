// Looks of the sculpted surface that do not depend on the lights of the scene.
// Like a picture of a lit ball, they map the direction of the surface to a color.

import bevy_pbr::render::{
    forward_io::VertexOutput,
    mesh_view_bindings::view,
};
import package::sculpt_mode::shaders::painted_height::{PaintedHeight, shown_normal};

struct Look {
    // 1 clay, 2 wax, 3 metal, 4 normals
    kind: u32,
}

@group(constants::MATERIAL_BIND_GROUP) @binding(0)
var<uniform> look: Look;
@group(constants::MATERIAL_BIND_GROUP) @binding(1)
var<uniform> height: PaintedHeight;
@group(constants::MATERIAL_BIND_GROUP) @binding(2)
var slopes: texture_2d<f32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(3)
var slopes_sampler: sampler;

fn clay(n: vec3<f32>, light: f32, shine: f32) -> vec3<f32> {
    let dark = vec3(0.075, 0.040, 0.030);
    let lit = vec3(0.560, 0.300, 0.200);
    return mix(dark, lit, light) + 0.05 * pow(shine, 12.0) * vec3(1.0, 0.9, 0.8);
}

fn wax(n: vec3<f32>, light: f32, shine: f32) -> vec3<f32> {
    let dark = vec3(0.170, 0.035, 0.022);
    let lit = vec3(0.640, 0.240, 0.150);
    // Light travels through the thin edges.
    let edge = pow(1.0 - clamp(n.z, 0.0, 1.0), 2.0);
    return mix(dark, lit, light) + edge * vec3(0.200, 0.055, 0.030)
        + 0.35 * pow(shine, 60.0) + 0.06 * pow(shine, 8.0);
}

fn metal(n: vec3<f32>, light: f32, shine: f32) -> vec3<f32> {
    // A bright ceiling, a dark horizon and a dim floor.
    let ceiling = smoothstep(0.05, 0.55, n.y);
    let ground = smoothstep(-0.10, -0.70, n.y);
    let band = 0.030 + 0.42 * ceiling + 0.10 * ground;
    let edge = pow(1.0 - clamp(n.z, 0.0, 1.0), 4.0);
    return vec3(0.92, 0.96, 1.0) * (band + 0.25 * edge) + 0.9 * pow(shine, 40.0);
}

@fragment
fn fragment(@builtin(front_facing) front: bool, in: VertexOutput) -> @location(0) vec4<f32> {
    var bent = in.world_normal;
@if(VERTEX_UVS_A) {
    let change = textureSample(slopes, slopes_sampler, in.uv).xy;
    bent = shown_normal(in, height, change, dpdx(in.uv), dpdy(in.uv));
}
    let world = normalize(bent) * select(-1.0, 1.0, front);
    let normal = normalize((view.view_from_world * vec4(world, 0.0)).xyz);
    // Turn with the line of sight, so perspective does not distort the look.
    let at = (view.view_from_world * vec4(in.world_position.xyz, 1.0)).xyz;
    let sight = select(normalize(-at), vec3(0.0, 0.0, 1.0), view.clip_from_view[3].w == 1.0);
    let right = normalize(vec3(sight.z, 0.0, -sight.x));
    let up = cross(sight, right);
    let n = vec3(dot(normal, right), dot(normal, up), dot(normal, sight));

    let key = normalize(vec3(-0.45, 0.65, 0.62));
    let fill = normalize(vec3(0.70, -0.10, 0.45));
    let light = clamp(0.85 * smoothstep(-0.35, 1.0, dot(n, key))
        + 0.18 * max(dot(n, fill), 0.0), 0.0, 1.0);
    let shine = max(dot(n, normalize(key + vec3(0.0, 0.0, 1.0))), 0.0);

    var color: vec3<f32>;
    if look.kind == 1u {
        color = clay(n, light, shine);
    } else if look.kind == 2u {
        color = wax(n, light, shine);
    } else if look.kind == 3u {
        color = metal(n, light, shine);
    } else {
        color = pow(normal * 0.5 + 0.5, vec3(2.2));
    }
@if(VERTEX_COLORS)
    color *= in.color.rgb;
    return vec4(color, 1.0);
}
