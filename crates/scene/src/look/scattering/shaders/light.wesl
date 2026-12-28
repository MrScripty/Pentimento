/// Less than this is left to ordinary light.
@if(RELIEF_MAPPING)
const LEAST_SCATTER: f32 = 0.0625;
/// Steps of the depth of a point, over 30 doublings from a millimetre on.
@if(RELIEF_MAPPING)
const DEPTH_STEPS: f32 = 1048575.0;
@if(RELIEF_MAPPING)
const DEPTH_DOUBLINGS: f32 = 30.0;
@if(RELIEF_MAPPING)
const NEAREST_DEPTH: f32 = 0.0009765625;

/// Metres before the camera.
@if(RELIEF_MAPPING)
fn depth_before(place: vec3<f32>) -> f32 {
    let from_world = view_bindings::view.view_from_world;
    let row = vec4<f32>(from_world[0].z, from_world[1].z, from_world[2].z, from_world[3].z);
    return -dot(row, vec4<f32>(place, 1.0));
}

/// Light that enters at a point, with the depth of the point and the object it is on, as
/// four half floats. Their bits hold 60 of our own: three times 9 for the light and 5
/// for its common exponent, 20 for the depth, 5 for the object and 3 for the share of the
/// surface that scatters.
@if(SCATTER_LIGHT)
fn packed_light(light: vec3<f32>, in: pbr_types::PbrInput) -> vec4<f32> {
    let bounded = clamp(light, vec3<f32>(0.0), vec3<f32>(32000.0));
    let peak = max(max(bounded.r, bounded.g), max(bounded.b, 0.00002));
    var exponent = floor(log2(peak)) + 1.0;
    if (floor(peak * exp2(9.0 - exponent) + 0.5) >= 512.0) {
        exponent += 1.0;
    }
    exponent = clamp(exponent, -16.0, 15.0);
    let parts = min(vec3<u32>(bounded * exp2(9.0 - exponent) + 0.5), vec3<u32>(511u));
    let first = parts.r | (parts.g << 9u) | (parts.b << 18u) | (u32(exponent + 16.0) << 27u);

    let doublings = log2(max(depth_before(in.world_position.xyz), NEAREST_DEPTH) / NEAREST_DEPTH);
    let depth = u32(saturate(doublings / DEPTH_DOUBLINGS) * DEPTH_STEPS + 0.5);
    let share = u32(saturate(in.scatter) * 7.0 + 0.5);
    let second = depth | (in.object << 20u) | (share << 25u);

    let bits = vec4<u32>(
        first & 0x7fffu,
        (first >> 15u) & 0x7fffu,
        (first >> 30u) | ((second & 0x1fffu) << 2u),
        second >> 13u,
    );
    // Neither zero, too small nor infinite, which a card may replace.
    let halves = ((bits & vec4<u32>(0x4000u)) << vec4<u32>(1u))
        | (vec4<u32>(0x0400u) + (bits & vec4<u32>(0x3fffu)));
    return vec4<f32>(
        unpack2x16float(halves.x | (halves.y << 16u)),
        unpack2x16float(halves.z | (halves.w << 16u)),
    );
}

@if(RELIEF_MAPPING && VIEW_TRANSMISSION_TEXTURE && !SCATTER_LIGHT)
struct Entered {
    light: vec3<f32>,
    depth: f32,
    /// None if nothing of this object is there.
    weight: f32,
}

@if(RELIEF_MAPPING && VIEW_TRANSMISSION_TEXTURE && !SCATTER_LIGHT)
fn entered_at(texel: vec2<i32>, object: u32) -> Entered {
    let texture = textureLoad(view_bindings::view_transmission_texture, texel, 0);
    let pairs = vec2<u32>(pack2x16float(texture.xy), pack2x16float(texture.zw));
    let halves = vec4<u32>(
        pairs.x & 0xffffu,
        pairs.x >> 16u,
        pairs.y & 0xffffu,
        pairs.y >> 16u,
    );
    var entered = Entered(vec3<f32>(0.0), 0.0, 0.0);
    if ((halves.x & 0x7fffu) < 0x0400u) {
        return entered;
    }
    let bits = ((halves & vec4<u32>(0x8000u)) >> vec4<u32>(1u))
        | ((halves & vec4<u32>(0x7fffu)) - vec4<u32>(0x0400u));
    let first = bits.x | (bits.y << 15u) | (bits.z << 30u);
    let second = (bits.z >> 2u) | (bits.w << 13u);
    if (((second >> 20u) & 31u) != object) {
        return entered;
    }
    let parts = vec3<f32>(
        f32(first & 511u),
        f32((first >> 9u) & 511u),
        f32((first >> 18u) & 511u),
    );
    entered.light = parts * exp2(f32(first >> 27u) - 25.0);
    let doublings = f32(second & 0xfffffu) / DEPTH_STEPS * DEPTH_DOUBLINGS;
    entered.depth = exp2(doublings) * NEAREST_DEPTH;
    entered.weight = max(f32((second >> 25u) & 7u), 0.5) / 7.0;
    return entered;
}

/// The screen copy is always at the origin. The width's low bits specify
/// the presence of front light, back light, scene color and horizontal
/// packing. See Layout in pass.rs. A missing plane is marked by (-1,-1).
@if(RELIEF_MAPPING && VIEW_TRANSMISSION_TEXTURE && !SCATTER_LIGHT)
fn light_offset(back: bool) -> vec2<i32> {
    let size = vec2<i32>(textureDimensions(view_bindings::view_transmission_texture));
    let near = size.x & 1;
    let far = (size.x >> 1) & 1;
    let screen = (size.x >> 2) & 1;
    let horizontal = (size.x & 8) != 0;
    if (select(near, far, back) == 0) { return vec2<i32>(-1); }
    let count = near + far + screen;
    let padded = size.x - (size.x & 15);
    let tile = select(vec2<i32>(padded, size.y / count), vec2<i32>(padded / count, size.y), horizontal);
    let view = view_bindings::view.viewport;
    if (any(tile < vec2<i32>(view.xy + view.zw))) { return vec2<i32>(-1); }
    let step = select(vec2<i32>(0, tile.y), vec2<i32>(tile.x, 0), horizontal);
    return step * (screen + select(0, near, back));
}

/// Depth of the opposing face measured along the refracted direction.
/// An open pane without a matching back face keeps its sheet thickness.
@if(RELIEF_MAPPING && VIEW_TRANSMISSION_TEXTURE && !SCATTER_LIGHT && STANDARD_MATERIAL_SPECULAR_TRANSMISSION)
fn glass_distance(in: pbr_types::PbrInput) -> f32 {
    let offset = light_offset(true);
    if (offset.x < 0) { return in.material.thickness; }
    let far = entered_at(vec2<i32>(in.frag_coord.xy) + offset, in.object);
    let gap = far.depth - depth_before(in.world_position.xyz);
    if (far.weight <= 0.0 || gap <= 0.0) { return in.material.thickness; }
    let into = refract(-in.V, in.N, 1.0 / max(in.material.ior, 1.0));
    let forward = -vec3<f32>(view_bindings::view.world_from_view[2].xyz);
    return gap / max(0.1, dot(into, forward));
}

/// Light that comes out at some distance from where it entered, for each color, without
/// what all of them have in common. After Christensen and Burley 2015, "Approximate
/// Reflectance Profiles for Efficient Subsurface Scattering".
@if(RELIEF_MAPPING && VIEW_TRANSMISSION_TEXTURE && !SCATTER_LIGHT)
fn coming_out(distance: f32, width: vec3<f32>) -> vec3<f32> {
    let falling = exp(-distance / (3.0 * width));
    return falling * (1.0 + falling * falling) / (width * distance);
}

/// The distance within which a share of the light comes out, for a width of 1. After
/// Golubev 2019, "Sampling Burley's Normalized Diffusion Profiles".
@if(RELIEF_MAPPING && VIEW_TRANSMISSION_TEXTURE && !SCATTER_LIGHT)
fn distance_of(share: f32) -> f32 {
    let left = 1.0 - share;
    let g = 1.0 + 4.0 * left * (2.0 * left + sqrt(1.0 + 4.0 * left * left));
    let root = pow(g, -1.0 / 3.0);
    return 3.0 * log((1.0 + g * root * root + root) / (4.0 * left));
}

/// Light that entered around a point, spread below the surface and comes out here. The
/// points around lie in the plane of the surface and count by how far what is seen there
/// really is, so that light neither jumps gaps nor passes thick parts. The last number
/// is zero where nothing is known, and ordinary light has to do.
@if(RELIEF_MAPPING && VIEW_TRANSMISSION_TEXTURE && !SCATTER_LIGHT)
fn light_from_below(in: pbr_types::PbrInput) -> vec4<f32> {
    let view = view_bindings::view;
    let here = in.world_position.xyz;
    let depth = depth_before(here);
    let scale = select(depth, 1.0, in.is_orthographic);
    let pixel = 2.0 * scale / (abs(view.clip_from_view[1][1]) * view.viewport.w);
    let farthest = max(in.reach.r, max(in.reach.g, in.reach.b));
    if (farthest < 0.5 * pixel) {
        return vec4<f32>(0.0);
    }
    // Four fifths of the light come out within the reach.
    let width = max(in.reach * 0.25, vec3<f32>(0.05 * pixel));

    let up = normalize(in.world_normal);
    let side = normalize(select(
        vec3<f32>(0.0, up.z, -up.y),
        vec3<f32>(-up.z, 0.0, up.x),
        abs(up.x) > abs(up.y),
    ));
    let other = cross(up, side);
    // A slanted surface is nearer or farther within the width of a pixel.
    let facing = max(abs(dot(up, in.V)), 0.1);
    let slack = pixel * sqrt(1.0 - facing * facing) / facing;
    let forward = -vec3<f32>(view.world_from_view[2].xyz);

    let near_offset = light_offset(false);
    if (near_offset.x < 0) { return vec4<f32>(0.0); }
    let far_offset = light_offset(true);
    let has_far = in.glow > 0.0 && far_offset.x >= 0;

    let turn = utils::interleaved_gradient_noise(in.frag_coord.xy, 0u);
    // 32 for each color in the viewport, and more where a camera asks for quality.
    let most = 4.0 * f32(constants::SCREEN_SPACE_SPECULAR_TRANSMISSION_BLUR_TAPS);
    let each = u32(clamp(ceil(farthest / pixel * 0.6), 4.0, most));
    var light = vec3<f32>(0.0);
    var weights = vec3<f32>(0.0);
    for (var i = 0u; i < 3u * each; i = i + 1u) {
        // Each color looks as far as it goes, and all share what they find.
        let color = i % 3u;
        let share = (f32(i / 3u) + fract(turn + f32(color) * 0.618034)) / f32(each) * 0.985;
        let distance = max(distance_of(share) * width[color], 0.02 * pixel);
        let angle = 2.3999632 * f32(i) + 6.2831853 * turn;
        let there = here + distance * (cos(angle) * side + sin(angle) * other);
        let clip = view.clip_from_world * vec4<f32>(there, 1.0);
        if (clip.w <= 0.0) {
            continue;
        }
        let uv = clip.xy / clip.w * vec2<f32>(0.5, -0.5) + 0.5;
        if (any(uv < vec2<f32>(0.0)) || any(uv >= vec2<f32>(1.0))) {
            continue;
        }
        let texel = vec2<i32>(view.viewport.xy + uv * view.viewport.zw);
        let there_depth = depth_before(there);
        // Along this, what is seen lies before or behind the point in the plane.
        let ray = select((there - view.world_position) / there_depth, forward, in.is_orthographic);
        let chance = dot(coming_out(distance, width), vec3<f32>(1.0 / 3.0));

        let near = entered_at(texel + near_offset, in.object);
        if (near.weight > 0.0) {
            let off = near.depth - there_depth;
            let real = sign(off) * max(abs(off) - slack, 0.0);
            let apart = max(length(there + ray * real - here), 0.02 * pixel);
            let weight = coming_out(apart, width) / chance * near.weight;
            light += weight * near.light;
            weights += weight;
        }
        if (has_far) {
            let far = entered_at(texel + far_offset, in.object);
            if (far.weight > 0.0) {
                let off = far.depth - there_depth;
                let apart = max(length(there + ray * off - here), 0.02 * pixel);
                let weight = coming_out(apart, width) / chance * far.weight * in.glow;
                light += weight * far.light;
                weights += weight;
            }
        }
    }
    if (any(weights <= vec3<f32>(0.0001))) {
        return vec4<f32>(0.0);
    }
    return vec4<f32>(light / weights, 1.0);
}
