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

// Width of a pixel on a surface. One that is seen from the side is longer than wide,
// and this lies between the two.
@if(LIGHT_TEXTURES)
fn light_pattern_pixel(P: vec3<f32>, N: vec3<f32>) -> f32 {
    let toward = view_bindings::view.world_position.xyz - P;
    let away = max(length(toward), 1.0e-6);
    let facing = max(abs(dot(N, toward)) / away, 0.05);
    let parallel = view_bindings::view.clip_from_view[3][3] == 1.0;
    let high = abs(view_bindings::view.clip_from_view[1][1]) * view_bindings::view.viewport.w;
    return 2.0 * select(away, 1.0, parallel) / (high * sqrt(facing));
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
    let turn = 2.0 * PI;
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
    let first = textureSampleLevel(
        view_bindings::clustered_decal_textures[image],
        view_bindings::clustered_decal_sampler,
        bent + moved.xy,
        level,
    ).r;
    let second = textureSampleLevel(
        view_bindings::clustered_decal_textures[image],
        view_bindings::clustered_decal_sampler,
        other + moved.zw,
        level + 0.23,
    ).r;
    return vec3<f32>(mix(first, second, smoothstep(-0.12, 0.12, layer)));
}
