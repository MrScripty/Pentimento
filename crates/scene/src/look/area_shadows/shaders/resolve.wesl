
// How much of a light arrives at what its first four points see. This is found out once
// after a change, and not in each frame for each pixel. `rays.wesl` stands before this.

struct Resolve {
    sides: vec2<f32>,
    points: u32,
    rays: u32,
    /// Points whose view is looked at. The places that others see are unknown.
    views: u32,
    /// Texels to the left and above of this light's part of the layer.
    corner: vec2<u32>,
}

@group(0) @binding(0) var<uniform> resolve: Resolve;
@group(0) @binding(1) var maps: texture_2d_array<f32>;
@group(0) @binding(2) var after: texture_storage_2d<rgba16float, write>;

fn near_distance(texel: vec2<u32>, x: i32, y: i32, point: u32, size: u32) -> f32 {
    let near = clamp(vec2<i32>(texel) + vec2(x, y), vec2(0), vec2(i32(size) - 1));
    return textureLoad(maps, near, 0, 0)[point];
}

/// The way that a surface faces, from distances around it. It is the plane that fits
/// best, because distances of 16 bits are too coarse for neighbours alone.
fn facing(texel: vec2<u32>, point: u32, size: u32) -> vec3<f32> {
    let middle = textureLoad(maps, texel, 0, 0)[point];
    let forward = area_map_direction(texel, f32(size));
    // How the distance changes per texel, on that side where it changes less.
    let left = middle - near_distance(texel, -1, 0, point, size);
    let right = near_distance(texel, 1, 0, point, size) - middle;
    let above = middle - near_distance(texel, 0, -1, point, size);
    let below = near_distance(texel, 0, 1, point, size) - middle;
    let slope = vec2(
        select(left, right, abs(right) < abs(left)),
        select(above, below, abs(below) < abs(above)),
    );
    // One over the distance to a plane changes evenly from texel to texel, if places are
    // taken where directions meet a plane across the way there.
    let across = normalize(cross(forward, select(vec3(1.0, 0.0, 0.0), vec3(0.0, 1.0, 0.0), abs(forward.x) > 0.7)));
    let along = cross(forward, across);
    var count = 0.0;
    var places = vec2(0.0);
    var squares = vec3(0.0);
    var heights = vec3(0.0);
    for (var y = -2; y <= 2; y++) {
        for (var x = -2; x <= 2; x++) {
            let seen = near_distance(texel, x, y, point, size);
            let expected = middle + dot(slope, vec2(f32(x), f32(y)));
            if (abs(seen - expected) > 0.01 * middle) {
                continue;
            }
            let near = vec2<u32>(clamp(vec2<i32>(texel) + vec2(x, y), vec2(0), vec2(i32(size) - 1)));
            let direction = area_map_direction(near, f32(size));
            let depth = dot(direction, forward);
            let place = vec2(dot(direction, across), dot(direction, along)) / depth * f32(size);
            let height = middle / (seen * depth) - 1.0;
            count += 1.0;
            places += place;
            squares += vec3(place * place, place.x * place.y);
            heights += height * vec3(place, 1.0);
        }
    }
    places /= count;
    squares = squares / count - vec3(places * places, places.x * places.y);
    heights = heights / count - vec3(places * heights.z / count, 0.0);
    let whole = squares.x * squares.y - squares.z * squares.z;
    if (whole < 0.01) {
        return -forward;
    }
    let rise = vec2(
        heights.x * squares.y - heights.y * squares.z,
        heights.y * squares.x - heights.x * squares.z,
    ) / whole * f32(size);
    return -normalize(forward + across * rise.x + along * rise.y);
}

@compute @workgroup_size(8, 8)
fn resolve_light(@builtin(global_invocation_id) id: vec3<u32>) {
    let size = textureDimensions(maps).x;
    let texel = id.xy * 2u;
    let noise = fract(vec2(0.7548777, 0.5698403) * f32(id.x) + vec2(0.5698403, 0.3247180) * f32(id.y));
    // Less is enough for what is only seen until the next frame.
    let tries = select(3u, 1u, resolve.views < 4u);
    var arriving = vec4(1.0);
    for (var i = 0u; i < 4u; i++) {
        if (i >= resolve.views) {
            arriving[i] = -1.0;
            continue;
        }
        let seen = textureLoad(maps, texel, 0, 0)[i];
        if (seen > 50000.0) {
            continue;
        }
        let face = facing(texel, i, size);
        let place = area_map_direction(texel, f32(size)) * seen
            + vec3(area_own(i, resolve.sides), 0.0);
        let scene = AreaScene(place, face, face, face, resolve.sides, 0.005);
        arriving[i] = area_by_rays(scene, 0u, resolve.points, resolve.rays, tries, noise);
    }
    textureStore(after, resolve.corner + id.xy, arriving);
}
