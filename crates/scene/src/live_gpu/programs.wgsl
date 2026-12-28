// The steps of `painting::procedural`, for many texels at once.
//
// This says the same as `run.rs` and `noise.rs` there, which decide in case of doubt.
// Order of terms and constants follow them line by line, so that results agree to
// the last few bits. `plan.rs` writes the steps; the numbers of codes are its.

struct Job {
    // Steps to run, by their place in `words`.
    first: u32,
    count: u32,
    // Texels at hand, and the length of a lane.
    texels: u32,
    stride: u32,
    // Lanes below this number never change and lie apart.
    constants: u32,
}

@group(0) @binding(0) var<uniform> job: Job;
@group(0) @binding(1) var<storage, read> words: array<u32>;
@group(0) @binding(2) var<storage, read> constants: array<f32>;
@group(0) @binding(3) var<storage, read_write> lanes: array<f32>;
// Finished texels, as `Made` of `painting` reads them.
@group(0) @binding(4) var<storage, read_write> made: array<vec4<u32>>;

const STEP: u32 = 36u;
const INPUTS: u32 = 5u;
const PARAMS: u32 = 18u;
const NONE: u32 = 0xffffffffu;
const MOST: f32 = 3.40282347e38;
const TAU: f32 = 6.2831853;
const PI: f32 = 3.14159265;

// The texel, and the first word of the step.
var<private> here: u32;
var<private> at: u32;

fn input(i: u32) -> f32 {
    let lane = words[at + INPUTS + i];
    if lane == NONE {
        return 0.0;
    }
    if lane < job.constants {
        return constants[lane];
    }
    return lanes[(lane - job.constants) * job.stride + here];
}
fn input3(i: u32) -> vec3<f32> {
    return vec3(input(i), input(i + 1u), input(i + 2u));
}
fn put(i: u32, v: f32) {
    lanes[(words[at + 1u] + i - job.constants) * job.stride + here] = v;
}
fn put3(v: vec3<f32>) {
    put(0u, v.x);
    put(1u, v.y);
    put(2u, v.z);
}
fn variant() -> u32 {
    return words[at + 2u];
}
fn other() -> u32 {
    return words[at + 3u];
}
fn seed() -> u32 {
    return words[at + 4u];
}
fn param(i: u32) -> f32 {
    return bitcast<f32>(words[at + PARAMS + i]);
}
fn param3(i: u32) -> vec3<f32> {
    return vec3(param(i), param(i + 1u), param(i + 2u));
}

// Numbers.

fn share(v: f32) -> f32 {
    return clamp(v, 0.0, 1.0);
}
fn smooth_(v: f32) -> f32 {
    let t = share(v);
    return t * t * (3.0 - 2.0 * t);
}
// The power of a number that is not negative, also where a card gives nonsense.
fn power(x: f32, y: f32) -> f32 {
    if y == 0.0 {
        return 1.0;
    }
    if x <= 0.0 {
        return select(MOST, 0.0, y > 0.0);
    }
    return pow(x, y);
}
fn unit_or(v: vec3<f32>, or: vec3<f32>) -> vec3<f32> {
    let size = length(v);
    if size > 0.0 && size < MOST {
        return v / size;
    }
    return or;
}
fn encode(v: f32) -> f32 {
    if v <= 0.0031308 {
        return v * 12.92;
    }
    return 1.055 * pow(v, 1.0 / 2.4) - 0.055;
}
fn decode(v: f32) -> f32 {
    if v <= 0.04045 {
        return v / 12.92;
    }
    return pow((v + 0.055) / 1.055, 2.4);
}
fn wrapped(v: f32) -> f32 {
    return v - floor(v);
}

// noise.rs

fn cell(x: f32) -> i32 {
    let i = i32(x);
    return i - i32(f32(i) > x);
}
fn cells3(p: vec3<f32>) -> vec3<i32> {
    return vec3(cell(p.x), cell(p.y), cell(p.z));
}
fn inside(x: f32, i: i32) -> f32 {
    return share(x - f32(i));
}
fn scramble(v: u32) -> u32 {
    var h = v;
    h ^= h >> 15u;
    h *= 0x2C1B3C6Du;
    h ^= h >> 12u;
    h *= 0x297A2D39u;
    return h ^ (h >> 15u);
}
fn hash(x: i32, y: i32, z: i32, seed: u32) -> u32 {
    return scramble(
        (bitcast<u32>(x) * 0x9E3779B1u) ^ (bitcast<u32>(y) * 0x85EBCA77u)
            ^ (bitcast<u32>(z) * 0xC2B2AE3Du) ^ (seed * 0x27D4EB2Fu)
    );
}
fn unit(h: u32) -> f32 {
    return f32(h >> 8u) / 16777216.0;
}
fn units(h: u32) -> vec3<f32> {
    let more = scramble(h ^ 0x5BD1E995u);
    return vec3(unit(h), unit(more), unit(scramble(more)));
}
fn remainder(i: i32, n: i32) -> i32 {
    let r = i % n;
    return select(r, r + n, r < 0);
}
// Dot product with one of the sixteen gradients.
fn slope(h: u32, x: f32, y: f32, z: f32) -> f32 {
    let name = (h >> 13u) & 15u;
    let g = select(name, 9u, name == 14u);
    let flat_ = g == 12u || g == 13u;
    let u = select(y, x, g < 8u || flat_);
    let v = select(z, y, g < 4u || flat_);
    return select(u, -u, (g & 1u) != 0u) + select(v, -v, (g & 2u) != 0u);
}
fn ease(t: f32) -> f32 {
    return t * t * t * (t * (t * 6.0 - 15.0) + 10.0);
}
fn gradient_between(p: vec3<f32>, i: vec3<i32>, z1: i32, salt: u32) -> f32 {
    let c = cells3(p);
    let f = vec3(inside(p.x, c.x), inside(p.y, c.y), inside(p.z, c.z));
    let x0 = bitcast<u32>(i.x) * 0x9E3779B1u;
    let x1 = bitcast<u32>(i.x + 1) * 0x9E3779B1u;
    let y0 = bitcast<u32>(i.y) * 0x85EBCA77u;
    let y1 = bitcast<u32>(i.y + 1) * 0x85EBCA77u;
    let z0 = (bitcast<u32>(i.z) * 0xC2B2AE3Du) ^ salt;
    let z2 = (bitcast<u32>(z1) * 0xC2B2AE3Du) ^ salt;
    let g = f - 1.0;
    let low = vec4(
        slope(scramble(x0 ^ y0 ^ z0), f.x, f.y, f.z),
        slope(scramble(x0 ^ y1 ^ z0), f.x, g.y, f.z),
        slope(scramble(x0 ^ y0 ^ z2), f.x, f.y, g.z),
        slope(scramble(x0 ^ y1 ^ z2), f.x, g.y, g.z),
    );
    let high = vec4(
        slope(scramble(x1 ^ y0 ^ z0), g.x, f.y, f.z),
        slope(scramble(x1 ^ y1 ^ z0), g.x, g.y, f.z),
        slope(scramble(x1 ^ y0 ^ z2), g.x, f.y, g.z),
        slope(scramble(x1 ^ y1 ^ z2), g.x, g.y, g.z),
    );
    let along = low + (high - low) * ease(f.x);
    let sheet = along.xz + (along.yw - along.xz) * ease(f.y);
    return sheet.x + (sheet.y - sheet.x) * ease(f.z);
}
fn gradient(p: vec3<f32>, seed: u32) -> f32 {
    let i = cells3(p);
    return gradient_between(p, i, i.z + 1, seed * 0x27D4EB2Fu);
}
fn gradient_round(p: vec3<f32>, seed: u32, period: i32) -> f32 {
    let i = cells3(p);
    let z = remainder(i.z, period);
    return gradient_between(
        p, vec3(i.xy, z), remainder(i.z + 1, period), seed * 0x27D4EB2Fu
    );
}
fn gradient3(p: vec3<f32>, seed: u32) -> vec3<f32> {
    return vec3(
        gradient(p, seed),
        gradient(p + vec3(31.4, -17.2, 5.9), seed ^ 0xA5A5u),
        gradient(p + vec3(-7.7, 41.3, -23.1), seed ^ 0x5A5Au),
    );
}
fn fade(texels: f32) -> f32 {
    return share(texels - 1.0);
}

const SOFT: u32 = 0u;
const BILLOWY: u32 = 1u;
const RIDGED: u32 = 2u;

fn layered(
    place: vec3<f32>, footprint: f32, count: f32, roughness: f32, step: f32, style: u32, name: u32
) -> f32 {
    var p = clamp(place, vec3(-1.0e9), vec3(1.0e9));
    var texel = footprint;
    var sum = 0.0;
    var total = 0.0;
    var strength = 1.0;
    var left = clamp(count, 1.0, 12.0);
    var seed = name;
    let mean = select(select(0.56, 0.27, style == BILLOWY), 0.0, style == SOFT);
    while left > 0.0 {
        let part = strength * min(left, 1.0);
        let shown = fade(1.0 / max(texel, 1.0e-9));
        total += part;
        if shown > 0.0 {
            var n = gradient(p, seed);
            if style == BILLOWY {
                n = abs(n);
            } else if style == RIDGED {
                let near = 1.0 - abs(n);
                n = near * near;
            }
            sum += part * (mean + (n - mean) * shown);
        } else {
            // Finer octaves are gone as well.
            var all = 0.0;
            while left > 0.0 {
                all += strength * min(left, 1.0);
                strength *= roughness;
                left -= 1.0;
            }
            let rest = all - part;
            total += rest;
            sum += (part + rest) * mean;
            break;
        }
        let turned = vec3(
            0.80 * p.y + 0.60 * p.z,
            -0.80 * p.x + 0.36 * p.y - 0.48 * p.z,
            -0.60 * p.x - 0.48 * p.y + 0.64 * p.z,
        );
        p = turned * step + 11.3;
        texel *= step;
        strength *= roughness;
        left -= 1.0;
        seed += 0x9E37u;
    }
    let v = sum / total;
    if style == SOFT {
        return share(0.5 + v * 0.85);
    }
    if style == BILLOWY {
        return share(v * 1.7);
    }
    return share((v - 0.1) * 1.25);
}

fn metric_length(d: vec3<f32>, metric: u32) -> f32 {
    if metric == 0u {
        return dot(d, d);
    }
    let a = abs(d);
    if metric == 1u {
        return max(max(a.x, a.y), a.z);
    }
    return a.x + a.y + a.z;
}
struct Point {
    to: vec3<f32>,
    id: u32,
}
fn cell_point(i: vec3<i32>, f: vec3<f32>, d: vec3<i32>, jitter: f32, seed: u32) -> Point {
    let c = i + d;
    let h = hash(c.x, c.y, c.z, seed);
    let place = vec3<f32>(d) + 0.5 + (units(h) - 0.5) * jitter;
    return Point(place - f, h);
}
fn gap(d: i32, f: f32) -> f32 {
    return select(select(0.0, 1.0 - f, d > 0), f, d < 0);
}
// Nearest, second nearest, border and the random number of the cell.
fn cells(p: vec3<f32>, loose: f32, metric: u32, border: bool, seed: u32) -> vec4<f32> {
    let i = cells3(p);
    let f = vec3(inside(p.x, i.x), inside(p.y, i.y), inside(p.z, i.z));
    let jitter = share(loose);
    var first = MOST;
    var second = MOST;
    var id = 0u;
    var nearest = vec3(0.0);
    var nearest_cell = vec3(0);
    for (var n = 0; n < 27; n++) {
        // The cell itself comes first, so that most others need no look.
        let k = (n + 13) % 27;
        let d = vec3(k % 3 - 1, k / 3 % 3 - 1, k / 9 - 1);
        let least = metric_length(vec3(gap(d.x, f.x), gap(d.y, f.y), gap(d.z, f.z)), metric);
        if least > second {
            continue;
        }
        let point = cell_point(i, f, d, jitter, seed);
        let distance = metric_length(point.to, metric);
        if distance < first {
            second = first;
            first = distance;
            id = point.id;
            nearest = point.to;
            nearest_cell = d;
        } else if distance < second {
            second = distance;
        }
    }
    if metric == 0u {
        first = sqrt(first);
        second = sqrt(second);
    }
    var edge = 0.0;
    if border {
        if metric == 0u {
            var least = MOST;
            for (var k = 0; k < 27; k++) {
                if k == 13 {
                    continue;
                }
                let d = nearest_cell + vec3(k % 3 - 1, k / 3 % 3 - 1, k / 9 - 1);
                let to = cell_point(i, f, d, jitter, seed).to;
                let across = to - nearest;
                let size = dot(across, across);
                if size > 1.0e-9 {
                    least = min(least, dot(nearest + to, across) * 0.5 / sqrt(size));
                }
            }
            edge = max(least, 0.0);
        } else {
            edge = max((second - first) * 0.5, 0.0);
        }
    }
    return vec4(first, second, edge, unit(id));
}

fn rise(depth: f32, bevel: f32, texel: f32) -> f32 {
    let width = max(bevel, texel);
    return smooth_((depth + (width - bevel) * 0.5) / width);
}
// Patterns on a plane give their value and the random number of the piece.
fn bricks(
    place: vec2<f32>, texel: f32, size: vec2<f32>, joint: f32, bevel: f32, wobble: f32,
    shift: f32, seed: u32
) -> vec2<f32> {
    var p = place;
    if wobble > 0.0 {
        let q = vec3(p, 0.0) / max(size.y * 0.55, 1.0e-9);
        p += vec2(gradient(q, seed ^ 77u), gradient(q + 19.7, seed ^ 78u))
            * (wobble * size.y * 0.09);
    }
    let down = p.y / size.y;
    let row = cell(down);
    let across = p.x / size.x + f32(remainder(row, 2)) * shift;
    let column = cell(across);
    let x = inside(across, column);
    let y = inside(down, row);
    let edge = vec2(min(x, 1.0 - x) * size.x, min(y, 1.0 - y) * size.y) - joint * 0.5;
    let round = max(bevel, 1.0e-9);
    let depth = round - length(max(vec2(round) - edge, vec2(0.0)));
    return vec2(rise(depth, round, texel), unit(hash(column, row, 3, seed)));
}
const TALL: f32 = 1.7320508;
fn hexagons(p: vec2<f32>, texel: f32, size: f32, joint: f32, bevel: f32, seed: u32) -> vec2<f32> {
    let q = p / size;
    let r = q + vec2(0.5, TALL * 0.5);
    let a = vec2(cell(q.x), cell(q.y / TALL));
    let b = vec2(cell(r.x), cell(r.y / TALL));
    let from_a = vec2(inside(q.x, a.x) - 0.5, (inside(q.y / TALL, a.y) - 0.5) * TALL);
    let from_b = vec2(inside(r.x, b.x) - 0.5, (inside(r.y / TALL, b.y) - 0.5) * TALL);
    let first = dot(from_a, from_a) < dot(from_b, from_b);
    let from_ = abs(select(from_b, from_a, first));
    let name = select(hash(b.x, b.y, 6, seed), hash(a.x, a.y, 5, seed), first);
    let edge = 0.5 - max(from_.x, from_.x * 0.5 + from_.y * TALL * 0.5);
    return vec2(rise(edge * size - joint * 0.5, bevel, texel), unit(name));
}
fn dots(
    p: vec2<f32>, texel: f32, spacing: f32, radius: f32, jitter: f32, vary: f32, hardness: f32,
    seed: u32
) -> vec2<f32> {
    let q = p / spacing;
    let i = vec2(cell(q.x), cell(q.y));
    let f = vec2(inside(q.x, i.x), inside(q.y, i.y));
    var best = 0.0;
    var name = 0u;
    for (var k = 0; k < 9; k++) {
        let d = vec2(k % 3 - 1, k / 3 - 1);
        let h = hash(i.x + d.x, i.y + d.y, 9, seed);
        let r = units(h);
        let own = radius * (1.0 - vary * r.z);
        let place = vec2<f32>(d) + 0.5 + (r.xy - 0.5) * jitter;
        let v = rise(
            own - distance(place, f), max(own * (1.0 - hardness), 0.02), texel / spacing
        );
        if v > best {
            best = v;
            name = h;
        }
    }
    return vec2(best, unit(name));
}
fn scratches(
    p: vec2<f32>, texel: f32, long: f32, thin: f32, density: f32, angle: f32, stray: f32,
    bend: f32, seed: u32
) -> f32 {
    var found = 0.0;
    let width = max(thin, texel * 0.75);
    let strength = thin / width;
    for (var layer = 0; layer < 3; layer++) {
        let size = long * select(select(0.52, 0.73, layer == 1), 1.0, layer == 0);
        let turn = f32(layer) * 1.1;
        let c = cos(turn);
        let s = sin(turn);
        var q = vec2(c * p.x - s * p.y, s * p.x + c * p.y) / size + f32(layer) * 5.3;
        if bend > 0.0 {
            q += gradient(vec3(q, f32(layer)), seed ^ 5u) * bend * 0.12;
        }
        let i = vec2(cell(q.x), cell(q.y));
        let f = vec2(inside(q.x, i.x), inside(q.y, i.y));
        for (var k = 0; k < 9; k++) {
            let d = vec2(k % 3 - 1, k / 3 - 1);
            let h = hash(i.x + d.x, i.y + d.y, layer, seed);
            if unit(scramble(h ^ 0x77u)) > density {
                continue;
            }
            let r = units(h);
            let own = angle + f32(layer) * 1.1 + (r.z - 0.5) * PI * stray;
            let along = vec2(cos(own), sin(own));
            let from_ = f - vec2<f32>(d) - r.xy;
            let reach = 0.35 + 0.6 * unit(scramble(h ^ 0x91u));
            let t = dot(from_, along) / reach;
            let taper = max(1.0 - t * t, 0.0);
            let across = abs(from_.x * along.y - from_.y * along.x) * size;
            let line = max(1.0 - across / width, 0.0);
            found = max(found, line * taper * (0.35 + 0.65 * unit(scramble(h ^ 0x33u))));
        }
    }
    return found * strength;
}

// The smooth noise of brushes, from tip.rs.
fn brush_corner(i: vec3<i32>, x: i32, y: i32, z: i32) -> f32 {
    return unit(hash(i.x + x, i.y + y, i.z + z, 0u));
}
fn brush_noise(p: vec3<f32>) -> f32 {
    let base = floor(p);
    let t = p - base;
    let f = t * t * (3.0 - 2.0 * t);
    let i = vec3<i32>(base);
    let a = brush_corner(i, 0, 0, 0);
    let b = brush_corner(i, 0, 1, 0);
    let c = brush_corner(i, 0, 0, 1);
    let d = brush_corner(i, 0, 1, 1);
    let low = vec4(a, b, c, d);
    let high = vec4(
        brush_corner(i, 1, 0, 0),
        brush_corner(i, 1, 1, 0),
        brush_corner(i, 1, 0, 1),
        brush_corner(i, 1, 1, 1),
    );
    let row = low + (high - low) * f.x;
    let sheet = row.xz + (row.yw - row.xz) * f.y;
    return sheet.x + (sheet.y - sheet.x) * f.z;
}

// blend.rs

fn hard_light(s: f32, b: f32) -> f32 {
    if s <= 0.5 {
        return 2.0 * s * b;
    }
    return 1.0 - 2.0 * (1.0 - s) * (1.0 - b);
}
fn color_dodge(s: f32, b: f32) -> f32 {
    if b <= 0.0 {
        return 0.0;
    }
    if s >= 1.0 {
        return 1.0;
    }
    return min(b / (1.0 - s), 1.0);
}
fn color_burn(s: f32, b: f32) -> f32 {
    if b >= 1.0 {
        return 1.0;
    }
    if s <= 0.0 {
        return 0.0;
    }
    return 1.0 - min((1.0 - b) / s, 1.0);
}
fn soft_light(s: f32, b: f32) -> f32 {
    if s <= 0.5 {
        return b - (1.0 - 2.0 * s) * b * (1.0 - b);
    }
    var d = 0.0;
    if b <= 0.25 {
        d = ((16.0 * b - 12.0) * b + 4.0) * b;
    } else {
        d = sqrt(b);
    }
    return b + (2.0 * s - 1.0) * (d - b);
}
fn light(c: vec3<f32>) -> f32 {
    return 0.2126 * c.x + 0.7152 * c.y + 0.0722 * c.z;
}
fn least3(c: vec3<f32>) -> f32 {
    return min(min(c.x, c.y), c.z);
}
fn most3(c: vec3<f32>) -> f32 {
    return max(max(c.x, c.y), c.z);
}
fn with_light(color: vec3<f32>, target_: f32) -> vec3<f32> {
    var c = color + (target_ - light(color));
    let l = light(c);
    let low = least3(c);
    let high = most3(c);
    if low < 0.0 {
        c = l + (c - l) * l / max(l - low, 1.0e-30);
    }
    if high > 1.0 {
        c = l + (c - l) * (1.0 - l) / max(high - l, 1.0e-30);
    }
    return clamp(c, vec3(0.0), vec3(1.0));
}
fn with_saturation(c: vec3<f32>, target_: f32) -> vec3<f32> {
    let low = least3(c);
    let range = most3(c) - low;
    if range <= 0.0 {
        return vec3(0.0);
    }
    return (c - low) * target_ / range;
}
fn mixed(blend: u32, s: vec3<f32>, b: vec3<f32>) -> vec3<f32> {
    switch blend {
        case 0u: { return s; }
        case 1u: { return b * s; }
        case 2u: { return b + s - b * s; }
        case 3u: {
            return vec3(hard_light(b.x, s.x), hard_light(b.y, s.y), hard_light(b.z, s.z));
        }
        case 4u: { return min(s, b); }
        case 5u: { return max(s, b); }
        case 6u: {
            return vec3(color_dodge(s.x, b.x), color_dodge(s.y, b.y), color_dodge(s.z, b.z));
        }
        case 7u: {
            return vec3(color_burn(s.x, b.x), color_burn(s.y, b.y), color_burn(s.z, b.z));
        }
        case 8u: {
            return vec3(hard_light(s.x, b.x), hard_light(s.y, b.y), hard_light(s.z, b.z));
        }
        case 9u: {
            return vec3(soft_light(s.x, b.x), soft_light(s.y, b.y), soft_light(s.z, b.z));
        }
        case 10u: { return abs(s - b); }
        case 11u: { return s + b - 2.0 * s * b; }
        case 12u: { return min(s + b, vec3(1.0)); }
        case 13u: { return max(b - s, vec3(0.0)); }
        case 14u: {
            return with_light(with_saturation(s, most3(b) - least3(b)), light(b));
        }
        case 15u: {
            return with_light(with_saturation(b, most3(s) - least3(s)), light(b));
        }
        case 16u: { return with_light(s, light(b)); }
        default: { return with_light(b, light(s)); }
    }
}

// pixel_filter.rs

fn to_hsv(c: vec3<f32>) -> vec3<f32> {
    let v = most3(c);
    let range = v - least3(c);
    if range <= 0.0 {
        return vec3(0.0, 0.0, v);
    }
    var h = 0.0;
    if v == c.x {
        h = (c.y - c.z) / range;
    } else if v == c.y {
        h = 2.0 + (c.z - c.x) / range;
    } else {
        h = 4.0 + (c.x - c.y) / range;
    }
    return vec3(wrapped(h / 6.0), range / v, v);
}
fn from_hsv(h: f32, s: f32, v: f32) -> vec3<f32> {
    let n = vec3(5.0, 3.0, 1.0) + h * 6.0;
    let k = n - 6.0 * floor(n / 6.0);
    return v - v * s * clamp(min(k, 4.0 - k), vec3(0.0), vec3(1.0));
}

// run.rs: the quick steps.

fn arithmetic(code: u32) -> f32 {
    let a = input(0u);
    let b = input(1u);
    switch code {
        case 0u: { return a + b; }
        case 1u: { return a - b; }
        case 2u: { return a * b; }
        case 3u: { return select(a / select(b, 1.0, b == 0.0), 0.0, b == 0.0); }
        case 4u: { return power(max(a, 0.0), b); }
        case 5u: { return min(a, b); }
        case 6u: { return max(a, b); }
        case 7u: { return 1.0 - a; }
        case 8u: { return abs(a); }
        case 9u: { return sqrt(max(a, 0.0)); }
        case 10u: { return sin(a); }
        case 11u: { return a - floor(a); }
        case 12u: { return floor(a); }
        case 13u: {
            if b == 0.0 {
                return 0.0;
            }
            return a - b * floor(a / b);
        }
        case 14u: { return f32(a > b); }
        default: { return f32(a < b); }
    }
}
fn map_range() -> f32 {
    let v = input(0u);
    let low = input(1u);
    let high = input(2u);
    let range = high - low;
    var t = 0.0;
    if abs(range) > 1.0e-9 {
        t = (v - low) / range;
    } else {
        t = f32(v >= high);
    }
    if other() != 0u {
        t = share(t);
    }
    if variant() != 0u {
        t = smooth_(t);
    }
    let from_ = input(3u);
    return from_ + (input(4u) - from_) * t;
}
fn stop_color(i: u32) -> vec3<f32> {
    let from_ = other() + i * 4u;
    return vec3(
        bitcast<f32>(words[from_ + 1u]),
        bitcast<f32>(words[from_ + 2u]),
        bitcast<f32>(words[from_ + 3u]),
    );
}
fn ramp() -> vec3<f32> {
    let v = input(0u);
    let count = variant();
    var after = 0u;
    var limit = count;
    while after < limit {
        let middle = after + (limit - after) / 2u;
        if bitcast<f32>(words[other() + middle * 4u]) <= v {
            after = middle + 1u;
        } else {
            limit = middle;
        }
    }
    if after == 0u {
        return stop_color(0u);
    }
    if after == count || seed() == 2u {
        return stop_color(after - 1u);
    }
    let low = bitcast<f32>(words[other() + (after - 1u) * 4u]);
    let high = bitcast<f32>(words[other() + after * 4u]);
    var t = (v - low) / (high - low);
    if seed() == 1u {
        t = smooth_(t);
    }
    let from_ = stop_color(after - 1u);
    return from_ + (stop_color(after) - from_) * t;
}
fn hue_saturation() -> vec3<f32> {
    let c = clamp(input3(0u), vec3(0.0), vec3(1.0));
    let seen = to_hsv(vec3(encode(c.x), encode(c.y), encode(c.z)));
    let hue = wrapped(seen.x + input(3u) / 360.0);
    let made = from_hsv(hue, share(seen.y * input(4u)), share(seen.z * input(5u)));
    return vec3(decode(made.x), decode(made.y), decode(made.z));
}
fn levels() -> f32 {
    let black = input(1u);
    let t = share((input(0u) - black) / max(input(2u) - black, 1.0e-3));
    let low = input(4u);
    return low + (input(5u) - low) * power(t, 1.0 / max(input(3u), 0.01));
}
fn mask_joined(blend: u32, below: f32, v: f32) -> f32 {
    switch blend {
        case 0u: { return v; }
        case 1u: { return below * v; }
        case 2u: { return min(below + v, 1.0); }
        case 3u: { return max(below - v, 0.0); }
        case 4u: { return max(below, v); }
        case 5u: { return min(below, v); }
        case 6u: { return below + v - below * v; }
        case 7u: {
            if below <= 0.5 {
                return 2.0 * below * v;
            }
            return 1.0 - 2.0 * (1.0 - below) * (1.0 - v);
        }
        default: { return abs(below - v); }
    }
}
fn quick(code: u32) {
    if code < 16u {
        put(0u, arithmetic(code));
        return;
    }
    switch code {
        case 16u: { put(0u, share(input(0u))); }
        case 17u: { put(0u, light(input3(0u))); }
        case 18u: { put(0u, (input(0u) + input(1u) + input(2u)) / 3.0); }
        case 19u: { put3(cross(input3(0u), input3(3u))); }
        case 20u: { put3(unit_or(input3(0u), vec3(0.0))); }
        case 21u: { put(0u, dot(input3(0u), input3(3u))); }
        case 22u: { put(0u, map_range()); }
        case 23u: {
            let a = input(1u);
            put(0u, a + (input(2u) - a) * share(input(0u)));
        }
        case 24u: {
            let above = clamp(input3(1u), vec3(0.0), vec3(1.0));
            let below = clamp(input3(4u), vec3(0.0), vec3(1.0));
            put3(below + (mixed(variant(), above, below) - below) * share(input(0u)));
        }
        case 25u: {
            let amount = share(input(0u));
            let below = input(1u);
            let above = input(2u);
            let soft = clamp(input(3u), 0.01, 1.0) * 0.5;
            let level = above + (amount * 2.0 - 1.0) * (1.0 + soft);
            let mask = smooth_((level - below) / (2.0 * soft) + 0.5);
            put(0u, mask);
            put(1u, below + (above - below) * mask);
        }
        case 26u: { put3(ramp()); }
        case 27u: { put3(hue_saturation()); }
        case 28u: { put(0u, levels()); }
        case 29u: {
            let r = units(scramble(bitcast<u32>(input(0u)) ^ 0x3C6EF372u));
            put3(from_hsv(r.x, 0.35 + 0.5 * r.y, 0.45 + 0.5 * r.z));
        }
        case 30u: {
            let p = input3(0u) - input3(3u);
            put3((param3(0u) * p.x + param3(3u) * p.y + param3(6u) * p.z) * param3(9u));
        }
        case 31u: {
            let below = input(0u);
            put(0u, below + (mask_joined(variant(), below, input(1u)) - below) * param(0u));
        }
        case 32u: {
            let direction = unit_or(input3(3u), vec3(0.0, 1.0, 0.0));
            let angle = clamp(input(6u), 0.0, 180.0) * (PI / 180.0);
            let rim = cos(angle);
            let width = max(share(input(7u)) * (1.0 - rim), 1.0e-4);
            put(0u, share((dot(input3(0u), direction) - rim) / width));
        }
        case 33u: {
            var to = param3(0u);
            if variant() != 0u {
                to = unit_or(to - input3(4u), vec3(0.0, 1.0, 0.0));
            }
            let wrap = input(3u);
            put(0u, share((dot(input3(0u), to) + wrap) / (1.0 + wrap)));
        }
        case 34u: {
            let c = cells3(input3(0u) / max(input(3u), 1.0e-6));
            put(0u, unit(hash(c.x, c.y, c.z, seed())));
        }
        default: {}
    }
}

@compute @workgroup_size(64)
fn quick_steps(@builtin(global_invocation_id) id: vec3<u32>) {
    here = id.x;
    if here >= job.texels {
        return;
    }
    for (var i = 0u; i < job.count; i++) {
        at = job.first + i * STEP;
        quick(words[at]);
    }
}

// run.rs: one step each.

@compute @workgroup_size(64)
fn warp(@builtin(global_invocation_id) id: vec3<u32>) {
    here = id.x;
    if here >= job.texels {
        return;
    }
    at = job.first;
    let p = input3(0u);
    var push = vec3(0.0);
    var q = p / max(input(5u), 1.0e-6);
    var strength = 1.0;
    var left = clamp(input(6u), 1.0, 6.0);
    while left > 0.0 {
        push += gradient3(q, seed()) * (strength * min(left, 1.0));
        q = q * 2.1 + 5.7;
        strength *= 0.5;
        left -= 1.0;
    }
    put3(p + push * input(4u));
}

@compute @workgroup_size(64)
fn noise(@builtin(global_invocation_id) id: vec3<u32>) {
    here = id.x;
    if here >= job.texels {
        return;
    }
    at = job.first;
    let size = max(input(4u), 1.0e-6);
    var p = input3(0u) / size;
    let distortion = input(8u);
    if distortion > 0.0 {
        p += gradient3(p * 0.9 + 3.1, seed() ^ 0xD157u) * distortion;
    }
    put(0u, layered(
        p, input(3u) / size, input(5u), share(input(6u)), clamp(input(7u), 1.1, 8.0),
        variant(), seed()
    ));
}

@compute @workgroup_size(64)
fn cell_pattern(@builtin(global_invocation_id) id: vec3<u32>) {
    here = id.x;
    if here >= job.texels {
        return;
    }
    at = job.first;
    let p = input3(0u) / max(input(3u), 1.0e-6);
    let found = cells(p, input(4u), variant(), other() != 0u, seed());
    put(0u, found.x);
    put(1u, found.y);
    put(2u, found.z);
    put(3u, found.w);
}

// The place seen along an axis: two coordinates across it, then along it.
fn last(p: vec3<f32>, axis: u32) -> vec3<f32> {
    if axis == 0u {
        return p.yzx;
    }
    if axis == 1u {
        return p.zxy;
    }
    return p;
}

fn streak_octave(size: f32, long: f32, seed: u32) -> f32 {
    let p = input3(0u);
    if variant() == 0u {
        let q = last(p, other());
        return gradient(vec3(q.x / size, q.y / size, q.z / long), seed);
    }
    if variant() == 1u {
        let q = last(p, other());
        let across = last(param3(0u), other());
        let around = TAU * max(across.x, across.y);
        let period = clamp(floor(around / long + 0.5), 3.0, 4096.0);
        let angle = (atan2(q.y, q.x) / TAU + 0.5) * period;
        let radius = length(q.xy);
        return gradient_round(vec3(q.z / size, radius / size, angle), seed, i32(period));
    }
    let steps = clamp(long / size * 1.5, 2.0, 24.0);
    let count = i32(ceil(steps));
    let step = input3(7u) * (size * 0.66);
    let start = p - step * (f32(count - 1) * 0.5);
    var sum = 0.0;
    for (var i = 0; i < count; i++) {
        sum += gradient((start + step * f32(i)) / size, seed);
    }
    return sum / sqrt(f32(count)) * 0.9;
}

@compute @workgroup_size(64)
fn streaks(@builtin(global_invocation_id) id: vec3<u32>) {
    here = id.x;
    if here >= job.texels {
        return;
    }
    at = job.first;
    let texel = input(3u);
    var sum = 0.0;
    var total = 0.0;
    var strength = 1.0;
    var size = max(input(4u), 1.0e-6);
    var long = max(max(input(5u), input(4u)), 1.0e-6);
    var left = clamp(input(6u), 1.0, 12.0);
    var name = seed();
    while left > 0.0 {
        let part = strength * min(left, 1.0);
        let shown = fade(size / max(texel, 1.0e-9));
        total += part;
        if shown > 0.0 {
            sum += part * shown * streak_octave(size, long, name);
        }
        size *= 0.5;
        long *= 0.62;
        strength *= 0.65;
        left -= 1.0;
        name += 0x51EDu;
    }
    put(0u, share(0.5 + sum / total * 0.95));
}

@compute @workgroup_size(64)
fn wood(@builtin(global_invocation_id) id: vec3<u32>) {
    here = id.x;
    if here >= job.texels {
        return;
    }
    at = job.first;
    let p = last(input3(0u), other());
    let texel = input(3u);
    let size = max(input(4u), 1.0e-6);
    let distortion = input(5u);
    let sharpness = input(6u);
    let slow = vec3(p.x, p.y, p.z * 0.12) / (size * 5.0);
    let bend = gradient3(slow, seed()) + gradient3(slow * 2.7 + 9.0, seed() ^ 3u) * 0.3;
    let off = p.xy + bend.xy * (size * 3.0 * distortion);
    let radius = length(off) / size + bend.z * distortion * 0.6;
    let ring = cell(radius);
    let t = inside(radius, ring);
    let soft = clamp(max(0.5 * (1.0 - sharpness), texel / size), 0.02, 0.5);
    let dark = smooth_(t / (1.0 - soft)) * (1.0 - smooth_((t - 1.0 + soft) / soft));
    let year = 0.65 + 0.35 * unit(hash(ring, 0, 0, seed()));
    let shown = fade(size / max(texel, 1.0e-9) * 0.5);
    let rings = 0.35 + (dark * year - 0.35) * shown;

    let fine = size * 0.06;
    let q = vec3(p.x / fine, p.y / fine, p.z / (fine * 45.0));
    let one = gradient(q, seed() ^ 0xF1Bu) * fade(fine / max(texel, 1.0e-9));
    let two = gradient(q * 0.37 + 4.0, seed() ^ 0xF1Cu) * fade(fine * 2.7 / max(texel, 1.0e-9));
    put(0u, share(rings));
    put(1u, share(0.5 + one * 0.45 + two * 0.45));
}

fn vein_line(q: vec3<f32>, thin: f32, texel: f32, seed: u32) -> f32 {
    let field = gradient(q, seed) + gradient(q * 2.3, seed ^ 7u) * 0.35;
    let width = max(max(thin, texel * 1.5), 1.0e-4);
    let near = max(1.0 - abs(field) / width, 0.0);
    return near * near;
}

@compute @workgroup_size(64)
fn veins(@builtin(global_invocation_id) id: vec3<u32>) {
    here = id.x;
    if here >= job.texels {
        return;
    }
    at = job.first;
    let size = max(input(4u), 1.0e-6);
    let p = input3(0u) / size;
    let texel = input(3u) / size;
    let detail = input(7u);
    let push = gradient3(p * 0.8, seed()) + gradient3(p * 2.1, seed() ^ 11u) * 0.45;
    let q = p + push * input(6u);
    let vary = layered(p * 0.9 + 21.0, texel, detail, 0.55, 2.05, SOFT, seed() ^ 21u);
    let wide = input(5u) * 0.35 * (0.15 + 1.5 * vary * vary);
    let main = vein_line(q, wide, texel, seed() ^ 1u);
    let fine = vein_line(q * 2.4 + 5.0, wide * 0.8, texel * 2.4, seed() ^ 2u) * 0.6;
    let clouds = layered(q * 0.7, texel * 0.7, detail, 0.55, 2.05, SOFT, seed() ^ 31u);
    put(0u, share(max(main, fine * smooth_(vary * 2.0 - 0.5))));
    put(1u, clouds);
}

@compute @workgroup_size(64)
fn stripes(@builtin(global_invocation_id) id: vec3<u32>) {
    here = id.x;
    if here >= job.texels {
        return;
    }
    at = job.first;
    let size = max(input(4u), 1.0e-6);
    let p = input3(0u) / size;
    let texel = input(3u) / size;
    let balance = input(5u);
    var push = 0.0;
    if input(6u) > 0.0 {
        push = gradient(p * 0.7, seed()) * input(6u);
    }
    let place = last(p, other()).z + push;
    let t = inside(place, cell(place));
    let shown = fade(0.5 / max(texel, 1.0e-9));
    if variant() == 3u {
        let from_middle = balance * 0.5 - abs(t - 0.5);
        put(0u, share(from_middle / max(texel, 1.0e-6) + 0.5) * shown + balance * (1.0 - shown));
        return;
    }
    var v = t;
    if variant() == 0u {
        v = 0.5 - 0.5 * cos(t * TAU);
    } else if variant() == 1u {
        v = 1.0 - abs(t * 2.0 - 1.0);
    }
    put(0u, 0.5 + (v - 0.5) * shown);
}

fn least(v: f32) -> f32 {
    return max(v, 1.0e-6);
}
fn checker_side(v: f32, soft: f32) -> f32 {
    let i = cell(v);
    let t = inside(v, i);
    let far = min(min(t, 1.0 - t) / soft + 0.5, 1.0) * 2.0 - 1.0;
    return select(-far, far, (i & 1) == 0);
}
fn on_plane(p: vec2<f32>, side: u32) -> vec2<f32> {
    let texel = input(6u);
    let name = seed() + side * 101u;
    let a = input(7u);
    let b = input(8u);
    let c = input(9u);
    let d = input(10u);
    let e = input(11u);
    let f = input(12u);
    switch variant() {
        case 0u: {
            let q = p / least(a);
            let soft = clamp(texel / least(a), 1.0e-4, 0.5);
            return vec2(0.5 + 0.5 * checker_side(q.x, soft) * checker_side(q.y, soft), 0.0);
        }
        case 1u: { return bricks(p, texel, vec2(least(a), least(b)), c, d, e, f, name); }
        case 2u: { return bricks(p, texel, vec2(least(a)), b, c, 0.0, 0.0, name); }
        case 3u: { return hexagons(p, texel, least(a), b, c, name); }
        case 4u: {
            return dots(p, texel, least(a), share(b) * 0.5, share(c), share(d), share(e), name);
        }
        default: {
            let angle = d * (PI / 180.0);
            return vec2(scratches(p, texel, least(a), least(b), c, angle, e, f, name), 0.0);
        }
    }
}
// Y is up in both views from the side, so that rows of bricks stay level.
fn view(p: vec3<f32>, axis: u32) -> vec2<f32> {
    if axis == 0u {
        return p.zy;
    }
    if axis == 1u {
        return p.xz;
    }
    return p.xy;
}

@compute @workgroup_size(64)
fn plane(@builtin(global_invocation_id) id: vec3<u32>) {
    here = id.x;
    if here >= job.texels {
        return;
    }
    at = job.first;
    let p = input3(0u);
    var found = vec2(0.0);
    if other() == 4u {
        found = on_plane(p.xy, 0u);
    } else if other() > 0u {
        found = on_plane(view(p, other() - 1u), 0u);
    } else {
        // From all sides, the three views blend where the surface turns.
        let n = abs(input3(3u));
        let n4 = n * n * n * n;
        let raised = n4 * n4 * n4;
        let weights = raised / max(raised.x + raised.y + raised.z, 1.0e-9);
        var sum = 0.0;
        var total = 0.0;
        var most = 0.0;
        for (var axis = 0u; axis < 3u; axis++) {
            let weight = select(select(weights.z, weights.y, axis == 1u), weights.x, axis == 0u);
            if weight < 0.02 {
                continue;
            }
            let seen = on_plane(view(p, axis), axis);
            sum += seen.x * weight;
            total += weight;
            // A piece has one number, never a mixture of two.
            if weight > most {
                most = weight;
                found.y = seen.y;
            }
        }
        if total > 0.0 {
            found.x = sum / total;
        } else {
            found = on_plane(p.xy, 2u);
        }
    }
    put(0u, found.x);
    put(1u, found.y);
}

@compute @workgroup_size(64)
fn patches(@builtin(global_invocation_id) id: vec3<u32>) {
    here = id.x;
    if here >= job.texels {
        return;
    }
    at = job.first;
    let p = input3(0u) / max(input(3u), 1.0e-6);
    let n = brush_noise(p + 7.0) * 0.65 + brush_noise(p * 2.7 + 3.0) * 0.35;
    put(0u, share((n - 0.5) * 1.7 + 0.5));
}

@compute @workgroup_size(64)
fn mask_shape(@builtin(global_invocation_id) id: vec3<u32>) {
    here = id.x;
    if here >= job.texels {
        return;
    }
    at = job.first;
    let value = input(3u);
    let threshold = 1.0 - param(0u);
    let width = 1.0 - param(1u) * 0.96;
    let breakup = param(2u);
    let present = share(value * 20.0);
    var rough = 0.0;
    if breakup > 0.0 {
        let q = input3(0u) / param(3u);
        rough = brush_noise(q + 19.0) * 0.6 + brush_noise(q * 3.1) * 0.4 - 0.5;
    }
    let v = value + rough * breakup * 1.2 * present;
    let t = threshold * (1.0 + width) - width * 0.5;
    let k = smooth_((v - t) / max(width, 0.02) + 0.5) * present;
    put(0u, select(k, 1.0 - k, variant() != 0u));
}

// Whatever a graph calculates, what reaches the layer is a number.
fn finite(v: f32) -> f32 {
    if (bitcast<u32>(v) & 0x7f800000u) == 0x7f800000u {
        return 0.0;
    }
    return v;
}

@compute @workgroup_size(64)
fn finish(@builtin(global_invocation_id) id: vec3<u32>) {
    here = id.x;
    if here >= job.texels {
        return;
    }
    at = job.first;
    made[here] = vec4(
        pack2x16unorm(vec2(finite(input(0u)), finite(input(1u)))),
        pack2x16unorm(vec2(finite(input(2u)), finite(input(3u)))),
        pack2x16unorm(vec2(finite(input(4u)), finite(input(6u)))),
        bitcast<u32>(finite(input(5u))),
    );
}
