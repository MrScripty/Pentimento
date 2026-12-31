// Lamps, surroundings and haze. The layouts are those of lights.rs. Colors of light are
// linear Rec.709 until they meet the path.
struct Lamp {
    // Where the lamp is, or the direction towards one that is infinitely far.
    place: vec3f,
    kind: u32,
    // Irradiance at a distance of one from a lamp that faces the point.
    energy: vec3f,
    flags: u32,
    axis_u: vec3f,
    radius: f32,
    axis_v: vec3f,
    area: f32,
    // Where the light goes.
    normal: vec3f,
    cos_inner: f32,
    // What haze shows of a lamp that is infinitely far.
    glow: vec3f,
    cos_outer: f32,
    row_x: vec4f,
    row_y: vec4f,
    row_z: vec4f,
    drift: vec4f,
    image: u32,
    strength: f32,
    sway: f32,
    padding: u32,
}

@group(0) @binding(7) var<storage, read> lamps: array<Lamp>;
// Chance to take the entry itself, the other choice, and the packed triangle.
@group(0) @binding(8) var<storage, read> emitters: array<vec4u>;

const DIRECTIONAL = 0u;
const POINT = 1u;
const RECTANGLE = 2u;
const DISK = 3u;
const BALL = 4u;

const NO_HAZE = 0u;
const HAZE_FROM_SKY = 1u;

const SHADOWS = 1u;
const CONE = 2u;
const SQUARED = 4u;
const WATER = 8u;
const PICTURE = 16u;
const REPEATED = 32u;

fn is_extended(lamp: Lamp) -> bool {
    return lamp.kind >= RECTANGLE;
}

// The projection of a lamp at a place, as in light_pattern/sampling.rs of the editor.
fn pattern_at(lamp: Lamp, at: vec3f) -> vec3f {
    if (lamp.flags & (WATER | PICTURE)) == 0u { return vec3f(1.0); }
    let whole = vec4f(at, 1.0);
    let depth = dot(lamp.row_z, whole);
    if depth <= 0.0 { return vec3f(1.0); }
    let uv = vec2f(dot(lamp.row_x, whole), dot(lamp.row_y, whole)) / depth + vec2f(0.5);
    let image = images[lamp.image];
    var color: vec3f;
    if (lamp.flags & PICTURE) != 0u {
        let repeated = (lamp.flags & REPEATED) != 0u;
        if !repeated && (any(uv < vec2f(0.0)) || any(uv > vec2f(1.0))) {
            color = vec3f(0.0);
        } else {
            color = sample_image(image, select(uv, uv + lamp.drift.xy, repeated), false).xyz;
        }
    } else {
        let bent = uv + 0.016 * vec2f(sin(TAU * (dot(uv, vec2f(0.9, 1.7)) + lamp.sway)),
            sin(TAU * (dot(uv, vec2f(1.6, -1.1)) - 2.0 * lamp.sway + 0.3)));
        let turned = 1.17 * vec2f(dot(bent, vec2f(0.7986, -0.6018)), dot(bent, vec2f(0.6018, 0.7986)));
        let layer = sin(TAU * dot(uv, vec2f(0.31, 0.17))) * sin(TAU * dot(uv, vec2f(-0.13, 0.37)) + 1.0);
        let t = clamp((layer + 0.12) / 0.24, 0.0, 1.0);
        color = mix(sample_image(image, bent + lamp.drift.xy, false).xyz,
            sample_image(image, turned + lamp.drift.zw, false).xyz, t * t * (3.0 - 2.0 * t));
    }
    return mix(vec3f(1.0), color, lamp.strength);
}

struct Beam {
    found: bool,
    direction: vec3f,
    distance: f32,
    irradiance: vec3f,
    // Per solid angle, for a lamp with an area.
    density: f32,
}

fn beam(lamp: Lamp, at: vec3f, direction: vec3f, distance: f32) -> Beam {
    var out = Beam(false, direction, distance, vec3f(0.0), 0.0);
    let facing = -dot(lamp.normal, direction);
    var gain = 1.0;
    if lamp.kind == RECTANGLE || lamp.kind == DISK { gain = max(facing, 0.0); }
    if (lamp.flags & CONE) != 0u {
        let t = clamp((facing - lamp.cos_outer) / max(lamp.cos_inner - lamp.cos_outer, 1e-6), 0.0, 1.0);
        gain *= select(t * t * (3.0 - 2.0 * t), t * t, (lamp.flags & SQUARED) != 0u);
    }
    if gain <= 0.0 { return out; }
    let square = distance * distance;
    if is_extended(lamp) {
        var slope = facing;
        if lamp.kind == BALL { slope = dot(direction, normalize(lamp.place - at)); }
        out.density = square / max(slope * lamp.area, 1e-12);
    }
    out.irradiance = lamp.energy * (gain / max(square, 1e-10)) * pattern_at(lamp, at);
    out.found = true;
    return out;
}

// A place on the lamp, evenly over its area.
fn sample_lamp(lamp: Lamp, at: vec3f, u: vec2f) -> Beam {
    let none = Beam(false, vec3f(0.0), 0.0, vec3f(0.0), 0.0);
    if lamp.kind == DIRECTIONAL {
        return Beam(true, lamp.place, FAR, lamp.energy * pattern_at(lamp, at), 0.0);
    }
    var delta = lamp.place - at;
    if lamp.kind == RECTANGLE {
        delta += lamp.axis_u * (u.x - 0.5) + lamp.axis_v * (u.y - 0.5);
    } else if is_extended(lamp) {
        let angle = u.x * TAU;
        let place = sqrt(u.y) * vec2f(cos(angle), sin(angle));
        if lamp.kind == DISK {
            delta += (lamp.axis_u * place.x + lamp.axis_v * place.y) * 0.5;
        } else {
            let size = length(delta);
            if size == 0.0 { return none; }
            let side = beside(delta / size);
            delta += lamp.radius * (side[0] * place.y + side[1] * place.x);
        }
    }
    let distance = length(delta);
    if distance == 0.0 { return none; }
    return beam(lamp, at, delta / distance, distance);
}

// What a ray finds that meets a lamp with an area.
fn lamp_along(lamp: Lamp, at: vec3f, direction: vec3f) -> Beam {
    let none = Beam(false, vec3f(0.0), 0.0, vec3f(0.0), 0.0);
    let center = lamp.place - at;
    if lamp.kind == BALL {
        let size = length(center);
        if size == 0.0 { return none; }
        let slope = dot(direction, center / size);
        if slope <= 0.0 { return none; }
        let offset = direction * (size / slope) - center;
        if dot(offset, offset) > lamp.radius * lamp.radius { return none; }
        return beam(lamp, at, direction, size / slope);
    }
    let slope = dot(lamp.normal, direction);
    if slope >= 0.0 { return none; }
    let distance = dot(center, lamp.normal) / slope;
    if !(distance > 0.0 && distance < FAR) { return none; }
    // The dual basis also handles edges that do not meet at right angles.
    let p = direction * distance - center;
    let uv = vec2f(dot(cross(p, lamp.axis_v), lamp.normal), dot(cross(lamp.axis_u, p), lamp.normal))
        / dot(cross(lamp.axis_u, lamp.axis_v), lamp.normal);
    if lamp.kind == DISK {
        if dot(uv, uv) > 0.25 { return none; }
    } else if any(abs(uv) > vec2f(0.5)) {
        return none;
    }
    return beam(lamp, at, direction, distance);
}

fn panorama(direction: vec3f) -> vec3f {
    let image = images[view.sky_image];
    let size = vec2f(f32(image.width), f32(image.height));
    var turn = 0.0;
    if direction.x != 0.0 || direction.z != 0.0 { turn = atan2(direction.x, -direction.z) / TAU; }
    let place = vec2f(0.5 + turn, acos(clamp(direction.y, -1.0, 1.0)) / PI) * size - vec2f(0.5);
    let corner = floor(place);
    let t = place - corner;
    let width = i32(image.width);
    let x = i32(corner.x);
    let y = i32(corner.y);
    // Around the horizon it repeats. At the poles it ends.
    let left = ((x % width) + width) % width;
    let right = (left + 1) % width;
    let top = mix(texel(image, vec2i(left, y), false), texel(image, vec2i(right, y), false), t.x);
    let bottom = mix(texel(image, vec2i(left, y + 1), false), texel(image, vec2i(right, y + 1), false), t.x);
    return mix(top, bottom, t.y).xyz;
}

// Light of the surroundings. The camera may see something else.
fn surroundings(toward: vec3f, seen: bool, u: vec2f) -> vec3f {
    var direction = view.sky_turn * toward;
    if seen {
        if view.background.w > 0.0 { return view.background.xyz; }
        if view.sky_blur > 0.0 {
            let angle = u.x * TAU;
            let side = beside(direction);
            let radius = sqrt(-2.0 * log(max(1.0 - u.y, 1e-6))) * view.sky_blur;
            direction = normalize(direction + (sin(angle) * side[0] + cos(angle) * side[1]) * radius);
        }
    }
    return panorama(direction) * view.sky_tint;
}

// Cells of equal solid angle around the scene, as in environment.rs.
const SKY = 35872u;
const SKY_WIDTH = 128u;
const SKY_HEIGHT = 64u;
const SKY_CELLS = 8192u;

fn sky_density(direction: vec3f) -> f32 {
    var turn = 0.0;
    if direction.x != 0.0 || direction.z != 0.0 { turn = atan2(direction.z, direction.x) / TAU; }
    let column = u32((turn - floor(turn)) * f32(SKY_WIDTH)) % SKY_WIDTH;
    let row = min(u32((direction.y + 1.0) * 0.5 * f32(SKY_HEIGHT)), SKY_HEIGHT - 1u);
    return tables[SKY + row * SKY_WIDTH + column].y;
}

// A direction with its density in w.
fn sample_sky() -> vec4f {
    let pick = random();
    var low = 0u;
    var high = SKY_CELLS - 1u;
    while low < high {
        let middle = (low + high) / 2u;
        if tables[SKY + middle].x <= pick { low = middle + 1u; } else { high = middle; }
    }
    let u = random_pair();
    let y = (f32(low / SKY_WIDTH) + u.y) * (2.0 / f32(SKY_HEIGHT)) - 1.0;
    let angle = (f32(low % SKY_WIDTH) + u.x) * (TAU / f32(SKY_WIDTH));
    let radius = sqrt(max(0.0, 1.0 - y * y));
    return vec4f(radius * cos(angle), y, radius * sin(angle), tables[SKY + low].y);
}

fn power_share(own: f32, other: f32) -> f32 {
    if other == 0.0 { return 1.0; }
    let ratio = other / own;
    return 1.0 / (1.0 + ratio * ratio);
}

struct Haze {
    keep: vec3f,
    light: vec3f,
}

fn haze_between(direction: vec3f, before: f32, length: f32) -> Haze {
    if view.haze_kind == NO_HAZE { return Haze(vec3f(1.0), vec3f(0.0)); }
    let start = view.haze_color.w;
    let distance = max(before + length - start, 0.0) - max(before - start, 0.0);
    let keep = exp(-view.haze.xyz * distance);
    var light = view.haze_color.xyz;
    if view.haze_kind == HAZE_FROM_SKY { light *= surroundings(direction, false, vec2f(0.0)); }
    for (var i = 0u; i < view.lamp_count; i++) {
        if any(lamps[i].glow != vec3f(0.0)) {
            light += lamps[i].glow * pow(max(dot(direction, lamps[i].place), 0.0), 32.0);
        }
    }
    return Haze(keep, (vec3f(1.0) - keep) * light * view.haze.w);
}
