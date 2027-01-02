// Fog in convex bodies, as in volume.rs, even or with a density of its own. Light is lost
// by exact laws, and one place on each part of a path scatters it.
const FOG = true;

// The attributes hold the number of bodies, then vectors for each: the low corner with the
// number of planes, the high corner with the direction of scattering, the center with the
// first plane, absorption, scattering, emission. Fog with a density adds three rows that
// lead to its cells, their number with the highest value, and where its blocks and values
// are. The planes of all follow, and then the blocks and the values.
const FOG_VECTORS = 11u;
const FOG_BLOCK = 8.0;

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

struct FogGrid {
    size: vec3u,
    peak: f32,
    blocks: u32,
    values: u32,
}

fn fog_value(grid: FogGrid, x: u32, y: u32, z: u32) -> f32 {
    let i = x + grid.size.x * (y + grid.size.y * z);
    return unpack2x16unorm(attributes[grid.values + i / 2u])[i & 1u];
}

// Between the centers of cells the density changes evenly.
fn fog_density(grid: FogGrid, cell: vec3f) -> f32 {
    let place = clamp(cell - 0.5, vec3f(0.0), vec3f(grid.size - 1u));
    let part = fract(place);
    let low = vec3u(place);
    let high = min(low + 1u, grid.size - 1u);
    let near = mix(
        mix(fog_value(grid, low.x, low.y, low.z), fog_value(grid, high.x, low.y, low.z), part.x),
        mix(fog_value(grid, low.x, high.y, low.z), fog_value(grid, high.x, high.y, low.z), part.x),
        part.y,
    );
    let far = mix(
        mix(fog_value(grid, low.x, low.y, high.z), fog_value(grid, high.x, low.y, high.z), part.x),
        mix(fog_value(grid, low.x, high.y, high.z), fog_value(grid, high.x, high.y, high.z), part.x),
        part.y,
    );
    return mix(near, far, part.z) * grid.peak;
}

// How much lies between two places of a ray, up to a limit, and where that is reached.
fn fog_amount(body: u32, origin: vec3f, direction: vec3f, reach: vec2f, most: f32) -> vec2f {
    let counts = bitcast<vec4u>(fog_vector(body, 9u));
    let all = reach.y - reach.x;
    if counts.x == 0u || all <= 0.0 { return select(vec2f(all, reach.y), vec2f(most, reach.x + most), most < all); }
    let places = bitcast<vec4u>(fog_vector(body, 10u));
    let first = view.fog + 1u;
    let grid = FogGrid(counts.xyz, bitcast<f32>(counts.w), first + places.x, first + places.y);
    let blocks = (grid.size + 7u) / 8u;
    let rows = array(fog_vector(body, 6u), fog_vector(body, 7u), fog_vector(body, 8u));
    let cell = vec3f(dot(rows[0].xyz, origin) + rows[0].w, dot(rows[1].xyz, origin) + rows[1].w, dot(rows[2].xyz, origin) + rows[2].w);
    let way = vec3f(dot(rows[0].xyz, direction), dot(rows[1].xyz, direction), dot(rows[2].xyz, direction));
    let steps = max(ceil(all * length(way)), 1.0);
    let step = all / steps;
    let still = way == vec3f(0.0);
    var sum = 0.0;
    var i = 0.0;
    while i < steps {
        let here = cell + way * (reach.x + (i + 0.5) * step);
        let block = clamp(floor(here / FOG_BLOCK), vec3f(0.0), vec3f(blocks - 1u));
        let b = vec3u(block);
        if attributes[grid.blocks + b.x + blocks.x * (b.y + blocks.y * b.z)] == 0u {
            let side = select(block, block + 1.0, way > vec3f(0.0)) * FOG_BLOCK;
            let room = select((side - here) / way, vec3f(FAR), still);
            i += max(floor(min(room.x, min(room.y, room.z)) / step), 1.0);
            continue;
        }
        let density = fog_density(grid, here);
        if density > 0.0 && sum + density * step >= most {
            return vec2f(most, reach.x + i * step + (most - sum) / density);
        }
        sum += density * step;
        i += 1.0;
    }
    return vec2f(sum, reach.y);
}

fn fog_pass(origin: vec3f, direction: vec3f, distance: f32) -> vec3f {
    var depth = vec3f(0.0);
    for (var i = 0u; i < fog_count(); i++) {
        let reach = fog_reach(i, origin, direction, distance);
        if reach.y <= reach.x { continue; }
        depth += fog_loss(i) * fog_amount(i, origin, direction, reach, FAR).x;
    }
    return exp(-depth);
}

struct Stretch {
    body: u32,
    reach: vec2f,
    // How far it is through even fog that does the same.
    length: f32,
}

fn fog_stretch(body: u32, origin: vec3f, direction: vec3f, distance: f32) -> Stretch {
    let reach = fog_reach(body, origin, direction, distance);
    if reach.y <= reach.x { return Stretch(body, vec2f(0.0), 0.0); }
    return Stretch(body, reach, fog_amount(body, origin, direction, reach, FAR).x);
}

fn fog_loss(body: u32) -> vec3f {
    return fog_vector(body, 3u).xyz + fog_vector(body, 4u).xyz;
}

// What the other bodies leave of light that comes from a place in one of them.
fn fog_others(own: u32, origin: vec3f, direction: vec3f, place: f32) -> vec3f {
    var depth = vec3f(0.0);
    for (var i = 0u; i < fog_count(); i++) {
        if i == own { continue; }
        let reach = fog_reach(i, origin, direction, place);
        if reach.y > reach.x { depth += fog_loss(i) * fog_amount(i, origin, direction, reach, FAR).x; }
    }
    return exp(-depth);
}

// 1 - exp(-x), also for very little.
fn fog_share(x: f32) -> f32 {
    return select(1.0 - exp(-x), x * (1.0 - x * (0.5 - x * (1.0 / 6.0 - x / 24.0))), x < 0.02);
}

// -ln(1 - x)
fn fog_depth(x: f32) -> f32 {
    return select(-log(max(1.0 - x, 1e-37)), x * (1.0 + x * (0.5 + x * (1.0 / 3.0 + x * 0.25))), x < 0.02);
}

// The light that a stretch gives off, as far as the other bodies let it through.
fn fog_glow(s: Stretch, origin: vec3f, direction: vec3f) -> vec3f {
    let glow = fog_vector(s.body, 5u).xyz * view.unit;
    if s.length <= 0.0 || all(glow == vec3f(0.0)) { return vec3f(0.0); }
    let loss = fog_loss(s.body);
    var alone = true;
    for (var i = 0u; i < fog_count(); i++) {
        if i == s.body { continue; }
        let other = fog_reach(i, origin, direction, s.reach.y);
        if other.y > max(other.x, s.reach.x) { alone = false; }
    }
    if !alone {
        // The light of one place stands for all.
        let amount = s.length * random();
        let place = fog_amount(s.body, origin, direction, s.reach, amount).y;
        return glow * s.length * exp(-loss * amount) * fog_others(s.body, origin, direction, place);
    }
    var sum = vec3f(s.length);
    for (var i = 0u; i < 3u; i++) {
        if loss[i] > 0.0 { sum[i] = fog_share(loss[i] * s.length) / loss[i]; }
    }
    return glow * sum * fog_others(s.body, origin, direction, s.reach.x);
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

fn record_scattered(source: u32, value: vec3f) {
    let start = FIRST_LOBES + source * 2u * LOBES;
    record(start + select(LOBES + first_lobe, IN_FOG, depth == 0u), value);
}

// The light that the first place in the fog scatters to the eye waits until the other light
// has been followed.
var<private> fork_waits: bool;
var<private> fork_origin: vec3f;
var<private> fork_direction: vec3f;
var<private> fork_weight: vec3f;
var<private> fork_density: f32;

fn fog_begin() {
    fork_waits = false;
}

// Go on from a place in the fog.
fn fog_enter(at: vec3f, turned_to: vec3f, left: vec3f, chance: f32) {
    origin = at;
    direction = turned_to;
    weight = left;
    density = chance;
    sharp = false;
    if depth == 0u { first_lobe = IN_FOG; }
    depth++;
    scatterings++;
}

fn fog_resume() -> bool {
    if !fork_waits { return false; }
    fork_waits = false;
    depth = 0u;
    scatterings = 0u;
    glass_count = 0u;
    left_first = false;
    wave = -1.0;
    fog_enter(fork_origin, fork_direction, fork_weight, fork_density);
    return true;
}

// Light from a place on something that glows, as in emitter_link.
fn fog_from_glow(point: vec3f, g: f32) -> vec3f {
    let pick = random_pair();
    var index = min(u32(pick.x * f32(view.emitter_count)), view.emitter_count - 1u);
    if view.emitter_count > 1048576u { index = draw().x % view.emitter_count; }
    if pick.y >= bitcast<f32>(emitters[index].x) { index = emitters[index].y; }
    let triangle = emitters[index].z;
    let object = emitters[index].w;
    let tri = triangle_at(triangle, object);
    let u = random_pair();
    let r = sqrt(u.x);
    let w = vec3f(1.0 - r, r * (1.0 - u.y), r * u.y);
    let place = tri.a * w.x + tri.b * w.y + tri.c * w.z;
    let delta = place - point;
    let square = dot(delta, delta);
    if square == 0.0 { return vec3f(0.0); }
    let way = delta / sqrt(square);
    let source = surface(Contact(place, triangle, w, 0.0, object), way);
    if all(source.emission == vec3f(0.0)) || source.opacity <= 0.0 || source.light_cosine <= 0.0 { return vec3f(0.0); }
    let chance = square / (view.emitter_area * source.light_cosine);
    let segment = delta + source.offset;
    let size = length(segment);
    if size == 0.0 || chance <= 0.0 { return vec3f(0.0); }
    var link: Link;
    link.origin = point;
    link.direction = segment / size;
    link.distance = size * (1.0 - 4.768371582e-7);
    link.shadows = true;
    let other = fog_phase(dot(direction, way), g);
    return source.emission * arriving(link) * (source.opacity * other * power_share(chance, other) / chance);
}

fn fog_from_sky(point: vec3f, g: f32) -> vec3f {
    let pick = sample_sky();
    var link: Link;
    link.origin = point;
    link.direction = pick.xyz;
    link.distance = FAR;
    link.shadows = true;
    let other = fog_phase(dot(direction, pick.xyz), g);
    return (view.to_working * surroundings(pick.xyz, false, vec2f(0.0))) * arriving(link)
        * (other * power_share(pick.w, other) / pick.w);
}

struct Turn {
    going: bool,
    origin: vec3f,
    direction: vec3f,
    weight: vec3f,
    density: f32,
}

// Light one place of a stretch, and turn there.
fn fog_scatter(s: Stretch) -> Turn {
    var out: Turn;
    let scattering = fog_vector(s.body, 4u).xyz;
    let loss = fog_vector(s.body, 3u).xyz + scattering;
    let g = fog_vector(s.body, 1u).w;
    // Each color chooses by its own law, as often as its light is scattered here. The sum
    // of the colors is then the same wherever the place is.
    let light = weight * scattering;
    var mass = vec3f(0.0);
    var parts = vec3f(0.0);
    var rate = FAR;
    for (var i = 0u; i < 3u; i++) {
        if light[i] <= 0.0 { continue; }
        mass[i] = fog_share(loss[i] * s.length);
        parts[i] = light[i] * mass[i] / loss[i];
        rate = min(rate, loss[i]);
    }
    let sum = parts.x + parts.y + parts.z;
    if sum <= 0.0 { return out; }
    var before = random() * sum;
    var color = 0u;
    for (var i = 0u; i < 3u; i++) {
        if parts[i] <= 0.0 { continue; }
        color = i;
        before -= parts[i];
        if before < 0.0 { break; }
    }
    let t = min(fog_depth(mass[color] * random()) / loss[color], s.length);
    let keep = exp(-t * max(loss - rate, vec3f(0.0)));
    let place = fog_amount(s.body, origin, direction, s.reach, t).y;
    let point = origin + direction * place;
    let scatter = light * keep * (sum / dot(light, keep))
        * fog_others(s.body, origin, direction, place);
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
    if view.bounces > 0u {
        // The path finds the same light on its way, and both share it.
        if view.sky_active != 0u {
            let sky = scatter * fog_from_sky(point, g);
            radiance += sky;
            record_scattered(SURROUNDINGS, sky);
        }
        if view.emitter_count > 0u {
            let glow = scatter * fog_from_glow(point, g);
            radiance += glow;
            record_scattered(GLOWING, glow);
        }
        out.going = true;
        out.origin = point;
        out.direction = turned_to;
        out.weight = scatter;
        out.density = fog_phase(dot(direction, turned_to), g);
        return out;
    }
    let hit = seen(point, turned_to);
    let distance = select(FAR, distance(hit.position, point), hit.found);
    var left = scatter;
    var glow = vec3f(0.0);
    for (var i = 0u; i < fog_count(); i++) {
        let other = fog_stretch(i, point, turned_to, distance);
        glow += scatter * fog_glow(other, point, turned_to);
        left *= exp(-fog_loss(i) * other.length);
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
    return out;
}

// Light from the fog before the next surface. True if the path goes on from a place in it.
//
// The eye follows both the light that goes straight on and the scattered light, so thin fog
// adds no grain to what is behind it. Later the path takes one of them.
fn fog_segment(distance: f32) -> bool {
    var keep = vec3f(1.0);
    var chosen: Turn;
    var chosen_light = 0.0;
    var all_light = 0.0;
    for (var i = 0u; i < fog_count(); i++) {
        let here = fog_stretch(i, origin, direction, distance);
        if here.length <= 0.0 { continue; }
        let glow = weight * fog_glow(here, origin, direction);
        radiance += glow;
        record_seen(GLOWING, glow);
        keep *= exp(-fog_loss(i) * here.length);
        if all(fog_vector(i, 4u).xyz == vec3f(0.0)) { continue; }
        let turn = fog_scatter(here);
        if !turn.going { continue; }
        // One place stands for those in all of the bodies.
        let light = dot(turn.weight, vec3f(1.0));
        all_light += light;
        if random() * all_light < light {
            chosen = turn;
            chosen_light = light;
        }
    }
    let on = weight * keep;
    weight = on;
    if chosen_light <= 0.0 { return false; }
    chosen.weight *= all_light / chosen_light;
    if depth == 0u {
        fork_waits = true;
        fork_origin = chosen.origin;
        fork_direction = chosen.direction;
        fork_weight = chosen.weight;
        fork_density = chosen.density;
        kept.far = length(chosen.origin - origin);
        return false;
    }
    let share = all_light / (all_light + dot(on, vec3f(1.0)));
    if random() < share {
        fog_enter(chosen.origin, chosen.direction, chosen.weight / share, chosen.density);
        return true;
    }
    weight = on / (1.0 - share);
    return false;
}
