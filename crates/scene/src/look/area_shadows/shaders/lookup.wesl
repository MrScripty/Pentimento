
// Shadows of area lights for all materials, added by Pentimento after `rays.wesl`.
//
// The texture of the engine's tables has further layers here. Each holds what four
// points of a light see, as metres to the first surface, on a square that covers the
// half space in front of the light. Further layers hold how much light arrives at what
// the first four points see. A row of the first layer says for each light where its
// maps begin, how many points it has, and where its arriving light is.

/// Row of the first layer with the entries of the lights.
const AREA_SHADOW_ROW: u32 = 128u;

fn area_facing(position: vec3<f32>, normal: vec3<f32>) -> vec3<f32> {
    let face = cross(dpdx(position), dpdy(position));
    let size = length(face);
    if (size < 1.0e-20) {
        return normal;
    }
    return select(face, -face, dot(face, normal) < 0.0) / size;
}

/// Arriving light that is known because a point of the light sees this place. It is
/// below 0 if none does, or if a shadow is too sharp there for what is known.
fn area_known(scene: AreaScene, first: u32, layer: u32, corner: vec2<u32>) -> f32 {
    let size = f32(textureDimensions(AREA_MAPS).x);
    let last = vec2<i32>(i32(size) / 2 - 1);
    for (var i = 0u; i < 4u; i++) {
        let at = area_seen_from(scene, area_own(i, scene.sides));
        let direction = at.place / at.distance;
        let facing = min(-dot(direction, scene.face), -dot(direction, scene.bent));
        if (facing < 0.1 || area_blocker(at, AreaPoint(first, i), at.place) > 0.0) {
            continue;
        }
        let place = (area_map_place(direction) * size - 0.5) * 0.5;
        let part = fract(place);
        let height = dot(at.place, scene.face);
        var sum = 0.0;
        var all = 0.0;
        var least = 1.0;
        var most = 0.0;
        for (var j = 0u; j < 4u; j++) {
            let beside = vec2(j & 1u, j >> 1u);
            let texel = vec2<u32>(clamp(vec2<i32>(place) + vec2<i32>(beside), vec2(0), last));
            // Leave out what belongs to another surface.
            let seen = textureLoad(AREA_MAPS, texel * 2u, first, 0)[i];
            let along = dot(area_map_direction(texel * 2u, size), scene.face);
            if (abs(seen - height / along) > 0.008 * at.distance) {
                continue;
            }
            let light = textureLoad(AREA_MAPS, corner + texel, layer, 0)[i];
            if (light < 0.0) {
                continue;
            }
            let near = select(1.0 - part, part, beside == vec2(1u));
            let weight = near.x * near.y;
            sum += light * weight;
            all += weight;
            least = min(least, light);
            most = max(most, light);
        }
        if (all > 0.3) {
            return select(sum / all, -1.0, most - least > 0.2);
        }
    }
    return -1.0;
}

/// Part of the light of a rectangle that arrives at a surface.
fn area_light_arriving(
    light: ptr<function, mesh_view_types::RectLight>,
    light_id: u32,
    position: vec3<f32>,
    face: vec3<f32>,
    bent: vec3<f32>,
    normal: vec3<f32>,
    pixel: vec2<f32>,
) -> f32 {
    if (textureNumLayers(AREA_MAPS) <= 2u || light_id >= textureDimensions(AREA_MAPS).x) {
        return 1.0;
    }
    let entry = vec4<u32>(textureLoad(AREA_MAPS, vec2(light_id, AREA_SHADOW_ROW), 0, 0));
    if (entry.y == 0u) {
        return 1.0;
    }
    let to_light = transpose(mat3x3(
        (*light).right, (*light).up, cross((*light).up, (*light).right)
    ));
    let scene = AreaScene(
        to_light * (position - (*light).position),
        to_light * face,
        to_light * bent,
        to_light * normal,
        vec2((*light).width, (*light).height),
        0.0,
    );
    if (scene.place.z <= 0.0) {
        return 1.0;
    }
    let quarter = textureDimensions(AREA_MAPS).x / 2u;
    let corner = vec2(entry.w & 1u, entry.w >> 1u) * quarter;
    let known = area_known(scene, entry.x, entry.z, corner);
    if (known >= 0.0) {
        return known;
    }
    let noise = vec2(
        utils::interleaved_gradient_noise(pixel, 0u),
        utils::interleaved_gradient_noise(pixel.yx, 23u),
    );
    if (entry.y > 4u) {
        // The inside of a shadow needs no more than this.
        if (area_by_rays(scene, entry.x, 4u, 8u, 1u, noise) == 0.0) {
            return 0.0;
        }
    }
    return area_by_rays(scene, entry.x, entry.y, clamp(48u / entry.y, 3u, 8u), 1u, noise);
}
