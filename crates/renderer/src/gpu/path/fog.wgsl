// Even fog in convex bodies, as in volume.rs. Light is scattered once on each part of a
// path, and lost by exact laws.
const FOG = true;

// The attributes hold the number of bodies, then six vectors for each: the low corner with
// the number of planes, the high corner with the direction of scattering, the center with
// the first plane, absorption, scattering, emission. The planes of all follow.
const FOG_VECTORS = 6u;

fn fog_count() -> u32 {
    return attributes[view.fog];
}

fn fog_vector(body: u32, i: u32) -> vec4f {
    return corner_vector(view.fog + 1u, FOG_VECTORS * body + i);
}

// Where a ray enters a body and where it leaves it, or nothing between them.
fn fog_reach(body: u32, origin: vec3f, direction: vec3f, limit: f32) -> vec2f {
    let low = fog_vector(body, 0u);
    let high = fog_vector(body, 1u);
    let center = fog_vector(body, 2u);
    let none = vec2f(0.0);
    var reach = vec2f(0.0, limit);
    let parallel = direction == vec3f(0.0);
    if any(parallel & ((origin < low.xyz) | (origin > high.xyz))) { return none; }
    let a = select((low.xyz - origin) / direction, vec3f(0.0), parallel);
    let b = select((high.xyz - origin) / direction, vec3f(limit), parallel);
    let near = min(a, b);
    let far = max(a, b);
    // The box only says what need not be looked at.
    if min(far.x, min(far.y, min(far.z, limit))) * 1.000001 < max(near.x, max(near.y, max(near.z, 0.0))) { return none; }
    let local = origin - center.xyz;
    let first = FOG_VECTORS * fog_count() + bitcast<u32>(center.w);
    for (var i = 0u; i < bitcast<u32>(low.w); i++) {
        let plane = corner_vector(view.fog + 1u, first + i);
        let room = plane.w - dot(plane.xyz, local);
        let slope = dot(plane.xyz, direction);
        if slope < 0.0 { reach.x = max(reach.x, room / slope); }
        if slope > 0.0 { reach.y = min(reach.y, room / slope); }
        if (slope == 0.0 && room < 0.0) || reach.y <= reach.x { return none; }
    }
    return reach;
}

fn fog_pass(origin: vec3f, direction: vec3f, distance: f32) -> vec3f {
    var depth = vec3f(0.0);
    for (var i = 0u; i < fog_count(); i++) {
        let reach = fog_reach(i, origin, direction, distance);
        depth += (fog_vector(i, 3u).xyz + fog_vector(i, 4u).xyz) * (reach.y - reach.x);
    }
    return exp(-depth);
}

struct Stretch {
    body: u32,
    start: f32,
    length: f32,
}

// The bodies on a ray in their order. Begin with a body of NONE.
fn fog_next(last: Stretch, origin: vec3f, direction: vec3f, distance: f32) -> Stretch {
    var next = Stretch(NONE, FAR, 0.0);
    for (var i = 0u; i < fog_count(); i++) {
        let reach = fog_reach(i, origin, direction, distance);
        if reach.y <= reach.x || reach.x >= next.start { continue; }
        if last.body != NONE && (reach.x < last.start || (reach.x == last.start && i <= last.body)) { continue; }
        next = Stretch(i, reach.x, reach.y - reach.x);
    }
    return next;
}

// 1 - exp(-x), also for very little.
fn fog_share(x: f32) -> f32 {
    return select(1.0 - exp(-x), x * (1.0 - x * (0.5 - x * (1.0 / 6.0 - x / 24.0))), x < 0.02);
}

// -ln(1 - x)
fn fog_depth(x: f32) -> f32 {
    return select(-log(max(1.0 - x, 1e-37)), x * (1.0 + x * (0.5 + x * (1.0 / 3.0 + x * 0.25))), x < 0.02);
}

fn fog_glow(s: Stretch) -> vec3f {
    let glow = fog_vector(s.body, 5u).xyz;
    if all(glow == vec3f(0.0)) { return glow; }
    let loss = fog_vector(s.body, 3u).xyz + fog_vector(s.body, 4u).xyz;
    var sum = vec3f(s.length);
    for (var i = 0u; i < 3u; i++) {
        if loss[i] > 0.0 { sum[i] = fog_share(loss[i] * s.length) / loss[i]; }
    }
    return glow * view.unit * sum;
}

fn fog_phase(cosine: f32, g: f32) -> f32 {
    let d = 1.0 + g * g - 2.0 * g * clamp(cosine, -1.0, 1.0);
    return (1.0 - g * g) / (4.0 * PI * d * sqrt(d));
}

fn fog_turn(direction: vec3f, g: f32) -> vec3f {
    let u = random_pair();
    let x = 2.0 * u.x - 1.0;
    var cosine = x;
    if abs(g) > 1e-3 {
        let k = (1.0 - g * g) / (1.0 + g * x);
        cosine = clamp((1.0 + g * g - k * k) / (2.0 * g), -1.0, 1.0);
    }
    let angle = TAU * u.y;
    let side = beside(direction);
    return normalize(direction * cosine
        + (side[0] * cos(angle) + side[1] * sin(angle)) * sqrt(max(1.0 - cosine * cosine, 0.0)));
}

const IN_FOG = 3u;

fn record_scattered(source: u32, value: vec3f) {
    let start = FIRST_LOBES + source * 2u * LOBES;
    record(start + select(LOBES + first_lobe, IN_FOG, depth == 0u), value);
}

fn fog_scatter(s: Stretch) {
    let scattering = fog_vector(s.body, 4u).xyz;
    let loss = fog_vector(s.body, 3u).xyz + scattering;
    let g = fog_vector(s.body, 1u).w;
    // The color that gets farthest decides where to look.
    var rate = FAR;
    for (var i = 0u; i < 3u; i++) {
        if scattering[i] > 0.0 { rate = min(rate, loss[i]); }
    }
    let mass = fog_share(rate * s.length);
    let t = fog_depth(mass * random()) / rate;
    let scatter = weight * scattering * (mass / rate) * exp(-t * max(loss - rate, vec3f(0.0)));
    let point = origin + direction * (s.start + t);
    for (var i = 0u; i < view.lamp_count; i++) {
        let lamp = lamps[i];
        let light = sample_lamp(lamp, point, random_pair());
        if !light.found { continue; }
        var link: Link;
        link.origin = point;
        link.direction = light.direction;
        link.distance = light.distance;
        link.through_glass = true;
        link.shadows = (lamp.flags & SHADOWS) != 0u;
        let value = scatter * arriving(link) * (view.to_working * (light.irradiance * pattern_at(lamp, point)))
            * fog_phase(dot(direction, light.direction), g);
        radiance += value;
        record_scattered(GLOWING + 1u + i, value);
    }
    // All other light is found by turning like the light itself.
    let turned_to = fog_turn(direction, g);
    let hit = seen(point, turned_to);
    let distance = select(FAR, distance(hit.position, point), hit.found);
    var left = scatter;
    var glow = vec3f(0.0);
    var last = Stretch(NONE, 0.0, 0.0);
    loop {
        last = fog_next(last, point, turned_to, distance);
        if last.body == NONE { break; }
        glow += left * fog_glow(last);
        left *= exp(-(fog_vector(last.body, 3u).xyz + fog_vector(last.body, 4u).xyz) * last.length);
    }
    if hit.found {
        glow += left * hit.emission;
    } else {
        let sky = left * (view.to_working * surroundings(turned_to, false, vec2f(0.0)));
        radiance += sky;
        record_scattered(SURROUNDINGS, sky);
    }
    radiance += glow;
    record_scattered(GLOWING, glow);
}

// Light from the fog before the next surface. Returns what is left of the light behind.
fn fog_segment(distance: f32) -> vec3f {
    var keep = vec3f(1.0);
    var last = Stretch(NONE, 0.0, 0.0);
    loop {
        last = fog_next(last, origin, direction, distance);
        if last.body == NONE { break; }
        let glow = weight * fog_glow(last);
        radiance += glow;
        record_seen(GLOWING, glow);
        if any(fog_vector(last.body, 4u).xyz > vec3f(0.0)) { fog_scatter(last); }
        let through = exp(-(fog_vector(last.body, 3u).xyz + fog_vector(last.body, 4u).xyz) * last.length);
        keep *= through;
        weight *= through;
    }
    return keep;
}
