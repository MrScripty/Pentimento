// Wires, points and the tint of selected faces over an edited object.
//
// Thin wires are lines with a state per end. Wide edges and points are quads that
// grow to their size in pixels here, so moving the camera needs no new mesh.

import bevy_pbr::render::{
    mesh_functions::{get_world_from_local, mesh_position_local_to_world},
    mesh_view_bindings::view,
    view_transformations::position_world_to_clip,
};

struct Style {
    // How much of the overlay is left. It is fainter where surfaces hide nothing.
    strength: f32,
}

@group(constants::MATERIAL_BIND_GROUP) @binding(0)
var<uniform> style: Style;

struct Vertex {
    @builtin(instance_index) instance_index: u32,
    @location(0) position: vec3<f32>,
    // Wide marks only: the other end of an edge.
    @if(VERTEX_NORMALS && !TINT)
    @location(1) other: vec3<f32>,
    // Kind of mark, and the corner of its quad.
    @if(!TINT)
    @location(2) mark: vec2<f32>,
}

struct Shown {
    @builtin(position) position: vec4<f32>,
    @location(0) @interpolate(linear) color: vec4<f32>,
    // From -1 to 1 across a point.
    @location(1) @interpolate(linear) across: vec2<f32>,
}

const SELECTED = vec4<f32>(1.0, 0.24, 0.015, 1.0);
const ACTIVE = vec4<f32>(1.0, 1.0, 1.0, 1.0);

fn clip_of(position: vec3<f32>, instance: u32) -> vec4<f32> {
    let world = mesh_position_local_to_world(get_world_from_local(instance), vec4(position, 1.0));
    var clip = position_world_to_clip(world.xyz);
    // Just in front of the surface it lies on. Depth grows toward the camera.
    clip.z *= 1.002;
    return clip;
}

// The mesh of a surface whose faces are all selected.
@if(TINT)
@vertex
fn vertex(in: Vertex) -> Shown {
    var out: Shown;
    out.position = clip_of(in.position, in.instance_index);
    out.color = vec4(SELECTED.rgb, 0.22);
    out.across = vec2(0.0);
    return out;
}

@if(!VERTEX_NORMALS && !TINT)
@vertex
fn vertex(in: Vertex) -> Shown {
    var out: Shown;
    out.position = clip_of(in.position, in.instance_index);
    // 0 plain, 1 selected, 2 hard. A line between two states blends them.
    let plain = vec4(0.004, 0.005, 0.007, 0.62);
    let hard = vec4(0.03, 0.30, 0.85, 0.95);
    out.color = select(mix(plain, SELECTED, clamp(in.mark.x, 0.0, 1.0)), hard, in.mark.x > 1.5);
    out.across = vec2(0.0);
    return out;
}

@if(VERTEX_NORMALS && !TINT)
@vertex
fn vertex(in: Vertex) -> Shown {
    var out: Shown;
    var clip = clip_of(in.position, in.instance_index);
    let size = view.viewport.zw;
    let kind = u32(in.mark.x + 0.5);
    out.across = vec2(0.0);
    if kind == 0u {
        out.color = vec4(SELECTED.rgb, 0.22);
    } else if kind <= 2u {
        var end = clip_of(in.other, in.instance_index);
        if end.w < 0.001 && clip.w > 0.001 {
            // The other end is behind the camera.
            end = mix(clip, end, (clip.w - 0.001) / (clip.w - end.w));
        }
        let way = (end.xy / end.w - clip.xy / clip.w) * size;
        let along = way / max(length(way), 0.0001);
        let wide = vec2(-along.y, along.x) * in.mark.y * 1.4;
        clip.x += wide.x * 2.0 / size.x * clip.w;
        clip.y += wide.y * 2.0 / size.y * clip.w;
        clip.z *= 1.0005;
        out.color = select(SELECTED, ACTIVE, kind == 2u);
    } else {
        let corner = u32(in.mark.y + 0.5);
        out.across = vec2(f32(corner & 1u), f32(corner >> 1u)) * 2.0 - 1.0;
        let radius = select(4.0, 2.7, kind == 3u);
        clip.x += out.across.x * radius * 2.0 / size.x * clip.w;
        clip.y += out.across.y * radius * 2.0 / size.y * clip.w;
        clip.z *= 1.001;
        out.color = select(select(SELECTED, ACTIVE, kind == 5u), vec4(0.004, 0.005, 0.007, 0.9), kind == 3u);
    }
    out.position = clip;
    return out;
}

@fragment
fn fragment(in: Shown) -> @location(0) vec4<f32> {
    if dot(in.across, in.across) > 1.0 {
        discard;
    }
    return vec4(in.color.rgb, in.color.a * style.strength);
}
