// What spot and sun lights shine through. This is added to the engine's shader of
// lights, and any other shading may call `light_pattern` with the `decal_index` of a
// light.
//
// An entry of the engine's table holds here: rows for across, down and what divides
// both; how far the two layers of a net have moved; in `world_position` the strength,
// the sway and the width of the texture; in `bounding_sphere_radius` its height; and
// in `tag` whether it repeats (1) and is a net (2).

const NO_LIGHT_PATTERN: u32 = 0xFFFFFFFFu;

// The part of a light that arrives at a place of a surface that faces along `N`.
@if(LIGHT_TEXTURES)
fn light_pattern(decal_index: u32, P: vec3<f32>, N: vec3<f32>) -> vec3<f32> {
    if decal_index == NO_LIGHT_PATTERN {
        return vec3<f32>(1.0);
    }
    return light_pattern_wide(decal_index, P, light_pattern_pixel(P, N));
}

// The same, as the mean over so many metres.
@if(LIGHT_TEXTURES)
fn light_pattern_wide(decal_index: u32, P: vec3<f32>, wide: f32) -> vec3<f32> {
    if decal_index == NO_LIGHT_PATTERN {
        return vec3<f32>(1.0);
    }
    let entry = &view_bindings::clustered_decals.decals[decal_index];
    if ((*entry).tag & 0x80000000u) != 0u {
        return projected_light(
            (*entry).base_color_texture_index,
            (*entry).tag & 0x7FFFFFFFu,
            P,
            wide,
            view_bindings::globals.time,
        );
    }
    let rows = transpose((*entry).local_from_world);
    let whole = vec4<f32>(P, 1.0);
    let depth = dot(rows[2], whole);
    if depth <= 0.0 {
        // Behind a spot light, where nothing of it arrives.
        return vec3<f32>(1.0);
    }
    let place = vec2<f32>(dot(rows[0], whole), dot(rows[1], whole)) / depth + 0.5;
    let size = vec2<f32>((*entry).world_position.z, (*entry).bounding_sphere_radius);
    let texels = wide * length(rows[0].xyz) / depth * size.x;
    let level = log2(max(texels, 1.0));
    let image = (*entry).base_color_texture_index;
    let sway = (*entry).world_position.y;
    let moved = rows[3];
    var arriving = vec3<f32>(1.0);
    if ((*entry).tag & 2u) != 0u {
        arriving = light_pattern_net(image, place, moved, sway, level);
    } else {
        let repeats = ((*entry).tag & 1u) != 0u;
        arriving = light_pattern_slide(image, place, moved.xy, size, repeats, level);
    }
    return mix(vec3<f32>(1.0), arriving, (*entry).world_position.x);
}

// A picture. Without repetition there is no light beside it, and it stays where it is.
@if(LIGHT_TEXTURES)
fn light_pattern_slide(
    image: i32,
    place: vec2<f32>,
    moved: vec2<f32>,
    size: vec2<f32>,
    repeats: bool,
    level: f32,
) -> vec3<f32> {
    var at = place + moved;
    if !repeats {
        if any(place < vec2<f32>(0.0)) || any(place > vec2<f32>(1.0)) {
            return vec3<f32>(0.0);
        }
        // The other side of the picture must not shine in at its edge.
        let edge = min(0.5 * exp2(ceil(level)) / size, vec2<f32>(0.5));
        at = clamp(place, edge, 1.0 - edge);
    }
    return textureSampleLevel(
        view_bindings::clustered_decal_textures[image],
        view_bindings::clustered_decal_sampler,
        at,
        level,
    ).rgb;
}

// The net below water. It is laid out twice, turned, and slowly changes from one to
// the other across the ground, so that its repetition is not seen. The water also
// sways, which keeps the lines from moving as one.
@if(LIGHT_TEXTURES)
fn light_pattern_net(
    image: i32,
    place: vec2<f32>,
    moved: vec4<f32>,
    sway: f32,
    level: f32,
) -> vec3<f32> {
    let net = net_coordinates(place, moved, sway);
    let first = textureSampleLevel(
        view_bindings::clustered_decal_textures[image],
        view_bindings::clustered_decal_sampler,
        net.first,
        level,
    ).r;
    let second = textureSampleLevel(
        view_bindings::clustered_decal_textures[image],
        view_bindings::clustered_decal_sampler,
        net.second,
        level + 0.23,
    ).r;
    return vec3<f32>(mix(first, second, net.blend));
}
