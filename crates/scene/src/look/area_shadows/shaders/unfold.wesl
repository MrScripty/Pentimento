//! Turns depth cubes drawn from points on an area light into maps of the half space
//! that the light shines at.
//!
//! A map is a square. Its middle looks along the way the light shines and its edge
//! along the light's own plane. Texels hold metres to the first surface. Four maps
//! share the channels of one layer.

/// Farther than anything, and still a number of 16 bits.
const NOTHING: f32 = 60000.0;

struct Draw {
    /// The light's right, its up and the way it shines, in the world.
    world_from_light: mat3x3<f32>,
    /// Turns the world to what each side of a cube looks at.
    side_from_world: array<mat3x3<f32>, 6>,
    /// First layer of the depth cube of each map.
    cubes: vec4<u32>,
    /// One bit for each side of a cube that was drawn. The others see nothing.
    sides: vec4<u32>,
    near: f32,
}

@group(0) @binding(0) var<uniform> draw: Draw;
@group(0) @binding(1) var depths: texture_depth_2d_array;
@group(0) @binding(2) var before: texture_2d<f32>;
@group(0) @binding(3) var after: texture_storage_2d<rgba16float, write>;

fn side_of(direction: vec3<f32>) -> u32 {
    let a = abs(direction);
    if (a.x >= a.y && a.x >= a.z) {
        return select(1u, 0u, direction.x > 0.0);
    }
    if (a.y >= a.z) {
        return select(3u, 2u, direction.y > 0.0);
    }
    return select(5u, 4u, direction.z < 0.0);
}

/// Metres to the first surface in a direction of the world.
fn first_surface(map: u32, direction: vec3<f32>) -> f32 {
    let side = side_of(direction);
    if ((draw.sides[map] & (1u << side)) == 0u) {
        return NOTHING;
    }
    let layer = draw.cubes[map] + side;
    let seen = draw.side_from_world[side] * direction;
    let size = f32(textureDimensions(depths).x);
    let place = (seen.xy / -seen.z * vec2(0.5, -0.5) + 0.5) * size - 0.5;
    let corner = clamp(floor(place), vec2(0.0), vec2(size - 2.0));
    let part = place - corner;
    let at = vec2<u32>(corner);
    let a = textureLoad(depths, at, layer, 0);
    let b = textureLoad(depths, at + vec2(1u, 0u), layer, 0);
    let c = textureLoad(depths, at + vec2(0u, 1u), layer, 0);
    let d = textureLoad(depths, at + vec2(1u, 1u), layer, 0);
    let least = min(min(a, b), min(c, d));
    let most = max(max(a, b), max(c, d));
    // This depth is linear over a plane, so blending finds the plane exactly.
    // Across an edge there is nothing between the surfaces.
    var depth = mix(mix(a, b, part.x), mix(c, d, part.x), part.y);
    if (most > least * 1.1) {
        depth = select(select(a, b, part.x > 0.5), select(c, d, part.x > 0.5), part.y > 0.5);
    }
    if (depth <= 0.0) {
        return NOTHING;
    }
    return min(draw.near / (depth * -seen.z), NOTHING);
}

@compute @workgroup_size(8, 8)
fn unfold(@builtin(global_invocation_id) id: vec3<u32>) {
    let size = textureDimensions(after);
    if (any(id.xy >= size)) {
        return;
    }
    let edge = (vec2<f32>(id.xy) + 0.5) / vec2<f32>(size) * 2.0 - 1.0;
    let p = vec2(edge.x + edge.y, edge.x - edge.y) * 0.5;
    let direction = normalize(draw.world_from_light * vec3(p, 1.0 - abs(p.x) - abs(p.y)));
    textureStore(after, id.xy, vec4(
        first_surface(0u, direction),
        first_surface(1u, direction),
        first_surface(2u, direction),
        first_surface(3u, direction),
    ));
}

/// Halve the size and keep the nearest. Each texel also knows of its neighbours, so
/// one texel answers for everything around any point in it.
@compute @workgroup_size(8, 8)
fn shrink(@builtin(global_invocation_id) id: vec3<u32>) {
    let size = textureDimensions(after);
    if (any(id.xy >= size)) {
        return;
    }
    let last = vec2<i32>(textureDimensions(before)) - 1;
    var nearest = vec4(NOTHING);
    for (var y = -1; y <= 2; y++) {
        for (var x = -1; x <= 2; x++) {
            let at = clamp(vec2<i32>(id.xy) * 2 + vec2(x, y), vec2(0), last);
            nearest = min(nearest, textureLoad(before, at, 0));
        }
    }
    textureStore(after, id.xy, nearest);
}

/// Take over the engine's tables for the look of area lights.
@compute @workgroup_size(8, 8)
fn copy_table(@builtin(global_invocation_id) id: vec3<u32>) {
    if (all(id.xy < textureDimensions(before))) {
        textureStore(after, id.xy, textureLoad(before, id.xy, 0));
    }
}
