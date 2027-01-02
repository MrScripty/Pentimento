// Takes the grain out of a picture on the device, in the same steps as shot/grain.rs.
struct Params {
    eye: vec3f,
    // Width of a pixel at a distance of one.
    pixel: f32,
    width: u32,
    height: u32,
    // Samples of every pixel, and those that the first pixels have in addition.
    sweeps: u32,
    first: u32,
    more: u32,
    // Number of samples that the result stands for.
    samples: f32,
    stage: u32,
    step: i32,
    // Whether fog before surfaces has light of its own.
    fog: u32,
}

@group(0) @binding(0) var<storage, read> film: array<vec4f>;
// Sums of light without grain and brightness of the rest, color and its square, normal and
// hits, place, squares of which the last is that of light from fog, and that light.
@group(0) @binding(1) var<storage, read> notes: array<vec4f>;
@group(0) @binding(2) var<storage, read> light: array<vec4f>;
@group(0) @binding(3) var<storage, read_write> other: array<vec4f>;
@group(0) @binding(4) var<uniform> params: Params;

const DIVIDE = 0u;
const DIM_SPOTS = 1u;
const SMOOTH = 2u;

const TOLERANCE = 4.0;
const LEAST_COLOR = 0.01;

fn brightness(v: vec3f) -> f32 {
    return dot(v, vec3f(0.2126, 0.7152, 0.0722));
}

fn count() -> u32 {
    return params.width * params.height;
}

fn normal_of(i: u32) -> vec4f {
    return notes[i + 2u * count()];
}

fn place_of(i: u32) -> vec3f {
    return notes[i + 3u * count()].xyz;
}

fn colors(i: u32, hits: f32) -> vec3f {
    return max(abs(notes[i + count()].xyz), vec3f(LEAST_COLOR * hits));
}

fn uncertainty(i: u32, hits: f32) -> f32 {
    if hits < 2.0 { return 0.0; }
    let sum = notes[i].w;
    let squares = notes[i + count()].w;
    let differ = max(squares - sum * sum / hits, 0.0) / (hits - 1.0);
    let bright = brightness(colors(i, hits));
    return differ * hits / (bright * bright);
}

// Light from fog before the surface, and how far off its brightness may be, squared.
fn fog_of(i: u32, samples: f32) -> vec4f {
    let light = notes[i + 5u * count()].xyz;
    if samples < 2.0 { return vec4f(light, 0.0); }
    let sum = brightness(light);
    let differ = max(notes[i + 4u * count()].w - sum * sum / samples, 0.0) / (samples - 1.0);
    return vec4f(light, differ * samples);
}

fn unit(v: vec3f) -> vec3f {
    let size = length(v);
    return select(vec3f(0.0), v / max(size, 1e-37), size > 0.0);
}

// The pixel some steps away, or one that is not there.
fn beside(at: vec2i, by: vec2i) -> u32 {
    let p = at + by;
    if any(p < vec2i(0)) || p.x >= i32(params.width) || p.y >= i32(params.height) { return 0xffffffffu; }
    return u32(p.y) * params.width + u32(p.x);
}

// One path that found a rare bright light would leave a spot.
fn dim_spots(i: u32, at: vec2i) -> vec4f {
    var out = light[i];
    let guide = normal_of(i);
    if guide.w == 0.0 { return out; }
    let own = brightness(out.xyz);
    var most = 0.0;
    var sum = 0.0;
    var squares = 0.0;
    var found = 0.0;
    for (var k = 0; k < 25; k++) {
        let j = beside(at, vec2i(k % 5 - 2, k / 5 - 2));
        if j == 0xffffffffu { continue; }
        let near = normal_of(j);
        if near.w > 0.0 && dot(guide.xyz, near.xyz) > 0.0 {
            let value = brightness(light[j].xyz);
            sum += value;
            squares += value * value;
            found += 1.0;
            if j != i { most = max(most, value); }
        }
    }
    // Without a compatible neighbour nothing tells that the light is an outlier.
    if found < 2.0 { return out; }
    // Few paths say little about how much they differ. Neighbours know more.
    if guide.w < 8.0 {
        let mean = sum / found;
        out.w = max(out.w, squares / found - mean * mean);
    }
    if own > most && sqrt(out.w) > 0.25 * own {
        let share = most / own;
        out = vec4f(out.xyz * share, out.w * share * share);
    }
    return out;
}

// The same for fog, which has no sides.
fn dim_fog(i: u32, at: vec2i, samples: f32) -> vec4f {
    var out = light[i + count()];
    let own = brightness(out.xyz);
    var most = 0.0;
    var sum = 0.0;
    var squares = 0.0;
    var found = 0.0;
    for (var k = 0; k < 25; k++) {
        let j = beside(at, vec2i(k % 5 - 2, k / 5 - 2));
        if j == 0xffffffffu { continue; }
        let value = brightness(light[j + count()].xyz);
        sum += value;
        squares += value * value;
        found += 1.0;
        if j != i { most = max(most, value); }
    }
    if found < 2.0 { return out; }
    if samples < 8.0 {
        let mean = sum / found;
        out.w = max(out.w, squares / found - mean * mean);
    }
    if own > most && sqrt(out.w) > 0.25 * own {
        let share = most / own;
        out = vec4f(out.xyz * share, out.w * share * share);
    }
    return out;
}

fn spread(by: vec2i) -> f32 {
    let shares = array(0.375, 0.25, 0.0625);
    return shares[abs(by.x)] * shares[abs(by.y)];
}

fn smoothed(i: u32, at: vec2i) -> vec4f {
    let own = light[i];
    let guide = normal_of(i);
    if guide.w == 0.0 { return own; }
    // How uncertain a pixel is is itself uncertain.
    var unsure = 0.0;
    var weights = 0.0;
    for (var k = 0; k < 9; k++) {
        let by = vec2i(k % 3 - 1, k / 3 - 1);
        let j = beside(at, by);
        if j == 0xffffffffu { continue; }
        if normal_of(j).w > 0.0 {
            let weight = spread(by);
            unsure += light[j].w * weight;
            weights += weight;
        }
    }
    let bright = brightness(own.xyz);
    let tolerance = TOLERANCE * sqrt(unsure / weights) + 1e-4 * abs(bright) + 1e-12;
    let normal = unit(guide.xyz);
    let place = place_of(i) / guide.w;
    let depth = params.pixel * distance(place, params.eye) * f32(params.step) + 1e-9;
    var sum = vec4f(0.0);
    var all = 0.0;
    for (var k = 0; k < 25; k++) {
        let by = vec2i(k % 5 - 2, k / 5 - 2);
        let j = beside(at, by * params.step);
        if j == 0xffffffffu { continue; }
        let near = normal_of(j);
        if near.w == 0.0 { continue; }
        let value = light[j];
        var weight = spread(by);
        if j != i {
            let apart = abs(dot(normal, place_of(j) / near.w - place)) / depth;
            let differ = abs(brightness(value.xyz) - bright) / tolerance;
            var side = max(dot(normal, unit(near.xyz)), 0.0);
            for (var n = 0; n < 6; n++) { side *= side; }
            weight *= side * exp(-apart - differ);
        }
        sum += vec4f(value.xyz * weight, value.w * weight * weight);
        all += weight;
    }
    return vec4f(sum.xyz / all, sum.w / (all * all));
}

fn smoothed_fog(i: u32, at: vec2i) -> vec4f {
    let own = light[i + count()];
    var unsure = 0.0;
    var weights = 0.0;
    for (var k = 0; k < 9; k++) {
        let by = vec2i(k % 3 - 1, k / 3 - 1);
        let j = beside(at, by);
        if j == 0xffffffffu { continue; }
        unsure += light[j + count()].w * spread(by);
        weights += spread(by);
    }
    let bright = brightness(own.xyz);
    let tolerance = TOLERANCE * sqrt(unsure / weights) + 1e-4 * abs(bright) + 1e-12;
    var sum = vec4f(0.0);
    var all = 0.0;
    for (var k = 0; k < 25; k++) {
        let by = vec2i(k % 5 - 2, k / 5 - 2);
        let j = beside(at, by * params.step);
        if j == 0xffffffffu { continue; }
        let value = light[j + count()];
        let weight = spread(by) * exp(-abs(brightness(value.xyz) - bright) / tolerance);
        sum += vec4f(value.xyz * weight, value.w * weight * weight);
        all += weight;
    }
    return vec4f(sum.xyz / all, sum.w / (all * all));
}

// The steps of the light that fog scatters to the eye.
fn clear_fog(i: u32, at: vec2i, samples: f32) {
    if params.stage == DIVIDE {
        other[i + count()] = fog_of(i, samples);
    } else if params.stage == DIM_SPOTS {
        other[i + count()] = dim_fog(i, at, samples);
    } else if params.stage == SMOOTH {
        other[i + count()] = smoothed_fog(i, at);
    }
}

@compute @workgroup_size(8, 8)
fn main(@builtin(global_invocation_id) id: vec3u) {
    if id.x >= params.width || id.y >= params.height { return; }
    let i = id.y * params.width + id.x;
    let at = vec2i(id.xy);
    let sum = film[i];
    let hits = normal_of(i).w;
    let samples = params.sweeps + select(0u, params.more, i < params.first);
    if samples == 0u {
        other[i] = vec4f(0.0);
        if params.fog != 0u { other[i + count()] = vec4f(0.0); }
        return;
    }
    var fog = vec3f(0.0);
    if params.fog != 0u {
        clear_fog(i, at, f32(samples));
        fog = notes[i + 5u * count()].xyz;
    }
    if params.stage == DIVIDE {
        if hits > 0.0 {
            other[i] = vec4f((sum.xyz - notes[i].xyz - fog) / colors(i, hits), uncertainty(i, hits));
        } else {
            other[i] = vec4f(0.0);
        }
    } else if params.stage == DIM_SPOTS {
        other[i] = dim_spots(i, at);
    } else if params.stage == SMOOTH {
        other[i] = smoothed(i, at);
    } else if sum.w < 0.0 {
        // The path tracer tells here what went wrong.
        other[i] = sum;
    } else {
        var lit = sum.xyz;
        if hits > 0.0 { lit = light[i].xyz * colors(i, hits) + notes[i].xyz + fog; }
        if params.fog != 0u { lit += light[i + count()].xyz - fog; }
        other[i] = vec4f(lit, sum.w) * (params.samples / f32(samples));
    }
}
