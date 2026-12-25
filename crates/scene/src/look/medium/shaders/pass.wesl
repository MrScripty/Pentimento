// Draws water or air between the camera and opaque objects, from their depth.
//
// `march` gathers the light of lamps on the way at half the size, `soften` takes out its
// grain, `dim` takes light away from what is seen and `scatter` adds the light. The last
// two work on every sample of a pixel, so that smoothed edges keep the depth of both of
// their sides.

import bevy_pbr::render::{
    clustered_forward as clustering,
    mesh_view_bindings as view_bindings,
    mesh_view_types,
    pbr_lighting as lighting,
    shadows,
};

const STEPS: u32 = 16u;
// Beyond this many times the mean free path nothing is seen.
const DEEPEST: f32 = 5.0;
const FARTHEST: f32 = 1.0e6;

struct Water {
    medium: Medium,
    // How far particles have drifted, as a share of the box of each shell.
    drifted: array<vec4<f32>, 3>,
    // Share of the present round of swaying, radius in metres, and the lens: scale of
    // the blur, distance in focus.
    swayed: f32,
    radius: f32,
    lens_scale: f32,
    lens_focus: f32,
    lens_length: f32,
    lens_most: f32,
    pad_a: f32,
    pad_b: f32,
};

@group(2) @binding(0) var<uniform> water: Water;
@if(MULTISAMPLED)
@group(2) @binding(1) var depths: texture_depth_multisampled_2d;
@if(!MULTISAMPLED)
@group(2) @binding(1) var depths: texture_depth_2d;
@if(SHAFTS)
@group(2) @binding(2) var gathered: texture_2d<f32>;

struct Ray {
    way: vec3<f32>,
    // Metres to what is seen, or FARTHEST if nothing is there.
    away: f32,
};

// The ray through a place on the screen up to a depth.
fn ray_to(at: vec2<f32>, depth: f32) -> Ray {
    let viewport = view_bindings::view.viewport;
    let share = (at - viewport.xy) / viewport.zw;
    let ndc = vec2<f32>(share.x * 2.0 - 1.0, 1.0 - share.y * 2.0);
    let near = view_bindings::view.view_from_clip * vec4<f32>(ndc, 1.0, 1.0);
    let way = view_bindings::view.world_from_view * vec4<f32>(normalize(near.xyz / near.w), 0.0);
    var away = FARTHEST;
    if depth > 0.0 {
        let hit = view_bindings::view.view_from_clip * vec4<f32>(ndc, depth, 1.0);
        away = min(length(hit.xyz / hit.w), FARTHEST);
    }
    return Ray(way.xyz, away);
}

fn depth_at(texel: vec2<i32>, sample: i32) -> f32 {
    @if(MULTISAMPLED)
    return textureLoad(depths, texel, sample);
    @if(!MULTISAMPLED)
    return textureLoad(depths, texel, 0);
}

fn mean_extinction() -> f32 {
    return dot(water.medium.extinction, vec3<f32>(1.0 / 3.0));
}

// The distance after so many metres of the full medium.
fn after_path(path: f32) -> f32 {
    return water.medium.start + 0.5 * (path + sqrt(path * path + 4.0 * path * water.medium.soft));
}

// The distance up to which light is gathered before something this far away.
fn gathered_to(away: f32) -> f32 {
    return min(away, after_path(DEEPEST / mean_extinction()));
}

// The part of a directional light that arrives in the medium.
fn sun_arriving(index: u32, P: vec3<f32>, view_z: f32, at: vec2<f32>, wide: f32) -> vec3<f32> {
    let light = &view_bindings::lights.directional_lights[index];
    var arriving = vec3<f32>(1.0);
    if ((*light).flags & mesh_view_types::DIRECTIONAL_LIGHT_FLAGS_SHADOWS_ENABLED_BIT) != 0u {
        arriving *= shadows::fetch_directional_shadow(
            index, vec4<f32>(P, 1.0), vec3<f32>(0.0), view_z, at);
    }
    @if(LIGHT_TEXTURES) {
        arriving *= lighting::light_pattern_wide((*light).decal_index, P, wide);
    }
    return arriving;
}

// Light of a point or spot light that turns toward the camera at a place.
fn lamp(index: u32, P: vec3<f32>, way: vec3<f32>, at: vec2<f32>, wide: f32) -> vec3<f32> {
    let light = &view_bindings::clustered_lights.data[index];
    let color = (*light).color_inverse_square_range;
    if all(color.rgb == vec3<f32>(0.0)) {
        return vec3<f32>(0.0);
    }
    let toward = (*light).position_radius.xyz - P;
    let squared = dot(toward, toward);
    let L = toward / sqrt(max(squared, 1.0e-8));
    // Close to a lamp the few steps would show as dots.
    var share = vec3<f32>(lighting::getDistanceAttenuation(max(squared, 0.01), color.w));
    let shadowed = ((*light).flags & mesh_view_types::POINT_LIGHT_FLAGS_SHADOWS_ENABLED_BIT) != 0u;
    let place = vec4<f32>(P, 1.0);
    if ((*light).flags & mesh_view_types::POINT_LIGHT_FLAGS_SPOT_LIGHT_BIT) != 0u {
        let data = (*light).light_custom_data;
        var axis = vec3<f32>(data.x, 0.0, data.y);
        axis.y = sqrt(max(0.0, 1.0 - axis.x * axis.x - axis.z * axis.z));
        if ((*light).flags & mesh_view_types::POINT_LIGHT_FLAGS_SPOT_LIGHT_Y_NEGATIVE) != 0u {
            axis.y = -axis.y;
        }
        let cone = saturate(dot(-axis, L) * data.z + data.w);
        share *= cone * cone;
        if shadowed && cone > 0.0 {
            share *= shadows::fetch_spot_shadow(
                index, place, vec3<f32>(0.0), (*light).shadow_map_near_z, at);
        }
        @if(LIGHT_TEXTURES) {
            share *= lighting::light_pattern_wide((*light).decal_index, P, wide);
        }
    } else if shadowed {
        share *= shadows::fetch_point_shadow(index, place, vec3<f32>(0.0), at);
    }
    return color.rgb * share * medium_phase(water.medium, dot(L, way));
}

// Light of all lamps that turns toward the camera at a place.
fn lamps(P: vec3<f32>, way: vec3<f32>, at: vec2<f32>, wide: f32) -> vec3<f32> {
    let view_z = (view_bindings::view.view_from_world * vec4<f32>(P, 1.0)).z;
    var sum = vec3<f32>(0.0);
    for (var i = 0u; i < view_bindings::lights.n_directional_lights; i += 1u) {
        let toward = view_bindings::lights.directional_lights[i].direction_to_light;
        let arriving = sun_arriving(i, P, view_z, at, wide);
        sum += lighting::sunlight(i, P) * medium_phase(water.medium, dot(toward, way))
            * mix(vec3<f32>(1.0), arriving, water.medium.shafts);
    }
    let cluster = clustering::view_fragment_cluster_index(at, view_z, false);
    let ranges = clustering::unpack_clusterable_object_index_ranges(cluster);
    for (var i = ranges.first_point_light_index_offset;
            i < ranges.first_rect_light_index_offset; i += 1u) {
        let index = clustering::get_clusterable_object_id(i);
        sum += lamp(index, P, way, at, wide) * water.medium.shafts;
    }
    return sum;
}

// Sixteen different parts of a step for four by four neighbours.
fn part_of_step(texel: vec2<u32>) -> f32 {
    let x = texel.x & 3u;
    let y = texel.y & 3u;
    let coarse = ((x & 1u) ^ (y & 1u)) * 2u + (y & 1u);
    let fine = (((x >> 1u) ^ (y >> 1u)) & 1u) * 2u + (y >> 1u);
    return (f32(coarse * 4u + fine) + 0.5) / 16.0;
}

// Steps are dense where light still comes through.
@fragment
fn march(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    let texel = vec2<i32>(position.xy);
    let last = vec2<i32>(textureDimensions(depths)) - 1;
    let pixel = min(texel * 2, last);
    let at = vec2<f32>(pixel) + 0.5;
    let ray = ray_to(at, depth_at(pixel, 0));
    let medium = water.medium;
    let end = gathered_to(ray.away);
    let mean = mean_extinction();
    let most = 1.0 - exp(-mean * medium_path(medium, end));
    let part = part_of_step(vec2<u32>(texel));
    var light = vec3<f32>(0.0);
    var before = 0.0;
    for (var i = 0u; i < STEPS; i += 1u) {
        let path = -log(1.0 - most * (f32(i) + part) / f32(STEPS)) / mean;
        let away = after_path(path);
        let P = view_bindings::view.world_position + ray.way * away;
        // Details finer than the steps would only be grain.
        let wide = 0.1 * (away - before);
        before = away;
        light += medium.extinction * exp((mean - medium.extinction) * path)
            * lamps(P, ray.way, at, wide);
    }
    light *= most / (mean * f32(STEPS)) * medium.scattering * medium.color
        * view_bindings::view.exposure;
    return vec4<f32>(min(light, vec3<f32>(60000.0)), min(end, 60000.0));
}

@if(SHAFTS)
fn texel_near(at: vec2<i32>) -> vec4<f32> {
    let last = vec2<i32>(textureDimensions(gathered)) - 1;
    return textureLoad(gathered, clamp(at, vec2<i32>(0), last), 0);
}

// How much two places are on the same thing.
fn alike(a: f32, b: f32) -> f32 {
    return max(1.0 - 8.0 * abs(a - b) / max(min(a, b), 1.0e-3), 0.0);
}

// Four by four neighbours hold every part of a step once.
@if(SHAFTS)
@fragment
fn soften(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    let texel = vec2<i32>(position.xy);
    let own = texel_near(texel);
    var sum = vec4<f32>(0.0);
    for (var y = -1; y <= 2; y += 1) {
        for (var x = -1; x <= 2; x += 1) {
            let other = texel_near(texel + vec2<i32>(x, y));
            sum += vec4<f32>(other.rgb, 1.0) * alike(own.a, other.a);
        }
    }
    return vec4<f32>(sum.rgb / sum.a, own.a);
}

// The gathered light at a pixel, from those neighbours that are as far away.
@if(SHAFTS)
fn gathered_at(at: vec2<f32>, away: f32) -> vec3<f32> {
    let place = (at - 0.5) * 0.5;
    let corner = floor(place);
    let part = place - corner;
    let wanted = min(gathered_to(away), 60000.0);
    var sum = vec4<f32>(0.0);
    var nearest = vec4<f32>(0.0, 0.0, 0.0, 1.0e9);
    for (var i = 0; i < 4; i += 1) {
        let step = vec2<i32>(i & 1, i >> 1u);
        let other = texel_near(vec2<i32>(corner) + step);
        let share = mix(1.0 - part, part, vec2<f32>(step));
        sum += vec4<f32>(other.rgb, 1.0) * share.x * share.y * alike(wanted, other.a);
        let off = abs(other.a - wanted);
        if off < nearest.a {
            nearest = vec4<f32>(other.rgb, off);
        }
    }
    if sum.a < 0.01 {
        return nearest.rgb;
    }
    return sum.rgb / sum.a;
}

struct Seen {
    @builtin(position) position: vec4<f32>,
    @if(MULTISAMPLED)
    @builtin(sample_index) sample: u32,
};

fn seen(in: Seen) -> Ray {
    var sample = 0;
    @if(MULTISAMPLED) {
        sample = i32(in.sample);
    }
    return ray_to(in.position.xy, depth_at(vec2<i32>(in.position.xy), sample));
}

// Multiplies what is there.
@fragment
fn dim(in: Seen) -> @location(0) vec4<f32> {
    return vec4<f32>(medium_left(water.medium, seen(in).away), 1.0);
}

// Is added to it.
@fragment
fn scatter(in: Seen) -> @location(0) vec4<f32> {
    let ray = seen(in);
    @if(SHAFTS) {
        let around = medium_ambient(water.medium, ray.way) * water.medium.scattering
            * (1.0 - medium_left(water.medium, ray.away));
        return vec4<f32>(around + gathered_at(in.position.xy, ray.away), 0.0);
    }
    @if(!SHAFTS) {
        return vec4<f32>(medium_added(water.medium, ray.way, ray.away), 0.0);
    }
}
