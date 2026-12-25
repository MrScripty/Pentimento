// Measurements that follow rays through an object.
//
// This says the same as `bake.rs` and `surface_mesh.rs` in `painting`, which decide in
// case of doubt. `measure.rs` there describes the tree of boxes and the probes.

struct Task {
    // Points to measure, the first of them, and all texels there are.
    count: u32,
    first: u32,
    texels: u32,
    // Whether each point is a probe, which knows its texel.
    probes: u32,
    reach: f32,
    clearance: f32,
    wide: f32,
    cell: f32,
    scale: vec3<f32>,
    slots: u32,
    to: vec3<f32>,
    near: u32,
}

@group(0) @binding(0) var<uniform> task: Task;
// Three lanes each, one behind the other.
@group(0) @binding(3) var<storage, read> places: array<f32>;
@group(0) @binding(4) var<storage, read> normals: array<f32>;
@group(0) @binding(7) var<storage, read_write> found: array<f32>;

// For rays.
@group(0) @binding(1) var<storage, read> boxes: array<vec4<u32>>;
@group(0) @binding(2) var<storage, read> corners: array<vec4<f32>>;
@group(0) @binding(5) var<storage, read> flats: array<f32>;
// The texel of each probe, or the size of each texel as the bits of a number.
@group(0) @binding(6) var<storage, read> extras: array<u32>;

// For the blend between probes.
@group(0) @binding(1) var<storage, read> cells: array<i32>;
@group(0) @binding(2) var<storage, read> probe_places: array<vec4<f32>>;
@group(0) @binding(5) var<storage, read> probe_normals: array<vec4<f32>>;
@group(0) @binding(6) var<storage, read> probe_values: array<f32>;

const TAU: f32 = 6.2831853;
const NONE: f32 = -1.0;

fn place(i: u32) -> vec3<f32> {
    return vec3(places[i], places[i + task.texels], places[i + 2u * task.texels]);
}
fn normal(i: u32) -> vec3<f32> {
    return vec3(normals[i], normals[i + task.texels], normals[i + 2u * task.texels]);
}
fn flat_normal(i: u32) -> vec3<f32> {
    return vec3(flats[i], flats[i + task.texels], flats[i + 2u * task.texels]);
}

fn scramble(v: u32) -> u32 {
    var h = v;
    h ^= h >> 15u;
    h *= 0x2C1B3C6Du;
    h ^= h >> 12u;
    h *= 0x297A2D39u;
    return h ^ (h >> 15u);
}
fn unit(h: u32) -> f32 {
    return f32(h >> 8u) / 16777216.0;
}

struct Pair {
    a: vec3<f32>,
    b: vec3<f32>,
}
// Two directions across a unit vector.
fn across(n: vec3<f32>) -> Pair {
    let sign_ = select(1.0, -1.0, (bitcast<u32>(n.z) >> 31u) == 1u);
    let a = -1.0 / (sign_ + n.z);
    let b = n.x * n.y * a;
    return Pair(
        vec3(1.0 + sign_ * n.x * n.x * a, sign_ * b, -sign_ * n.x),
        vec3(b, sign_ + n.y * n.y * a, -n.y),
    );
}

// Where a ray enters a box, or `NONE`.
fn entry(at: u32, origin: vec3<f32>, inverse: vec3<f32>, most: f32) -> f32 {
    let a = (bitcast<vec3<f32>>(boxes[at * 2u].xyz) - origin) * inverse;
    let b = (bitcast<vec3<f32>>(boxes[at * 2u + 1u].xyz) - origin) * inverse;
    let low = min(a, b);
    let high = max(a, b);
    let near = max(max(low.x, low.y), max(low.z, 0.0));
    let far = min(min(high.x, high.y), min(high.z, most));
    return select(NONE, near, near <= far * 1.000001 + 1.0e-30);
}

// Way to a triangle along a ray, or `NONE`.
fn meets(first: u32, origin: vec3<f32>, direction: vec3<f32>) -> f32 {
    let p = corners[first].xyz;
    let a = p - origin;
    let e1 = corners[first + 1u].xyz - p;
    let e2 = corners[first + 2u].xyz - p;
    let n = cross(e1, e2);
    let determinant = -dot(direction, n);
    if abs(determinant) <= 1.0e-7 * length(direction) * length(n) {
        return NONE;
    }
    let inverse = 1.0 / determinant;
    let t = -dot(a, n) * inverse;
    let c = cross(direction, a);
    let u = dot(e2, c) * inverse;
    let v = -dot(e1, c) * inverse;
    if t <= 0.0 || u < -1.0e-6 || v < -1.0e-6 || u + v > 1.000001 {
        return NONE;
    }
    return t;
}

// Way to the first triangle within `reach`, or to any if `any_`. `NONE` without one.
fn follow(from_: vec3<f32>, to: vec3<f32>, reach: f32, any_: bool) -> f32 {
    let origin = from_ / task.scale;
    let direction = to / task.scale;
    // A ray along a side of a box must not multiply nothing by infinity.
    let tiny = vec3(1.0e-20);
    let inverse = 1.0 / select(direction, tiny, abs(direction) < tiny);
    var stack: array<u32, 40>;
    var count = 1u;
    stack[0] = 0u;
    var limit = reach;
    var best = NONE;
    if entry(0u, origin, inverse, limit) == NONE {
        return NONE;
    }
    while count > 0u {
        count--;
        let at = stack[count];
        let start = boxes[at * 2u].w;
        let triangles = boxes[at * 2u + 1u].w;
        if triangles > 0u {
            for (var i = start; i < start + triangles; i++) {
                let t = meets(i * 3u, origin, direction);
                if t != NONE && t < limit {
                    limit = t;
                    best = t;
                    if any_ {
                        return t;
                    }
                }
            }
            continue;
        }
        let a = entry(at + 1u, origin, inverse, limit);
        let b = entry(start, origin, inverse, limit);
        // The nearer half first, so that the farther one is usually left out.
        let first = a != NONE && (b == NONE || a <= b);
        if a != NONE && b != NONE {
            stack[count] = select(at + 1u, start, first);
            count++;
        }
        if a != NONE || b != NONE {
            stack[count] = select(start, at + 1u, first);
            count++;
        }
        if count > 38u {
            return best;
        }
    }
    return best;
}

// One of `rays` directions around `n`, more of them the closer to it.
fn around(n: vec3<f32>, pair: Pair, shift: vec2<f32>, i: u32, rays: u32) -> vec3<f32> {
    let u = fract((f32(i) + 0.5) / f32(rays) + shift.x);
    let v = fract(f32(reverseBits(i)) / 4294967296.0 + shift.y);
    let wide = sqrt(u);
    let turn = v * TAU;
    return normalize(
        pair.a * (cos(turn) * wide) + pair.b * (sin(turn) * wide) + n * sqrt(max(1.0 - u, 0.0))
    );
}
fn shift_of(name: u32) -> vec2<f32> {
    let h = scramble((name * 0x9E3779B1u) ^ 0x12345678u);
    return vec2(unit(h), unit(scramble(h)));
}

fn texel_of(i: u32) -> u32 {
    if task.probes != 0u {
        return extras[i];
    }
    return i;
}

@compute @workgroup_size(64)
fn occlusion(@builtin(global_invocation_id) id: vec3<u32>) {
    if id.x >= task.count {
        return;
    }
    let i = task.first + id.x;
    let texel = texel_of(i);
    let n = normal(texel);
    let flat_ = flat_normal(texel);
    let from_ = place(texel) + flat_ * task.clearance;
    let pair = across(n);
    let shift = shift_of(i);
    var hidden = 0.0;
    for (var ray = 0u; ray < 64u; ray++) {
        var d = around(n, pair, shift, ray, 64u);
        let below = dot(d, flat_);
        if below < 0.0 {
            d -= flat_ * (2.0 * below);
        }
        let t = follow(from_, d, task.reach, false);
        if t != NONE {
            hidden += 1.0 - t / task.reach;
        }
    }
    let v = clamp(hidden / 64.0 * 1.35, 0.0, 1.35) / 1.35;
    found[i] = 1.0 - pow(max(1.0 - v, 0.0), 1.35);
}

@compute @workgroup_size(64)
fn thickness(@builtin(global_invocation_id) id: vec3<u32>) {
    if id.x >= task.count {
        return;
    }
    let i = task.first + id.x;
    let texel = texel_of(i);
    let n = -normal(texel);
    let flat_ = flat_normal(texel);
    let from_ = place(texel) - flat_ * task.clearance;
    let pair = across(n);
    let shift = shift_of(i);
    var sum = 0.0;
    for (var ray = 0u; ray < 32u; ray++) {
        var d = around(n, pair, shift, ray, 32u);
        let above = dot(d, flat_);
        if above > 0.0 {
            d -= flat_ * (2.0 * above);
        }
        let t = follow(from_, d, task.reach, false);
        sum += select(t / task.reach, 1.0, t == NONE);
    }
    found[i] = sum / 32.0;
}

fn smooth_(v: f32) -> f32 {
    let t = clamp(v, 0.0, 1.0);
    return t * t * (3.0 - 2.0 * t);
}

struct Beam {
    from_: vec3<f32>,
    to: vec3<f32>,
    way: f32,
    flat_: vec3<f32>,
    facing: f32,
    texel: f32,
    turn: f32,
    light: Pair,
    surface: Pair,
}
fn open_(beam: Beam, ray: u32, rays: u32) -> f32 {
    let turn = TAU * (f32(ray) * 0.618034 + beam.turn);
    let out = sqrt(f32(ray) / f32(rays - 1u));
    let c = cos(turn);
    let s = sin(turn);
    let d = normalize(beam.to + (beam.light.a * c + beam.light.b * s) * (out * task.wide));
    let start = beam.from_ + (beam.surface.a * s - beam.surface.b * c) * (out * beam.texel);
    if dot(d, beam.flat_) <= 0.0 {
        return smooth_(beam.facing / 0.1);
    }
    return select(0.0, 1.0, follow(start, d, beam.way, true) == NONE);
}

@compute @workgroup_size(64)
fn shadow(@builtin(global_invocation_id) id: vec3<u32>) {
    if id.x >= task.count {
        return;
    }
    let i = task.first + id.x;
    let at = place(i);
    let flat_ = flat_normal(i);
    var to = task.to;
    var way = 3.0e38;
    if task.near != 0u {
        let whole = task.to - at;
        way = length(whole);
        to = select(vec3(0.0, 1.0, 0.0), whole / max(way, 1.0e-30), way > 0.0);
    }
    let facing = dot(normal(i), to);
    if facing <= 0.0 {
        found[i] = 0.0;
        return;
    }
    let clearance = task.clearance * 2.0;
    let beam = Beam(
        at + flat_ * clearance + to * (clearance * 0.5),
        to,
        way,
        flat_,
        facing,
        bitcast<f32>(extras[i]) * 0.5,
        unit(scramble(i)),
        across(to),
        across(flat_),
    );
    var few = 0.0;
    for (var ray = 0u; ray < 5u; ray++) {
        few += open_(beam, ray, 5u);
    }
    if few == 0.0 || few == 5.0 {
        found[i] = few / 5.0;
        return;
    }
    var sum = 0.0;
    for (var ray = 0u; ray < 24u; ray++) {
        sum += open_(beam, ray, 24u);
    }
    found[i] = sum / 24.0;
}

fn hash(c: vec3<i32>) -> u32 {
    return scramble(
        (bitcast<u32>(c.x) * 0x9E3779B1u) ^ (bitcast<u32>(c.y) * 0x85EBCA77u)
            ^ (bitcast<u32>(c.z) * 0xC2B2AE3Du)
    );
}
// The probes of a cell: the first and the one after the last.
fn probes_in(c: vec3<i32>) -> vec2<u32> {
    var at = hash(c) & (task.slots - 1u);
    for (var i = 0u; i < task.slots; i++) {
        let slot = at * 5u;
        if cells[slot + 4u] == 0 {
            break;
        }
        if cells[slot] == c.x && cells[slot + 1u] == c.y && cells[slot + 2u] == c.z {
            return vec2(u32(cells[slot + 3u]), u32(cells[slot + 4u]));
        }
        at = (at + 1u) & (task.slots - 1u);
    }
    return vec2(0u);
}

// The average of the probes near each texel that face the same way.
@compute @workgroup_size(64)
fn blend(@builtin(global_invocation_id) id: vec3<u32>) {
    if id.x >= task.count {
        return;
    }
    let i = task.first + id.x;
    let at = place(i);
    let n = normal(i);
    let here = vec3<i32>(floor(at / task.cell));
    var sum = 0.0;
    var total = 0.0;
    var least = 3.0e38;
    var nearest = 0.0;
    for (var k = 0; k < 27; k++) {
        let range = probes_in(here + vec3(k % 3 - 1, k / 3 % 3 - 1, k / 9 - 1));
        for (var p = range.x; p < range.y; p++) {
            let to = probe_places[p].xyz - at;
            let far = dot(to, to);
            let alike = dot(probe_normals[p].xyz, n);
            let close = 1.0 - far / (task.cell * task.cell);
            if close > 0.0 && alike > 0.0 {
                let weight = close * close * alike * alike * alike * alike;
                sum += probe_values[p] * weight;
                total += weight;
            }
            if far * (2.0 - alike) < least {
                least = far * (2.0 - alike);
                nearest = probe_values[p];
            }
        }
    }
    found[i] = select(nearest, sum / total, total > 1.0e-6);
}
