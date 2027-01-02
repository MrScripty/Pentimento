// One path from the camera, as in LightPath::bounce. Every connection to a light is linear
// in what holds it back, so all of them are traced at one place in the loop.
struct View {
    eye: vec3f,
    scale: f32,
    forward: vec3f,
    aperture: f32,
    right: vec3f,
    focus: f32,
    up: vec3f,
    unit: f32,
    to_working: mat3x3f,
    // From the world to the panorama.
    sky_turn: mat3x3f,
    // A color that the camera sees instead of the surroundings if w is one.
    background: vec4f,
    // Extinction, and how much light the haze scatters.
    haze: vec4f,
    // Color of the scattered light, and where the haze begins.
    haze_color: vec4f,
    corner: vec2f,
    sky_tint: f32,
    sky_blur: f32,
    exposure_unit: f32,
    emitter_area: f32,
    emitter_count: u32,
    lamp_count: u32,
    sky_image: u32,
    haze_kind: u32,
    canvas_count: u32,
    transparent: u32,
    width: u32,
    height: u32,
    frame_width: u32,
    first_pixel: u32,
    seed: u32,
    bounces: u32,
    // What is kept beside the picture: guides, passes, their variance.
    planes: u32,
    sky_active: u32,
    row: u32,
    rows: u32,
    sample: u32,
    samples: u32,
    // Less light than this is followed by chance.
    glimpse: f32,
    // First row whose light is kept apart, and the size of a record.
    band: u32,
    record: u32,
    // Where the attributes tell about fog.
    fog: u32,
    output: mat3x3f,
    // A pixel needs no more samples when its error is a smaller part of it, if not zero.
    patience: f32,
    // And has at least this many.
    least: f32,
    // The camera is elsewhere when the shutter closes.
    travels: u32,
    // So many pixels are traced, which the last plane of the notes lists, if not zero.
    planned: u32,
    end_eye: vec3f,
    end_scale: f32,
    target_place: vec3f,
    end_aperture: f32,
    end_target: vec3f,
    end_focus: f32,
}

struct Canvas {
    a: vec4f,
    b: vec4f,
    c: vec4f,
    // Premultiplied.
    color: vec4f,
    uv_ab: vec4f,
    uv_c: vec2f,
    image: u32,
    canvas: u32,
}

@group(0) @binding(9) var<uniform> view: View;
@group(0) @binding(10) var<storage, read> canvases: array<Canvas>;
@group(0) @binding(11) var<storage, read_write> film: array<vec4f>;
@group(0) @binding(12) var<storage, read_write> notes: array<vec4f>;

const GUIDES = 1u;
const PASSES = 2u;
const VARIANCE = 4u;

const BAD_NESTING = -1.0;
const NOT_FINITE = -2.0;
const TOO_DEEP = -3.0;

const LAYERS = 16u;
var<private> glass_object: array<u32, LAYERS>;
var<private> glass_ior: array<f32, LAYERS>;
var<private> glass_count: u32;
var<private> left_first: bool;

// The one color that is left, from red at 0 to violet at 1, once glass has spread the light.
var<private> wave: f32;

// How the colors of all waves add up to white.
fn hue(x: f32) -> vec3f {
    let d = 2.0 * x - 1.0;
    return vec3f(4.0 * max(-d, 0.0), 2.0 * (1.0 - abs(d)), 4.0 * max(d, 0.0));
}

// Take the layer around a boundary into account. False if the order of crossing is wrong.
fn relate(hit: ptr<function, Hit>) -> bool {
    if !is_boundary(*hit) { return true; }
    if GRAPHS && (*hit).patchy {
        for (var i = glass_count; i > 0u; i--) {
            if glass_object[i - 1u] != (*hit).object {
                (*hit).ior /= glass_ior[i - 1u];
                break;
            }
        }
        return true;
    }
    var outer = glass_count;
    if (*hit).entering {
        for (var i = 0u; i < glass_count; i++) {
            if glass_object[i] == (*hit).object { return false; }
        }
    } else {
        if glass_count == 0u { return !left_first; }
        outer = glass_count - 1u;
        if glass_object[outer] != (*hit).object { return false; }
    }
    if outer > 0u { (*hit).ior /= glass_ior[outer - 1u]; }
    return true;
}

fn cross_glass(object: u32, ior: f32, entering: bool) -> bool {
    if entering {
        if glass_count == LAYERS { return false; }
        glass_object[glass_count] = object;
        glass_ior[glass_count] = ior;
        glass_count++;
    } else if glass_count > 0u {
        glass_count--;
    } else {
        left_first = true;
    }
    return true;
}

// Light can come into a solid through glass and leave it through a leaf.
fn cross_patchy(object: u32, ior: f32, entering: bool) -> bool {
    var kept = 0u;
    for (var i = 0u; i < glass_count; i++) {
        if glass_object[i] != object {
            glass_object[kept] = glass_object[i];
            glass_ior[kept] = glass_ior[i];
            kept++;
        }
    }
    glass_count = kept;
    return !entering || cross_glass(object, ior, true);
}

// The nearest surface that is there. Holes are chosen by chance and cost no bounce.
fn seen(origin: vec3f, direction: vec3f) -> Hit {
    var ray = Ray(origin, direction, FAR);
    for (var i = 0u; i < 1024u; i++) {
        let contact = intersect(ray, 0u, 0u, false);
        if contact.triangle == NONE { break; }
        let hit = surface(contact, direction);
        if hit.opacity >= 1.0 || (hit.opacity > 0.0 && random() < hit.opacity) { return hit; }
        let next = hit.position - hit.offset;
        if dot(next - ray.origin, direction) <= 0.0 { break; }
        ray.origin = next;
    }
    var none: Hit;
    return none;
}

struct Link {
    found: bool,
    origin: vec3f,
    direction: vec3f,
    distance: f32,
    value: vec3f,
    // The part that the body of the surface scatters back.
    matte: vec3f,
    // Glass tints light from lamps. Other light only passes holes.
    through_glass: bool,
    shadows: bool,
    // The number of the light: surroundings, glowing objects, lamps.
    source: u32,
    sheet: bool,
}

// How much light arrives.
fn arriving(link: Link) -> vec3f {
    var amount = fog_pass(link.origin, link.direction, link.distance);
    if !link.shadows { return amount; }
    var ray = Ray(link.origin, link.direction, link.distance);
    for (var i = 0u; i < 1024u; i++) {
        let contact = intersect(ray, 0u, 0u, true);
        if contact.triangle == NONE { return amount; }
        if (triangles[contact.triangle].kind & SOLID) != 0u { return vec3f(0.0); }
        let hit = surface(contact, link.direction);
        if link.through_glass {
            let tint = select(vec3f(1.0), tint_of(hit), hit.entering);
            amount *= mix(vec3f(1.0), tint * share_of(hit) * hit.glass * (1.0 - hit.metallic), hit.opacity);
        } else {
            amount *= 1.0 - hit.opacity;
        }
        if max(amount.x, max(amount.y, amount.z)) < 1e-5 { return vec3f(0.0); }
        let next = hit.position - hit.offset;
        let moved = dot(next - ray.origin, link.direction);
        if moved <= 0.0 { return select(vec3f(0.0), amount, link.through_glass); }
        ray.limit -= moved;
        if ray.limit <= 0.0 { return amount; }
        ray.origin = next;
    }
    return vec3f(0.0);
}

fn reflects(hit: Hit, direction: vec3f) -> bool {
    return is_hair(hit) || dot(direction, hit.normal) > 0.0 && dot(direction, hit.offset) > 0.0;
}

// Turn a direction by the shortest arc that takes one unit vector to another.
fn turned(start: vec3f, end: vec3f, v: vec3f) -> vec3f {
    let d = dot(start, end);
    if d > 0.9999999 { return v; }
    var q = vec4f(cross(start, end), 1.0 + d);
    if d < -0.9999999 { q = vec4f(beside(start)[0], 0.0); }
    q /= length(q);
    return v + 2.0 * cross(q.xyz, cross(q.xyz, v) + q.w * v);
}

const SURROUNDINGS = 0u;
const GLOWING = 1u;

const FROM_LAMP = 0u;
const FROM_SHINE = 1u;
const FROM_SHEET = 2u;
const FROM_BELOW = 3u;

fn lamp_link(hit: Hit, entry: Entry, outward: vec3f, index: u32, way: u32) -> Link {
    var out: Link;
    let lamp = lamps[index];
    let extended = is_extended(lamp);
    var origin = hit.position + hit.offset;
    var normal = hit.normal;
    if way == FROM_SHINE && !extended || way != FROM_LAMP && is_hair(hit) { return out; }
    if way == FROM_SHEET {
        if hit.sheet <= 0.0 { return out; }
        origin = hit.position - hit.offset;
        normal = -normal;
    }
    if way == FROM_BELOW {
        if !entry.found { return out; }
        origin = entry.position + entry.normal * length(hit.offset);
        normal = entry.normal;
    }
    var light: Beam;
    if way == FROM_SHINE {
        let direction = glance(hit, outward);
        if all(direction == vec3f(0.0)) { return out; }
        light = lamp_along(lamp, origin, direction);
    } else {
        light = sample_lamp(lamp, origin, random_pair());
    }
    if !light.found { return out; }
    let incoming = light.direction;
    let cosine = select(dot(normal, incoming), 1.0, is_hair(hit));
    if cosine <= 0.0 { return out; }
    var response: vec3f;
    var body = vec3f(0.0);
    if is_hair(hit) {
        response = hair_response(hit, outward, incoming).xyz;
    } else if way == FROM_SHEET {
        if dot(incoming, hit.offset) >= 0.0 { return out; }
        response = matte(hit, outward, incoming, true);
    } else if way == FROM_BELOW {
        // Map the angle at the entry to the normal where the light leaves.
        response = matte(hit, outward, turned(entry.normal, hit.normal, incoming), false) * entry.keep * hit.below;
        body = response;
    } else {
        if !reflects(hit, incoming) { return out; }
        if extended {
            let other = glance_density(hit, outward, incoming);
            response = shine(hit, outward, incoming, 0.0) * (light.density / (light.density + other));
        } else {
            response = shine(hit, outward, incoming, POINT_WIDTH);
        }
        if way == FROM_LAMP {
            body = matte(hit, outward, incoming, false) * (1.0 - hit.below);
            response += body;
        }
    }
    if all(response == vec3f(0.0)) { return out; }
    let light_here = (view.to_working * (light.irradiance * pattern_at(lamp, origin))) * cosine;
    out.value = response * light_here;
    out.matte = body * light_here;
    out.source = SURROUNDINGS + 2u + index;
    out.sheet = way == FROM_SHEET;
    out.found = any(out.value != vec3f(0.0));
    out.origin = origin;
    out.direction = incoming;
    out.distance = light.distance;
    out.through_glass = true;
    out.shadows = (lamp.flags & SHADOWS) != 0u;
    return out;
}

// What the surface sends on, and the part of it that comes from its body.
struct Response {
    all: vec3f,
    matte: vec3f,
}

fn response_to(hit: Hit, outward: vec3f, incoming: vec3f, continues: bool) -> Response {
    if is_hair(hit) { return Response(hair_response(hit, outward, incoming).xyz, vec3f(0.0)); }
    let share = select(0.0, hit.below, continues);
    let body = matte(hit, outward, incoming, false) * (1.0 - share);
    return Response(body + shine(hit, outward, incoming, 0.0), body);
}

// A place on anything that glows.
fn emitter_link(hit: Hit, outward: vec3f, continues: bool) -> Link {
    var out: Link;
    let pick = random_pair();
    var index = min(u32(pick.x * f32(view.emitter_count)), view.emitter_count - 1u);
    if view.emitter_count > 1048576u {
        // A number has 24 bits, which is coarse for this many triangles.
        index = draw().x % view.emitter_count;
    }
    if pick.y >= bitcast<f32>(emitters[index].x) { index = emitters[index].y; }
    let triangle = emitters[index].z;
    let object = emitters[index].w;
    let tri = triangle_at(triangle, object);
    let u = random_pair();
    let r = sqrt(u.x);
    let w = vec3f(1.0 - r, r * (1.0 - u.y), r * u.y);
    let place = tri.a * w.x + tri.b * w.y + tri.c * w.z;
    let origin = hit.position + hit.offset;
    let delta = place - origin;
    let square = dot(delta, delta);
    if square == 0.0 { return out; }
    let direction = delta / sqrt(square);
    if !reflects(hit, direction) { return out; }
    let source = surface(Contact(place, triangle, w, 0.0, object), direction);
    if all(source.emission == vec3f(0.0)) || source.opacity <= 0.0 || source.light_cosine <= 0.0 { return out; }
    let density = square / (view.emitter_area * source.light_cosine);
    // End on the near side of what glows.
    let segment = delta + source.offset;
    let size = length(segment);
    if size == 0.0 || density <= 0.0 { return out; }
    var other = 0.0;
    if continues { other = reflection_density(hit, outward, direction); }
    let scale = facing(hit, direction) * hit.occlusion * source.opacity * power_share(density, other) / density;
    let response = response_to(hit, outward, direction, continues);
    out.value = response.all * source.emission * scale;
    out.matte = response.matte * source.emission * scale;
    out.source = GLOWING;
    out.found = any(out.value != vec3f(0.0));
    out.origin = origin;
    out.direction = segment / size;
    out.distance = size * (1.0 - 4.768371582e-7);
    out.shadows = true;
    return out;
}

fn sky_link(hit: Hit, outward: vec3f, continues: bool, reflected: bool) -> Link {
    var out: Link;
    var direction: vec3f;
    var weight: vec3f;
    var body: vec3f;
    if reflected {
        // At the last surface a ray that only looks for the surroundings takes the place of
        // the path.
        let next = scatter(hit, outward);
        if !next.going || !reflects(hit, next.direction) { return out; }
        direction = next.direction;
        weight = next.weight * power_share(reflection_density(hit, outward, direction), sky_density(direction));
        body = select(vec3f(0.0), weight, next.body);
    } else {
        let pick = sample_sky();
        direction = pick.xyz;
        if !reflects(hit, direction) { return out; }
        let response = response_to(hit, outward, direction, continues);
        let scale = facing(hit, direction)
            * power_share(pick.w, reflection_density(hit, outward, direction)) / pick.w;
        weight = response.all * scale;
        body = response.matte * scale;
    }
    let light = (view.to_working * surroundings(direction, false, vec2f(0.0))) * hit.occlusion;
    out.value = weight * light;
    out.matte = body * light;
    out.source = SURROUNDINGS;
    out.found = any(out.value != vec3f(0.0));
    out.origin = hit.position + hit.offset;
    out.direction = direction;
    out.distance = FAR;
    out.shadows = true;
    return out;
}

// Drawings that only the camera sees, before a distance. Premultiplied, Rec.709.
fn drawings(origin: vec3f, direction: vec3f, distance: f32) -> vec4f {
    var sum = vec4f(0.0);
    var after = 0.0;
    var done = NONE;
    for (var layer = 0u; layer < view.canvas_count; layer++) {
        var nearest = distance;
        var chosen = NONE;
        var color = vec4f(0.0);
        for (var i = 0u; i < view.canvas_count; i++) {
            let piece = canvases[i];
            if piece.canvas == done { continue; }
            let e1 = piece.b.xyz - piece.a.xyz;
            let e2 = piece.c.xyz - piece.a.xyz;
            let p = cross(direction, e2);
            let d = dot(e1, p);
            if d == 0.0 { continue; }
            let s = origin - piece.a.xyz;
            let u = dot(s, p) / d;
            let q = cross(s, e1);
            let v = dot(direction, q) / d;
            let t = dot(e2, q) / d;
            if u < 0.0 || v < 0.0 || u + v > 1.0 || t < after || t >= nearest || t <= 0.0 { continue; }
            nearest = t;
            chosen = piece.canvas;
            color = piece.color;
            if piece.image != NONE {
                let uv = piece.uv_ab.xy * (1.0 - u - v) + piece.uv_ab.zw * u + piece.uv_c * v;
                color *= sample_image(images[piece.image], uv, true);
            }
        }
        if chosen == NONE { break; }
        sum += (1.0 - sum.w) * vec4f(color.xyz * view.exposure_unit, color.w);
        after = nearest;
        done = chosen;
    }
    return sum;
}

struct Notes {
    plain: vec3f,
    first: vec3f,
    hit: bool,
    unlit: bool,
    albedo: vec3f,
    color: vec3f,
    normal: vec3f,
    place: vec3f,
    distance: f32,
    // Light that fog before the first surface scattered to the eye, and how far away.
    fog: vec3f,
    far: f32,
    // What was found when the path went on in that fog. The rest comes from there.
    resumed: bool,
    then: vec3f,
}

// The path that is under way.
var<private> origin: vec3f;
var<private> direction: vec3f;
var<private> radiance: vec3f;
var<private> weight: vec3f;
var<private> alpha: f32;
// Only perfect mirrors and glass so far, and how long the path is.
var<private> sharp: bool;
var<private> before: f32;
// How likely the last turn was, per solid angle.
var<private> density: f32;
var<private> depth: u32;
var<private> kept: Notes;
// The lobe that the first surface sent the path through.
var<private> first_lobe: u32;

// Light without a source, then surroundings and glowing objects that the camera sees. After
// these every source has its direct light by lobes, and the indirect light in the same way.
const FIRST_LOBES = 3u;
const LOBES = 4u;
const DIFFUSE = 0u;
const SPECULAR = 1u;
const TRANSMITTED = 2u;
const IN_FOG = 3u;

// How often the path turned in fog. Only surfaces count for the limit of bounces.
var<private> scatterings: u32;

fn record_seen(source: u32, value: vec3f) {
    var place = FIRST_LOBES + source * 2u * LOBES + first_lobe;
    // Light that the first place in the fog receives is direct.
    if depth != 1u || first_lobe != IN_FOG { place += LOBES; }
    record(select(place, 1u + source, depth == 0u), value);
}

fn record_link(link: Link, amount: vec3f) {
    let start = FIRST_LOBES + link.source * 2u * LOBES;
    let all = amount * link.value;
    if depth > 0u {
        record(start + LOBES + first_lobe, all);
    } else if link.sheet {
        record(start + TRANSMITTED, all);
    } else {
        let body = amount * link.matte;
        record(start + DIFFUSE, body);
        record(start + SPECULAR, all - body);
    }
}

fn begin_path(pixel: vec2u, sample: u32) {
    record_begin(pixel, sample);
    first_lobe = DIFFUSE;
    glass_count = 0u;
    left_first = false;
    wave = -1.0;
    let place = vec2f(pixel) + random_pair() + view.corner;
    var forward = view.forward;
    var right = view.right;
    var up = view.up;
    var scale = view.scale;
    var aperture = view.aperture;
    var focus = view.focus;
    origin = view.eye;
    if MOTION {
        moment = random();
        if view.travels != 0u {
            origin = mix(view.eye, view.end_eye, moment);
            scale = mix(scale, view.end_scale, moment);
            aperture = mix(aperture, view.end_aperture, moment);
            focus = mix(focus, view.end_focus, moment);
            forward = normalize(mix(view.target_place, view.end_target, moment) - origin);
            right = normalize(vec3f(-forward.z, 0.0, forward.x));
            up = cross(right, forward);
        }
    }
    let at = place * scale;
    let aim = forward + right * at.x - up * at.y;
    direction = normalize(aim);
    if aperture > 0.0 {
        let u = random_pair();
        let angle = TAU * u.x;
        let lens = (right * cos(angle) + up * sin(angle)) * aperture * sqrt(u.y);
        origin += lens;
        direction = normalize(aim * focus - lens);
    }
    radiance = vec3f(0.0);
    weight = vec3f(1.0);
    alpha = 1.0;
    sharp = true;
    before = 0.0;
    density = 0.0;
    depth = 0u;
    scatterings = 0u;
    fog_begin();
    var nothing: Notes;
    kept = nothing;
}

// The next connection of a surface to a light that may bring something.
fn next_link(hit: Hit, entry: Entry, outward: vec3f, continues: bool, next: ptr<function, u32>) -> Link {
    let lamp_ways = 4u * view.lamp_count;
    var link: Link;
    while *next < lamp_ways + 3u {
        let i = *next;
        *next += 1u;
        if i < lamp_ways {
            link = lamp_link(hit, entry, outward, i / 4u, i % 4u);
        } else if i == lamp_ways {
            if view.emitter_count > 0u { link = emitter_link(hit, outward, continues); }
        } else if view.sky_active != 0u && (i == lamp_ways + 1u || !continues) {
            link = sky_link(hit, outward, continues, i == lamp_ways + 2u);
        }
        if !link.found { continue; }
        if is_hair(hit) {
            let clear = clearance(hit, link.direction);
            link.origin += link.direction * clear;
            link.distance -= clear;
        }
        let amount = weight * link.value;
        let most = max(amount.x, max(amount.y, amount.z));
        if most >= view.glimpse { break; }
        // Follow little light rarely, and count it more often then.
        if random() * view.glimpse < most {
            link.value *= view.glimpse / most;
            link.matte *= view.glimpse / most;
            break;
        }
        link.found = false;
    }
    return link;
}

// Light leaves fog by itself, if only after hundreds of turns, so nearly all of it goes on.
const FOG_SURVIVES = 0.9995;

// Give up paths that carry little light, and let the others stand for them. At most this
// share goes on for long.
fn survives(share: f32) -> bool {
    let most = max(weight.x, max(weight.y, weight.z));
    if most <= 0.0 { return false; }
    if depth > 3u {
        let keep = clamp(most, 0.05, share);
        if random() >= keep { return false; }
        weight /= keep;
    }
    return true;
}

// Follow the path to its next surface. False if it ends.
fn bounce() -> bool {
    let primary = depth == 0u;
    let outward = -direction;
    var hit = seen(origin, direction);
    let distance = select(FAR, distance(hit.position, origin), hit.found);
    if primary {
        record_surface(hit.found, hit.object, hit.position);
        if view.canvas_count > 0u {
            let front = drawings(origin, direction, distance);
            radiance = view.to_working * front.xyz;
            record(0u, radiance);
            weight *= 1.0 - front.w;
            alpha = front.w;
        }
        if view.transparent != 0u && !hit.found {
            kept.plain = radiance;
            kept.first = radiance;
            alpha = select(0.0, alpha, view.canvas_count > 0u);
            if FOG {
                let keep = clamp(brightness(to_rec709(fog_pass(origin, direction, distance))), 0.0, 1.0);
                alpha += (1.0 - alpha) * (1.0 - keep);
                let clear = radiance;
                if fog_segment(distance) { return survives(FOG_SURVIVES); }
                kept.fog = radiance - clear;
                kept.plain = clear;
                kept.first = radiance;
            }
            return false;
        }
        alpha = 1.0;
    }
    if sharp && glass_count == 0u && view.haze_kind != NO_HAZE {
        let haze = haze_between(direction, before, distance);
        before += distance;
        let fog = weight * (view.to_working * haze.light);
        radiance += fog;
        record(0u, fog);
        weight *= view.to_working * haze.keep;
    }
    if FOG {
        let clear = radiance;
        if fog_segment(distance) { return survives(FOG_SURVIVES); }
        if primary { kept.fog = radiance - clear; }
    }
    if !hit.found {
        var share = 1.0;
        if density > 0.0 && view.sky_active != 0u { share = power_share(density, sky_density(direction)); }
        let sky = weight * share * (view.to_working * surroundings(direction, primary, random_pair()));
        radiance += sky;
        record_seen(SURROUNDINGS, sky);
        if primary { kept.plain = radiance - kept.fog; kept.first = radiance; }
        return false;
    }
    lay_film(hit);
    let absolute_ior = hit.ior;
    let entering = hit.entering;
    if !relate(&hit) { alpha = BAD_NESTING; return false; }
    if any(hit.emission != vec3f(0.0)) {
        var share = 1.0;
        if density > 0.0 && view.emitter_count > 0u {
            let d = hit.position - origin;
            share = power_share(density, dot(d, d) / max(view.emitter_area * hit.light_cosine, 1e-30));
        }
        let glow = weight * share * hit.emission;
        radiance += glow;
        record_seen(GLOWING, glow);
    }
    if primary {
        kept.plain = radiance - kept.fog;
        kept.hit = true;
        kept.unlit = hit.unlit;
        if view.planes != 0u {
            kept.albedo = hit.color;
            kept.color = guide_color(hit, outward);
            kept.normal = hit.normal;
            kept.place = hit.position;
            kept.distance = distance;
        }
    }
    if hit.unlit {
        if primary { kept.first = radiance; }
        return false;
    }
    var entry: Entry;
    if hit.below > 0.0 { entry = entry_of(hit); }
    let continues = depth < view.bounces + scatterings;

    var next_way = 0u;
    loop {
        let link = next_link(hit, entry, outward, continues, &next_way);
        if !link.found { break; }
        let amount = weight * arriving(link);
        radiance += amount * link.value;
        record_link(link, amount);
    }
    if primary { kept.first = radiance; }
    if !continues { return false; }

    // Each wave has its own way through glass. A path takes one on the first crossing.
    var own = -1.0;
    if hit.dispersion > 0.0 && is_boundary(hit) {
        own = wave;
        if own < 0.0 { own = random(); }
        hit.ior *= 1.0 + (absolute_ior - 1.0) / absolute_ior * 0.0375 * hit.dispersion * (2.0 * own - 1.0);
    }
    let next = scatter(hit, outward);
    if !next.going { return false; }
    direction = next.direction;
    // Refuse a reflection below the real surface, and a refraction that never crossed it,
    // even if a normal map allows them.
    let side = sign_of(dot(direction, hit.normal));
    if is_hair(hit) {
        origin = hit.position + direction * clearance(hit, direction);
    } else {
        if dot(direction, hit.offset) * side <= 0.0 { return false; }
        origin = hit.position + side * hit.offset;
    }
    density = reflection_density(hit, outward, direction);
    sharp = sharp && next.sharp;
    if side < 0.0 && (next.sharp || GRAPHS && hit.patchy) {
        var crossed: bool;
        if GRAPHS && hit.patchy {
            crossed = cross_patchy(hit.object, absolute_ior, entering);
        } else {
            crossed = cross_glass(hit.object, absolute_ior, entering);
        }
        if !crossed {
            alpha = TOO_DEEP;
            return false;
        }
    }
    if own >= 0.0 && wave < 0.0 && next.sharp && side < 0.0 {
        weight *= hue(own);
        wave = own;
    }
    weight *= next.weight * hit.occlusion;
    if next.body && hit.below > 0.0 && random() < hit.below {
        if !entry.found { return false; }
        weight *= entry.keep;
        direction = cosine_hemisphere(entry.normal);
        origin = entry.position + entry.normal * length(hit.offset);
        // No light was sampled from that place.
        density = 0.0;
    }
    if primary {
        if next.body {
            first_lobe = DIFFUSE;
        } else {
            first_lobe = select(SPECULAR, TRANSMITTED, side < 0.0);
        }
    }
    depth++;
    return survives(0.95);
}

// Back from the working space.
fn to_rec709(v: vec3f) -> vec3f {
    let m = view.to_working;
    let turned = vec3f(dot(v, cross(m[1], m[2])), dot(v, cross(m[2], m[0])), dot(v, cross(m[0], m[1])));
    return turned / dot(m[0], cross(m[1], m[2]));
}

fn brightness(v: vec3f) -> f32 {
    return dot(v, vec3f(0.2126, 0.7152, 0.0722));
}

// As Pixel::converged.
fn converged(sum: vec4f, squares: vec4f, count: f32) -> bool {
    // As is_judged.
    let whole = u32(count);
    let odd = whole >> firstTrailingBit(whole | 0x80000000u);
    if count < view.least || (odd != 1u && odd != 3u) { return false; }
    let most = max(abs(sum / count), vec4f(0.01)) * view.patience;
    return all(squares <= most * most * (count * (count - 1.0)));
}

@compute @workgroup_size(8, 8)
fn main(@builtin(global_invocation_id) id: vec3u) {
    if id.x >= view.width || id.y >= view.rows { return; }
    var pixel = vec2u(id.x, view.row + id.y);
    var i = pixel.y * view.width + pixel.x;
    let count = view.width * view.height;
    if view.planned != 0u {
        // Only the first pixels of the plan still need samples, all as many.
        if i >= view.planned { return; }
        i = u32(notes[(arrayLength(&notes) / count - 1u) * count + i].x);
        pixel = vec2u(i % view.width, i / view.width);
    }
    var sum = vec4f(0.0);
    if view.sample > 0u { sum = film[i]; }
    if sum.w < 0.0 { return; }
    let guides = (view.planes & GUIDES) != 0u;
    let passes = (view.planes & PASSES) != 0u;
    let first = select(0u, select(5u, 6u, FOG), guides);
    let number = view.first_pixel + pixel.y * view.frame_width + pixel.x;
    var taken = view.sample;
    if view.patience > 0.0 {
        if taken > 0u {
            taken = u32(notes[i + (first + 2u) * count].w);
            if converged(sum, notes[i + (first + 3u) * count], f32(taken)) { return; }
        }
        // Tell that somebody still works.
        notes[arrayLength(&notes) - 1u].x = f32(view.sample + 1u);
    }
    var s = 0u;
    begin(number, taken);
    begin_path(pixel, taken);
    // Begin the next path as soon as one ends, so that nobody waits for the longest.
    while s < view.samples {
        if bounce() { continue; }
        let found = radiance;
        if fog_resume() {
            kept.resumed = true;
            kept.then = found;
            continue;
        }
        let value = vec4f(radiance, alpha);
        if value.w < 0.0 || any_nonfinite(value) {
            film[i] = vec4f(0.0, 0.0, 0.0, select(NOT_FINITE, value.w, value.w < 0.0));
            return;
        }
        let old = sum;
        sum += value;
        if taken + s == 0u {
            // The list of a plan stays.
            let planes = arrayLength(&notes) / count - u32(view.planned != 0u);
            for (var plane = 0u; plane < planes; plane++) { notes[i + plane * count] = vec4f(0.0); }
        }
        let hit = f32(u32(kept.hit));
        if guides {
            var fog = vec3f(0.0);
            if FOG {
                fog = kept.fog;
                if kept.resumed { fog += radiance - kept.then; }
                notes[i + 5u * count] += vec4f(fog, kept.far);
            }
            let rest = brightness(value.xyz - kept.plain - fog);
            // Unlit surfaces belong entirely to the light without grain.
            let lit = select(hit, 0.0, kept.unlit);
            notes[i] += vec4f(kept.plain, rest);
            notes[i + count] += vec4f(kept.color * lit, rest * rest);
            notes[i + 2u * count] += vec4f(kept.normal * lit, lit);
            let tint = brightness(kept.color) * lit;
            notes[i + 3u * count] += vec4f(kept.place * lit, 0.0);
            let plain = brightness(kept.plain);
            notes[i + 4u * count] += vec4f(tint * tint, plain * plain, f32(depth), brightness(fog) * brightness(fog));
        }
        if passes {
            let done = f32(taken + s);
            let before = value - old / max(done, 1.0);
            let after = value - sum / (done + 1.0);
            notes[i + first * count] += vec4f(kept.albedo * hit, hit);
            notes[i + (first + 1u) * count] += vec4f(kept.first, kept.distance * hit);
            notes[i + (first + 2u) * count] += vec4f(kept.normal * hit, 1.0);
            notes[i + (first + 3u) * count] += before * after;
            if (view.planes & VARIANCE) != 0u {
                notes[i + (first + 4u) * count] += vec4f((view.output * before.xyz) * (view.output * after.xyz), 0.0);
            }
        }
        s++;
        if view.patience > 0.0 && converged(sum, notes[i + (first + 3u) * count], f32(taken + s)) { break; }
        begin(number, taken + s);
        begin_path(pixel, taken + s);
    }
    film[i] = sum;
}
