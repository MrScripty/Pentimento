// What water or air does to the light between a place and the camera. This is part of
// the pass over opaque objects, and it is added to the engine's shader of materials for
// transparent ones. `view_bindings` and `lighting` name the same modules in both.

const MEDIUM_TAG: u32 = 4u;
// Brightness in cd/m² of the colour white, as in panoramas.
const MEDIUM_WHITE: f32 = 10000.0;

struct Medium {
    // Share of light that is lost on a metre, for each colour.
    extinction: vec3<f32>,
    // Where it begins, and the metres over which it becomes as dense as it is.
    start: f32,
    // Colour of the light that is scattered in, or what remains of the surroundings.
    color: vec3<f32>,
    soft: f32,
    scattering: f32,
    // Asymmetry of the scattering of lights, from zero to one.
    glow: f32,
    // Brightness of a colour that stands for itself. With zero the surroundings light it.
    own: f32,
    shafts: f32,
};

// Metres of the full medium on the way to a place.
fn medium_path(medium: Medium, away: f32) -> f32 {
    let inside = max(away - medium.start, 0.0);
    return inside * inside / (inside + medium.soft);
}

// What is left of light from this far.
fn medium_left(medium: Medium, away: f32) -> vec3<f32> {
    return exp(-medium.extinction * medium_path(medium, away));
}

// Part of a light that turns toward the camera, for each steradian.
fn medium_phase(medium: Medium, toward_light: f32) -> f32 {
    let g = medium.glow;
    let below = 1.0 + g * g - 2.0 * g * toward_light;
    return 0.0795775 * (1.0 - g * g) / (below * sqrt(below));
}

// Light from all around that endless water or air shows in a direction.
fn medium_ambient(medium: Medium, way: vec3<f32>) -> vec3<f32> {
    let exposure = view_bindings::view.exposure;
    if medium.own > 0.0 {
        return medium.color * medium.own * MEDIUM_WHITE * exposure;
    }
    return medium.color * medium_around(way) * exposure;
}

// The surroundings in this direction, blurred as a rough surface shows them.
@if(ENVIRONMENT_MAP)
fn medium_around(way: vec3<f32>) -> vec3<f32> {
    let index = view_bindings::light_probes.view_cubemap_index;
    if index < 0 {
        return vec3<f32>(0.0);
    }
    let turn = view_bindings::light_probes.view_rotation;
    var at = way + 2.0 * cross(turn.xyz, cross(turn.xyz, way) + turn.w * way);
    at.z = -at.z;
    @if(MULTIPLE_LIGHT_PROBES_IN_ARRAY)
    let levels = textureNumLevels(view_bindings::specular_environment_maps[index]);
    @if(!MULTIPLE_LIGHT_PROBES_IN_ARRAY)
    let levels = textureNumLevels(view_bindings::specular_environment_map);
    let level = 0.7 * f32(levels - 1u);
    @if(MULTIPLE_LIGHT_PROBES_IN_ARRAY)
    let around = textureSampleLevel(
        view_bindings::specular_environment_maps[index],
        view_bindings::environment_map_sampler,
        at,
        level,
    ).rgb;
    @if(!MULTIPLE_LIGHT_PROBES_IN_ARRAY)
    let around = textureSampleLevel(
        view_bindings::specular_environment_map,
        view_bindings::environment_map_sampler,
        at,
        level,
    ).rgb;
    return around * view_bindings::light_probes.intensity_for_view;
}

@if(!ENVIRONMENT_MAP)
fn medium_around(way: vec3<f32>) -> vec3<f32> {
    return vec3<f32>(0.0);
}

// Light of all directional lights that turns toward the camera, as if nothing stood in
// its way.
fn medium_suns(medium: Medium, P: vec3<f32>, way: vec3<f32>) -> vec3<f32> {
    var sum = vec3<f32>(0.0);
    for (var i = 0u; i < view_bindings::lights.n_directional_lights; i += 1u) {
        let toward = view_bindings::lights.directional_lights[i].direction_to_light;
        sum += lighting::sunlight(i, P) * medium_phase(medium, dot(toward, way));
    }
    return sum * medium.color * view_bindings::view.exposure;
}

// Light that the medium adds before a place, without shadows in it.
fn medium_added(medium: Medium, way: vec3<f32>, away: f32) -> vec3<f32> {
    let eye = view_bindings::view.world_position;
    let light = medium_ambient(medium, way) + medium_suns(medium, eye, way);
    return light * medium.scattering * (1.0 - medium_left(medium, away));
}
