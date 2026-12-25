// Light and shade of painted height on the sculpted surface.
//
// The surface has no tangents, and strokes change it all the time. The directions of
// its texture are therefore read from how position and texture coordinate change from
// pixel to pixel, which needs nothing but the triangles.

import bevy_pbr::render::forward_io::VertexOutput;

struct PaintedHeight {
    // From the space of the object, in which height is measured, to the world.
    world_from_local: mat4x4<f32>,
    // Change of height over the whole width and height of the texture, for a value of
    // one in it. Zero without painted height.
    strength: vec2<f32>,
}

// The normal of the surface with its height, given where it is and how the height
// changes. The position may already lie on the displaced surface: what the height adds
// to it points along the normal, and that part does not count.
fn shown_normal(
    in: VertexOutput,
    height: PaintedHeight,
    change: vec2<f32>,
    uv_across: vec2<f32>,
    uv_down: vec2<f32>,
) -> vec3<f32> {
    let size = length(in.world_normal);
    if size == 0.0 || all(height.strength == vec2(0.0)) {
        return in.world_normal;
    }
    let normal = in.world_normal / size;
    // Height is a distance along the normal of the unscaled object.
    let local = transpose(mat3x3(
        height.world_from_local[0].xyz,
        height.world_from_local[1].xyz,
        height.world_from_local[2].xyz,
    )) * normal;
    let slope = change * height.strength * length(local);
    let across = flat_part(dpdx(in.world_position.xyz), normal);
    let down = flat_part(dpdy(in.world_position.xyz), normal);
    let first = cross(down, normal);
    let second = cross(normal, across);
    let area = dot(across, first);
    let rise = dot(slope, uv_across) * first + dot(slope, uv_down) * second;
    let bent = abs(area) * normal - sign(area) * rise;
    // Triangles seen from the side have no area on screen.
    return select(normal, normalize(bent), dot(bent, bent) > 0.0);
}

fn flat_part(way: vec3<f32>, normal: vec3<f32>) -> vec3<f32> {
    return way - normal * dot(way, normal);
}
