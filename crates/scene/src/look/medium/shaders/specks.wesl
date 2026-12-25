
// Fine particles that hang in the scene around the camera.
//
// Each has a place of its own in a box that repeats without end, of which the one around
// the camera is drawn. There are three boxes, each four times as wide as the one before,
// so that small and large scenes have enough of them. Nothing is stored for a particle:
// its number gives its place.

const SMALLEST_BOX: f32 = 3.0;

struct Speck {
    @builtin(position) position: vec4<f32>,
    @location(0) offset: vec2<f32>,
    @location(1) @interpolate(flat) place: vec3<f32>,
    // Share of its light in each pixel, metres to it, and how much a lens blurs it.
    @location(2) @interpolate(flat) look: vec3<f32>,
};

// Three numbers below one that look like chance.
fn chance(seed: vec3<u32>) -> vec3<f32> {
    var v = seed * 1664525u + 1013904223u;
    v.x += v.y * v.z;
    v.y += v.z * v.x;
    v.z += v.x * v.y;
    v = v ^ (v >> vec3<u32>(16u));
    v.x += v.y * v.z;
    v.y += v.z * v.x;
    v.z += v.x * v.y;
    return vec3<f32>(v >> vec3<u32>(8u)) / 16777216.0;
}

@vertex
fn speck(@builtin(vertex_index) corner: u32, @builtin(instance_index) index: u32) -> Speck {
    let shell = index % 3u;
    let side = SMALLEST_BOX * f32(1u << (2u * shell));
    let own = chance(vec3<u32>(index, 7u, 31u));
    let other = chance(vec3<u32>(index, 101u, 5u));
    // Whole rounds, so that the end of all rounds joins their beginning.
    let rounds = floor(other * 3.0) + 1.0;
    let sway = sin(6.2831853 * (rounds * water.swayed + own.yzx)) * 0.012;
    let eye = view_bindings::view.world_position;
    let share = fract(own + water.drifted[shell].xyz + sway - eye / side) - 0.5;
    let toward = share * side;
    let away = length(toward);
    let far = away / side;

    var out: Speck;
    out.position = vec4<f32>(0.0, 0.0, 0.0, -1.0);
    out.place = eye + toward;
    let clip = view_bindings::view.clip_from_world * vec4<f32>(out.place, 1.0);
    let visible = smoothstep(0.5, 0.35, far) * smoothstep(0.02, 0.06, far);
    if clip.w <= 0.0 || visible <= 0.0 {
        return out;
    }
    let viewport = view_bindings::view.viewport;
    let high = 0.5 * viewport.w * abs(view_bindings::view.clip_from_view[1][1]);
    // Few are large and most are small.
    let radius = water.radius * (0.4 + 1.6 * other.z * other.z) * high / clip.w;
    let off = abs(clip.w - water.lens_focus) / (clip.w * max(water.lens_focus - water.lens_length, 0.01));
    let blur = 0.5 * min(water.lens_scale * off * viewport.w, water.lens_most);
    let drawn = max(sqrt(radius * radius + blur * blur), 0.8);
    // What is spread over more pixels is as much weaker.
    let part = visible * min(radius * radius / (drawn * drawn), 1.0);
    if part < 0.0005 {
        return out;
    }
    let corners = array<vec2<f32>, 6>(
        vec2<f32>(-1.0, -1.0), vec2<f32>(1.0, -1.0), vec2<f32>(1.0, 1.0),
        vec2<f32>(-1.0, -1.0), vec2<f32>(1.0, 1.0), vec2<f32>(-1.0, 1.0),
    );
    // The soft edge lies outside.
    out.offset = corners[corner] * 1.6;
    out.position = clip;
    out.position.x += out.offset.x * drawn * 2.0 / viewport.z * clip.w;
    out.position.y += out.offset.y * drawn * 2.0 / viewport.w * clip.w;
    out.look = vec3<f32>(part, away, blur / drawn);
    return out;
}

@fragment
fn speck_light(in: Speck) -> @location(0) vec4<f32> {
    let squared = dot(in.offset, in.offset);
    // Sharp ones fade out from their middle, and a lens makes discs of them.
    let point = max(exp(-1.6 * squared) - 0.0167, 0.0);
    let disc = 1.0 - smoothstep(0.8, 1.2, sqrt(squared));
    let shape = mix(point, disc, in.look.z);
    if shape <= 0.0 {
        discard;
    }
    let away = in.look.y;
    let ray = ray_to(in.position.xy, depth_at(vec2<i32>(in.position.xy), 0));
    // They fade out before a surface instead of being cut off by it.
    let before = saturate((ray.away - away) / max(water.radius * 6.0, away * 0.01));
    if before <= 0.0 {
        discard;
    }
    let way = normalize(in.place - view_bindings::view.world_position);
    let view_z = (view_bindings::view.view_from_world * vec4<f32>(in.place, 1.0)).z;
    var light = medium_ambient(water.medium, way);
    for (var i = 0u; i < view_bindings::lights.n_directional_lights; i += 1u) {
        let toward = view_bindings::lights.directional_lights[i].direction_to_light;
        // Half of the light that meets a pale ball comes back.
        light += 2.0 * medium_phase(water.medium, dot(toward, way)) * lighting::sunlight(i, in.place)
            * sun_arriving(i, in.place, view_z, in.position.xy, water.radius)
            * view_bindings::view.exposure;
    }
    light *= medium_left(water.medium, away);
    return vec4<f32>(light * in.look.x * shape * before, 0.0);
}
