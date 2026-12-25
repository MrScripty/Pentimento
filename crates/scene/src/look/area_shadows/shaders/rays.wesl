// How much light of a rectangle arrives at a surface, by looking along rays into maps
// of what points of the light see. This text becomes part of the engine's shaders and
// of `resolve.wesl`; `AREA_MAPS` stands for the texture there.

/// What is lit, in metres along the light's right, its up and the way it shines, from
/// one point of the light.
struct AreaReceiver {
    place: vec3<f32>,
    distance: f32,
    /// The flat face that is drawn, and the direction that it is shaded with.
    face: vec3<f32>,
    bent: vec3<f32>,
}

/// A point of a light, and where it finds what it sees.
struct AreaPoint {
    layer: u32,
    channel: u32,
}

fn area_map_place(direction: vec3<f32>) -> vec2<f32> {
    let p = direction.xy / (abs(direction.x) + abs(direction.y) + direction.z);
    return vec2(p.x + p.y, p.x - p.y) * 0.5 + 0.5;
}

fn area_map_direction(texel: vec2<u32>, size: f32) -> vec3<f32> {
    let edge = (vec2<f32>(texel) + 0.5) / size * 2.0 - 1.0;
    let p = vec2(edge.x + edge.y, edge.x - edge.y) * 0.5;
    return normalize(vec3(p, 1.0 - abs(p.x) - abs(p.y)));
}

/// Metres to the receiver's surface in a direction, less what the map cannot tell.
fn area_surface(at: AreaReceiver, direction: vec3<f32>, size: f32) -> f32 {
    var distance = at.distance;
    var steepest = 1.0;
    for (var i = 0; i < 2; i++) {
        let normal = select(at.face, at.bent, i == 1);
        let along = dot(direction, normal);
        let height = dot(at.place, normal);
        if (along * height > 0.0) {
            distance = min(distance, height / along);
        }
        steepest = min(steepest, abs(along));
    }
    let slope = sqrt(1.0 - steepest * steepest) / max(steepest, 0.1);
    return distance * (1.0 - 0.0015 - 0.8 / size * slope);
}

/// How far up the way to the light a surface in this direction is, from 0 at the
/// receiver to 1 at the light. It is 0 if nothing is in the way. The way ends where it is
/// certain that a surface nearer to the light is not the receiver's own.
fn area_blocker(at: AreaReceiver, point: AreaPoint, way: vec3<f32>) -> f32 {
    let reach = length(way);
    let direction = way / reach;
    let size = textureDimensions(AREA_MAPS).x;
    let place = area_map_place(direction) * f32(size);
    let texel = min(vec2<u32>(place), vec2(size - 1u));
    let seen = textureLoad(AREA_MAPS, texel, point.layer, 0)[point.channel];
    let middle = area_map_direction(texel, f32(size));
    // The plane of a surface that is almost in line with the light tells nothing.
    if (seen >= max(area_surface(at, middle, f32(size)), 0.97 * reach)) {
        return 0.0;
    }
    return clamp(1.0 - seen * middle.z / at.place.z, 0.001, 0.95);
}

/// How far up anything may be that is in the way of light from within `spread` metres
/// around the point. It is 0 if all of that light arrives.
fn area_highest(at: AreaReceiver, point: AreaPoint, spread: f32) -> f32 {
    let size = textureDimensions(AREA_MAPS).x;
    let direction = at.place / at.distance;
    let place = area_map_place(direction);
    let facing = min(abs(dot(direction, at.face)), abs(dot(direction, at.bent)));
    let aside = sqrt(1.0 - facing * facing);
    let outward = sqrt(1.0 - direction.z * direction.z);
    let coarsest = firstLeadingBit(size) - 1u;
    var highest = 0.75;
    var level = coarsest + 1u;
    for (var i = 0; i < 6; i++) {
        // Texels that light passes beside this point's own way at that height.
        let beside = spread * highest / (1.0 - highest) / at.distance * f32(size) * 0.75;
        if (beside < 1.0) {
            // All of it passes where the point itself looks.
            return area_blocker(at, point, at.place);
        }
        let next = clamp(u32(ceil(log2(beside + 1.0))), 1u, coarsest);
        if (next >= level) {
            break;
        }
        level = next;
        let edge = size >> level;
        let texel = min(vec2<u32>(place * f32(edge)), vec2(edge - 1u));
        let seen = textureLoad(
            AREA_MAPS, texel, point.layer, level
        )[point.channel];
        // The receiver's own surface comes nearer to the light within that texel, and
        // hides what is behind that distance from this test.
        let angle = min(4.5 * f32(1u << level) / f32(size), 1.5);
        var nearest = at.distance * facing;
        if (aside * cos(angle) > facing * sin(angle)) {
            nearest /= facing * cos(angle) + aside * sin(angle);
        }
        let known = min(seen, nearest * 0.998)
            * max(direction.z * cos(angle) - outward * sin(angle), 0.0);
        highest = min(highest, 1.0 - known / at.place.z);
    }
    return highest;
}

/// Point of a net of 64, in 64ths of the light's sides. Any split of the light into as
/// many equal boxes as points are used has one point in each box.
fn area_net(index: u32) -> vec2<u32> {
    var other = index;
    other ^= (other >> 1u) & 0x55u;
    other ^= (other >> 2u) & 0x33u;
    other ^= (other >> 4u) & 0x0fu;
    return (vec2(reverseBits(index), reverseBits(other)) >> vec2(26u)) ^ vec2(8u);
}

/// A surface below a light, as the light's axes see it, from the light's middle.
struct AreaScene {
    place: vec3<f32>,
    face: vec3<f32>,
    bent: vec3<f32>,
    /// The normal that light is counted with.
    shaded: vec3<f32>,
    sides: vec2<f32>,
    /// Lowest height that something in the way of light has, from 0 here to 1 there.
    least: f32,
}

fn area_seen_from(scene: AreaScene, own: vec2<f32>) -> AreaReceiver {
    let place = scene.place - vec3(own, 0.0);
    return AreaReceiver(place, length(place), scene.face, scene.bent);
}

/// The place of a point on a light.
fn area_own(index: u32, sides: vec2<f32>) -> vec2<f32> {
    return ((vec2<f32>(area_net(index)) + 0.5) / 64.0 - 0.5) * sides;
}

/// Whether a ray from beside the point is stopped. It passes each height at another
/// place than the point's own ray, so begin at a height and go to that of the surface
/// met there, until a surface reaches up to the ray. The result is the height of that
/// surface, or 0 for a free ray. It is -1 if one view cannot tell whether there is a gap.
fn area_ray(
    at: AreaReceiver, point: AreaPoint, aside: vec3<f32>, begin: f32, least: f32
) -> f32 {
    var up = begin;
    // A height where the ray is below a surface, and one where it is above.
    var below = -1.0;
    var above = 2.0;
    for (var i = 0; i < 4; i++) {
        let met = area_blocker(at, point, at.place * (1.0 - up) + aside * up);
        if (met > 0.9 * up && met < 1.1 * up + 0.01) {
            return select(0.0, met, met > least);
        }
        if (met > up) {
            below = up;
        } else {
            above = up;
        }
        if (below >= 0.0 && above <= 1.0) {
            // It meets the surface in between, or passes behind something thin.
            up = 0.5 * (below + above);
        } else if (met <= least) {
            return 0.0;
        } else {
            up = met;
        }
    }
    return select(0.0, -1.0, below >= 0.0 && above <= 1.0);
}

/// Part of the light that arrives. The first `points` of the light are used, whose maps
/// begin at the layer `first`, with some rays for each. A ray that seems free is looked
/// at from as many other heights as there are `tries`.
fn area_by_rays(
    scene: AreaScene, first: u32, points: u32, rays: u32, tries: u32, noise: vec2<f32>
) -> f32 {
    // Boxes as square as possible, one for each point.
    let bits = firstTrailingBit(points);
    let across = u32(clamp(
        round((f32(bits) + log2(scene.sides.x / scene.sides.y)) * 0.5), 0.0, f32(bits)
    ));
    let boxes = vec2(across, bits - across);
    let part = scene.sides / vec2<f32>(vec2(1u) << boxes);
    var arriving = 0.0;
    var most = 0.0;
    // Light on rays that cannot be judged, and that of points which see this place.
    var unclear = 0.0;
    var direct = 0.0;
    for (var i = 0u; i < points; i++) {
        let own = area_own(i, scene.sides);
        let at = area_seen_from(scene, own);
        let direction = at.place / at.distance;
        // What this part of the light would give without anything in between.
        let weight = max(-dot(direction, scene.shaded), 0.0) * direction.z
            / (at.distance * at.distance);
        if (weight <= 0.0) {
            continue;
        }
        most += weight;
        let point = AreaPoint(first + i / 4u, i % 4u);
        let corner = vec2<f32>(area_net(i) >> (vec2(6u) - boxes)) * part - 0.5 * scene.sides;
        let spread = length(max(own - corner, corner + part - own));
        let highest = area_highest(at, point, spread);
        if (highest == 0.0) {
            arriving += weight;
            direct += weight;
            continue;
        }
        // Begin at what hides the point itself, and then at what hid the last ray.
        var known = area_blocker(at, point, at.place);
        direct += select(weight, 0.0, known > 0.0);
        var free = 0u;
        var open = 0u;
        for (var j = 0u; j < rays; j++) {
            let within = fract(noise + vec2(0.7548777, 0.5698403) * f32(i * rays + j));
            let aside = vec3(corner + within * part - own, 0.0);
            var met = 0.0;
            if (known > 0.0) {
                met = area_ray(at, point, aside, known, scene.least);
            }
            // Something else may be in the way at another height.
            var doubt = met < 0.0;
            for (var k = 0u; k < tries && met <= 0.0; k++) {
                let part_of = (f32(k) + fract(noise.x + 0.618034 * f32(j))) / f32(tries);
                met = area_ray(at, point, aside, highest * part_of * part_of, scene.least);
                doubt |= met < 0.0;
            }
            free += u32(met <= 0.0 && !doubt);
            open += u32(met <= 0.0 && doubt);
            known = select(known, met, met > 0.0);
        }
        arriving += weight * f32(free) / f32(rays);
        unclear += weight * f32(open) / f32(rays);
    }
    // Mostly they pass behind something thin and are free. But where hardly any point sees
    // this place it is rather in a closed room.
    arriving += unclear * min(2.0 * direct * f32(points) / max(most, 1.0e-30), 1.0);
    return select(arriving / max(most, 1.0e-30), 1.0, most <= 0.0);
}
