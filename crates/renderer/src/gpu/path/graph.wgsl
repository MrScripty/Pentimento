// What the nodes of material graphs do, as on the processor in materialx. Functions for
// each graph follow, which materialx/card.rs writes.
const GRAPHS = true;
const EPSILON = 1.1920929e-7;
const LUMINANCE = vec3f(0.2722287, 0.6740818, 0.0536895);

// Numbers without a meaning become zero, so a division by zero stays where it is.
fn finite(v: vec4f) -> vec4f {
    let bits = bitcast<vec4u>(v) & vec4u(0x7f800000u);
    return select(v, vec4f(0.0), bits == vec4u(0x7f800000u));
}

fn over(a: vec4f, b: vec4f) -> vec4f {
    return select(a / b, vec4f(0.0), b == vec4f(0.0));
}

fn signum(v: vec4f) -> vec4f {
    return select(vec4f(1.0), vec4f(-1.0), v < vec4f(0.0));
}

// Away from zero at one half.
fn rounded(v: vec4f) -> vec4f {
    return sign(v) * floor(abs(v) + 0.5);
}

fn power(a: vec4f, b: vec4f) -> vec4f {
    let size = exp2(clamp(log2(max(abs(a), vec4f(1e-38))) * b, vec4f(-149.0), vec4f(127.99)));
    let whole_number = floor(b) == b;
    let odd = floor(b * 0.5) * 2.0 != b;
    let negative = select(vec4f(0.0), select(size, -size, odd), whole_number);
    let at_zero = select(vec4f(0.0), vec4f(1.0), b == vec4f(0.0));
    return select(select(negative, size, a > vec4f(0.0)), at_zero, a == vec4f(0.0));
}

// The endless power of a root of nothing leaves only one.
fn root(a: vec4f, b: vec4f) -> vec4f {
    return select(power(a, over(vec4f(1.0), b)), select(vec4f(0.0), vec4f(1.0), a == vec4f(1.0)), b == vec4f(0.0));
}

fn angle_of(y: vec4f, x: vec4f) -> vec4f {
    return select(atan2(y, x), vec4f(0.0), (x == vec4f(0.0)) & (y == vec4f(0.0)));
}

fn remainder(v: f32, m: f32) -> f32 {
    return v - m * floor(v / m);
}

fn unit_or_zero(v: vec3f) -> vec3f {
    let size = dot(v, v);
    return select(vec3f(0.0), v / sqrt(size), size > 0.0);
}

fn unit4(v: vec4f) -> vec4f {
    let size = dot(v, v);
    return select(vec4f(0.0), v / sqrt(size), size > 0.0);
}

fn ease(x: vec4f, a: vec4f, b: vec4f) -> vec4f {
    let step = select(vec4f(0.0), vec4f(1.0), x > a);
    let p = select(clamp((x - a) / (b - a), vec4f(0.0), vec4f(1.0)), step, a == b);
    return p * p * (3.0 - 2.0 * p);
}

fn spun(p: vec2f, angle: f32) -> vec2f {
    let s = sin(angle);
    let c = cos(angle);
    return vec2f(p.x * c - p.y * s, p.x * s + p.y * c);
}

fn turn_around(v: vec4f, around: vec3f, angle: f32) -> vec4f {
    let size = dot(around, around);
    if size == 0.0 { return v; }
    let axis = around / sqrt(size);
    let c = cos(angle);
    return vec4f(v.xyz * c + cross(axis, v.xyz) * sin(angle) + axis * dot(axis, v.xyz) * (1.0 - c), 0.0);
}

fn bend(i: vec4f, n: vec4f, eta: f32) -> vec4f {
    let d = dot(i, n);
    let k = 1.0 - eta * eta * (1.0 - d * d);
    if k < 0.0 { return vec4f(0.0); }
    return i * eta - n * (eta * d + sqrt(k));
}

// Whole numbers keep all bits in two halves.
fn whole(v: vec4f) -> i32 {
    return (i32(v.y) << 16u) | i32(v.z);
}

fn packed(v: i32) -> vec4f {
    return vec4f(f32(v), f32(v >> 16u), f32(v & 0xffff), 0.0);
}

fn rgb_to_hsv(c: vec4f) -> vec4f {
    let v = max(c.x, max(c.y, c.z));
    let d = v - min(c.x, min(c.y, c.z));
    if d <= 0.0 || v <= 0.0 { return vec4f(0.0, 0.0, v, c.w); }
    var h = 4.0 + (c.x - c.y) / d;
    if v == c.x { h = (c.y - c.z) / d; } else if v == c.y { h = 2.0 + (c.z - c.x) / d; }
    return vec4f(remainder(h / 6.0, 1.0), d / v, v, c.w);
}

fn hsv_to_rgb(c: vec4f) -> vec4f {
    let h = remainder(c.x, 1.0) * 6.0;
    let rgb = clamp(abs(vec3f(h) - vec3f(3.0, 2.0, 4.0)) * vec3f(1.0, -1.0, -1.0) + vec3f(-1.0, 2.0, 2.0), vec3f(0.0), vec3f(1.0));
    return vec4f(c.z * mix(vec3f(1.0), rgb, c.y), c.w);
}

fn adjust_hue(c: vec4f, hue: f32, saturation: f32) -> vec4f {
    var hsv = rgb_to_hsv(c);
    hsv.x += hue;
    let color = hsv_to_rgb(hsv).xyz;
    return vec4f(mix(vec3f(dot(color, LUMINANCE)), color, saturation), c.w);
}

fn adjust_hsv(c: vec4f, by: vec4f) -> vec4f {
    let h = rgb_to_hsv(c);
    return hsv_to_rgb(vec4f(h.x + by.x, h.y * by.y, h.z * by.z, h.w));
}

fn over_disjoint(f: vec4f, b: vec4f, share: f32) -> vec4f {
    var both = f + b;
    if f.w + b.w > 1.0 {
        if abs(b.w) < EPSILON { both = vec4f(0.0, 0.0, 0.0, 1.0); } else { both = vec4f((f + b * ((1.0 - f.w) / b.w)).xyz, 1.0); }
    }
    return mix(b, both, share);
}

fn under_coat(color: vec4f, coat_ior: f32, share: f32) -> vec4f {
    let eta = max(coat_ior, 1.0);
    let root = (eta - 1.0) / (eta + 1.0);
    let k = 1.0 - (1.0 - root * root) / (eta * eta);
    let relative = (1.0 - k) / max(1.0 - k * color, vec4f(EPSILON));
    return mix(vec4f(1.0), relative, clamp(share, 0.0, 1.0));
}

fn around_globe(d: vec3f, turn: f32) -> vec4f {
    let longitude = 0.5 - angle_of(vec4f(d.x), vec4f(d.z)).x / TAU + turn / 360.0;
    return vec4f(longitude, 0.5 + asin(clamp(d.y, -1.0, 1.0)) / PI, 0.0, 0.0);
}

fn three_sides(normal: vec3f, soft: f32) -> vec4f {
    let n = abs(normal);
    let sum = n.x + n.y + n.z;
    if sum == 0.0 { return vec4f(0.0); }
    let p = power(vec4f(n / sum, 0.0), vec4f(1.0 / clamp(soft, 0.03, 1.0))).xyz;
    return vec4f(p / (p.x + p.y + p.z), 0.0);
}

fn ramp_place(p: vec2f, mode: f32) -> f32 {
    let v = p - 0.5;
    switch u32(max(mode, 0.0)) {
        case 0u: { return p.x; }
        case 1u: { return angle_of(vec4f(v.y), vec4f(v.x)).x / TAU + 0.5; }
        case 2u: { return length(v) * 1.414; }
        case 3u: { return max(abs(v.x), abs(v.y)) * 2.0; }
        default: { return 0.0; }
    }
}

fn gradient(x: f32, start: f32, end: f32, a: vec4f, b: vec4f, before: vec4f, method: f32, past: bool) -> vec4f {
    if past || x <= start { return before; }
    var t = 1.0;
    if x < end { t = (x - start) / (end - start); }
    switch u32(max(method, 0.0)) {
        case 0u: { return mix(a, b, t); }
        case 1u: { return mix(a, b, t * t * (3.0 - 2.0 * t)); }
        case 2u: { return select(b, a, x < end); }
        default: { return vec4f(0.0); }
    }
}

// Noise on a lattice, after the GLSL of MaterialX 1.39.
fn rotate(v: u32, by: u32) -> u32 {
    return (v << by) | (v >> (32u - by));
}

fn lattice(p: vec3f, volume: bool, channel: i32) -> u32 {
    var keys = vec4u(bitcast<u32>(i32(p.x)), bitcast<u32>(i32(p.y)), 0u, 0u);
    var n = 2u;
    if volume { keys.z = bitcast<u32>(i32(p.z)); n = 3u; }
    if channel >= 0 { keys[n] = u32(channel); n++; }
    var s = vec3u(0xdeadbeefu + 13u + 4u * n) + keys.xyz;
    if n == 4u {
        var first = array<u32, 6>(4u, 6u, 8u, 16u, 19u, 4u);
        for (var i = 0u; i < 6u; i++) {
            let a = i % 3u;
            let c = (i + 2u) % 3u;
            s[a] = (s[a] - s[c]) ^ rotate(s[c], first[i]);
            s[c] += s[(i + 1u) % 3u];
        }
        s.x += keys.w;
    }
    var last = array<u32, 7>(14u, 11u, 25u, 16u, 4u, 14u, 24u);
    for (var i = 0u; i < 7u; i++) {
        let a = (i + 2u) % 3u;
        let b = s[(i + 1u) % 3u];
        s[a] = (s[a] ^ b) - rotate(b, last[i]);
    }
    return s.z;
}

fn cell(p: vec3f, volume: bool) -> f32 {
    return f32(lattice(floor(p), volume, -1)) / 4294967296.0;
}

fn cell_vector(p: vec3f, volume: bool) -> vec3f {
    var v = vec3f(0.0);
    for (var i = 0; i < 3; i++) { v[i] = f32(lattice(floor(p), volume, i)) / 4294967296.0; }
    return v;
}

fn slope(seed: u32, d: vec3f, volume: bool) -> f32 {
    let h = seed & 15u;
    var u = select(d.y, d.x, (h & 4u) == 0u);
    var v = 2.0 * select(d.x, d.y, (h & 4u) == 0u);
    if volume {
        u = select(d.y, d.x, h < 8u);
        v = d.z;
        if h < 4u { v = d.y; } else if h == 12u || h == 14u { v = d.x; }
    }
    return select(-u, u, (h & 1u) == 0u) + select(-v, v, (h & 2u) == 0u);
}

fn perlin(p: vec3f, volume: bool, channels: u32) -> vec3f {
    let base = floor(p);
    let d = p - base;
    let fade = d * d * d * (d * (d * 6.0 - 15.0) + 10.0);
    var sum = vec3f(0.0);
    for (var corner = 0u; corner < select(4u, 8u, volume); corner++) {
        let offset = vec3f(f32(corner & 1u), f32((corner >> 1u) & 1u), f32(corner >> 2u));
        let w = vec3f(1.0) - abs(fade - offset);
        let weight = w.x * w.y * select(1.0, w.z, volume);
        let seed = lattice(base + offset, volume, -1);
        for (var i = 0u; i < min(channels, 3u); i++) {
            sum[i] += weight * slope(seed >> (i * 8u), d - offset, volume);
        }
    }
    return sum * select(0.6616, 0.982, volume);
}

fn noise_field(p: vec3f, volume: bool, channels: u32, octaves: u32, lacunarity: f32, diminish: f32, fractal: bool) -> vec4f {
    // One channel reads the field elsewhere.
    var lane = -1;
    if channels == 4u { lane = 3; } else if fractal && channels == 2u { lane = 1; }
    var a = p;
    var b = p + select(vec3f(19.0, 73.0, 29.0), vec3f(19.0, 193.0, 17.0), fractal);
    var weight = 1.0;
    var sum = vec4f(0.0);
    for (var i = 0u; i < octaves; i++) {
        if any(abs(a) > vec3f(3e38)) || abs(weight) > 3e38 { break; }
        var v = vec4f(perlin(a, volume, select(u32(lane), channels, lane < 0)), 0.0);
        if lane >= 0 { v[lane] = perlin(b, volume, 1u).x; }
        sum += v * weight;
        a *= lacunarity;
        b *= lacunarity;
        weight *= diminish;
    }
    return sum;
}

fn worley(p: vec3f, jitter: f32, volume: bool, solid: bool, scalar: bool) -> vec4f {
    let base = floor(p);
    let local = p - base;
    var nearest = vec3f(FAR);
    var value = vec3f(0.0);
    for (var i = 0; i < select(9, 27, volume); i++) {
        let offset = vec3f(f32((i / 3) % 3 - 1), f32(i % 3 - 1), select(0.0, f32(i / 9 - 1), volume));
        var delta = offset + 0.5 + jitter * (cell_vector(base + offset, volume) - 0.5) - local;
        if !volume { delta.z = 0.0; }
        let d = dot(delta, delta);
        if d < nearest.x {
            value = p + delta;
            nearest = vec3f(d, nearest.xy);
        } else if d < nearest.y {
            nearest = vec3f(nearest.x, d, nearest.y);
        } else if d < nearest.z {
            nearest.z = d;
        }
    }
    if !solid { return vec4f(sqrt(nearest), 0.0); }
    if scalar { return vec4f(cell(value, volume)); }
    return vec4f(cell_vector(value, volume), 0.0);
}

fn unified_noise(at: vec3f, volume: bool, jitter: f32, mode: f32, style: f32, octaves: u32, lacunarity: f32, diminish: f32) -> vec4f {
    let kind = u32(max(mode, 0.0));
    if kind == 2u { return vec4f(worley(at, jitter, volume, style == 1.0, true).x); }
    let angle = (jitter - 1.0) * 90000.0;
    var p = at;
    if volume {
        p = turn_around(vec4f(at, 0.0), vec3f(0.1, 1.0, 0.0), -radians(angle)).xyz;
    } else if kind == 3u {
        p.z = angle;
    } else {
        p = vec3f(spun(at.xy, -radians(angle)), 0.0);
    }
    switch kind {
        case 0u: { return vec4f(0.5 * noise_field(p, volume, 1u, 1u, 1.0, 1.0, false).x + 0.5); }
        case 1u: { return vec4f(cell(p, volume)); }
        case 3u: { return vec4f(noise_field(p, true, 1u, octaves, lacunarity, diminish, true).x); }
        default: { return vec4f(0.0); }
    }
}

// Shapes, in the order of materialx/patterns.rs.
const ROW_HEIGHT = 0.866025;

fn within(shape: u32, at: vec2f, size: f32) -> bool {
    let p = abs(at);
    let most = max(p.x, p.y);
    switch shape {
        case 0u: { return dot(p, p) <= size * size; }
        case 1u: {
            let near = most * 2.0 - abs(size);
            let far = min(p.x, p.y) * 2.0;
            return near * near + far * far <= size * size;
        }
        case 2u: { return max(p.x, p.x * 0.5 + p.y * ROW_HEIGHT) <= size; }
        case 3u: { return most > 1.0 - size; }
        default: { return abs(p.x - p.y) * 0.70710678 <= size; }
    }
}

fn pattern(shape: u32, at: vec2f, size: f32, tiled: bool, staggered: bool) -> vec4f {
    var p = at;
    var inside = false;
    if !tiled {
        inside = within(shape, p, size);
    } else if !staggered || shape > 2u {
        if staggered && remainder(p.y, 2.0) > 1.0 { p.x += 0.5; }
        inside = within(shape, (p - floor(p)) * 2.0 - 1.0, size);
    } else {
        let height = select(ROW_HEIGHT, 0.5, shape == 1u);
        if remainder(p.y, 2.0 * height) > height { p.x += 0.5; }
        let x = remainder(p.x, 1.0);
        let y = remainder(p.y, height);
        inside = within(shape, vec2f(min(x, 1.0 - x), y), size * 0.5)
            || within(shape, vec2f(x - 0.5, height - y), size * 0.5);
    }
    return vec4f(select(0.0, 1.0, inside));
}

fn near_line(point: vec4f, segment: vec4f, radius: vec4f) -> vec4f {
    let d = segment.xy;
    let size = dot(d, d);
    var nearest = vec2f(0.0);
    if size > 0.0 { nearest = d * clamp(dot(point.xy, d) / size, 0.0, 1.0); }
    return vec4f(select(0.0, 1.0, distance(point.xy, nearest) <= radius.x));
}

fn is_odd_square(p: vec2f) -> bool {
    let at = floor(p);
    return remainder(at.x + at.y, 2.0) == 1.0;
}

fn place(uv: vec2f, pivot: vec2f, scale: vec2f, rotate: f32, offset: vec2f, last: bool) -> vec4f {
    let p = uv - pivot;
    let angle = -radians(rotate);
    if last { return vec4f(spun(p - offset, angle) / scale + pivot, 0.0, 0.0); }
    return vec4f(spun(p / scale, angle) - offset + pivot, 0.0, 0.0);
}

// The place on the surface that a graph looks at.
struct Site {
    triangle: u32,
    object: u32,
    weights: vec3f,
    position: vec3f,
    normal: vec3f,
    uv: vec2f,
    color: vec4f,
    view: vec3f,
}

fn site_of(triangle: u32, number: u32, weights: vec3f, position: vec3f) -> Site {
    let tri = triangle_at(triangle, number);
    let object = objects[tri.object];
    let corners = corners_of(object, tri.face);
    var p: Site;
    p.triangle = triangle;
    p.object = tri.object;
    p.weights = weights;
    p.position = position;
    let across = cross(tri.b - tri.a, tri.c - tri.a);
    p.normal = authored_normal(object, corners, weights, across / max(length(across), 1e-37), false);
    if object.uvs != NONE {
        p.uv = uv_of(object, corners.x) * weights.x + uv_of(object, corners.y) * weights.y + uv_of(object, corners.z) * weights.z;
    }
    p.color = vec4f(1.0);
    if object.colors != NONE {
        let c = corner_vector(object.colors, corners.x) * weights.x
            + corner_vector(object.colors, corners.y) * weights.y
            + corner_vector(object.colors, corners.z) * weights.z;
        p.color = vec4f(view.to_working * c.xyz, c.w);
    }
    return p;
}

fn graph_at(number: u32, triangle: u32, object: u32, weights: vec3f, position: vec3f, view: vec3f, hit: ptr<function, Hit>) {
    var p = site_of(triangle, object, weights, position);
    p.view = view;
    graph_hit(number, p, hit);
}

// An even number that belongs to the place and the direction of view.
fn chance_of(p: Site) -> f32 {
    let a = bitcast<vec3u>(p.position) * vec3u(0x8da6b343u, 0xd8163841u, 0xcb1ab31fu);
    let b = bitcast<vec3u>(p.view) * vec3u(0x9e3779b1u, 0x85ebca77u, 0xc2b2ae3du);
    var h = (a.x ^ a.y ^ a.z) + (b.x ^ b.y ^ b.z);
    h = (h ^ (h >> 16u)) * 0x85ebca6bu;
    h = (h ^ (h >> 16u)) * 0xc2b2ae35u;
    return f32((h ^ (h >> 16u)) >> 8u) * 5.9604645e-8;
}

// Moved by these shares of the two edges.
fn beside_site(p: Site, by: vec2f) -> Site {
    let tri = triangle_at(p.triangle, p.object);
    let place = p.position + (tri.b - tri.a) * by.x + (tri.c - tri.a) * by.y;
    return site_of(p.triangle, p.object, p.weights + vec3f(-by.x - by.y, by.x, by.y), place);
}

// Behind the number of its graph an object keeps the time, its place in the world, and
// the way back.
fn seconds_of(p: Site) -> f32 {
    return bitcast<f32>(attributes[objects[p.object].graph + 1u]);
}

fn frame_of(p: Site, to_world: bool) -> mat4x3f {
    let motion = objects[p.object].motion;
    if MOTION && motion != NONE {
        let step = step_at(motion);
        var m: mat4x3f;
        for (var i = 0u; i < 4u; i++) {
            let at = motion + FRAMES + 12u * step.before + 3u * i;
            let start = bitcast<vec3f>(vec3u(attributes[at], attributes[at + 1u], attributes[at + 2u]));
            let end = bitcast<vec3f>(vec3u(attributes[at + 12u], attributes[at + 13u], attributes[at + 14u]));
            m[i] = start * (1.0 - step.part) + end * step.part;
        }
        if to_world { return m; }
        let rows = mat3x3f(cross(m[1], m[2]), cross(m[2], m[0]), cross(m[0], m[1]));
        let back = transpose(rows) * (1.0 / dot(m[0], rows[0]));
        return mat4x3f(back[0], back[1], back[2], -(back * m[3]));
    }
    let first = objects[p.object].graph + select(14u, 2u, to_world);
    var m: mat4x3f;
    for (var i = 0u; i < 4u; i++) {
        let at = first + 3u * i;
        m[i] = bitcast<vec3f>(vec3u(attributes[at], attributes[at + 1u], attributes[at + 2u]));
    }
    return m;
}

fn moved_point(p: Site, v: vec3f, to_world: bool) -> vec3f {
    return frame_of(p, to_world) * vec4f(v, 1.0);
}

fn moved_vector(p: Site, v: vec3f, to_world: bool) -> vec3f {
    return frame_of(p, to_world) * vec4f(v, 0.0);
}

fn moved_normal(p: Site, v: vec3f, to_world: bool) -> vec3f {
    let m = frame_of(p, !to_world);
    return unit_or_zero(v * mat3x3f(m[0], m[1], m[2]));
}

// A direction along the texture, or the other one without texture coordinates.
fn along_texture(p: Site, v: vec3f, otherwise: vec3f) -> vec3f {
    let tri = triangle_at(p.triangle, p.object);
    let object = objects[p.object];
    if object.uvs == NONE { return otherwise; }
    let corners = corners_of(object, tri.face);
    let start = uv_of(object, corners.x);
    let first = uv_of(object, corners.y) - start;
    let second = uv_of(object, corners.z) - start;
    let determinant = first.x * second.y - first.y * second.x;
    if abs(determinant) <= 1e-12 { return otherwise; }
    let raw = ((tri.b - tri.a) * second.y - (tri.c - tri.a) * first.y) / determinant;
    let lateral = raw - p.normal * dot(raw, p.normal);
    let size = dot(lateral, lateral);
    if size == 0.0 { return otherwise; }
    let tangent = lateral / sqrt(size);
    let across = cross(tri.b - tri.a, tri.c - tri.a);
    let other = cross(p.normal, tangent) * sign_of(dot(across, p.normal)) * sign_of(determinant);
    let bent = tangent * v.x + other * v.y + p.normal * v.z;
    let length2 = dot(bent, bent);
    if length2 <= 1e-37 { return otherwise; }
    return bent / sqrt(length2);
}

// Both widths of a brushed highlight in Standard Surface.
fn standard_widths(roughness: f32, amount: f32) -> vec2f {
    let width = clamp(roughness * roughness, EPSILON, 1.0);
    let aspect = sqrt(1.0 - clamp(amount, 0.0, 0.98));
    return vec2f(min(width / aspect, 1.0), width * aspect);
}

// As in materialx/graph/finish.rs.
fn below_width(reach: vec4f, color: vec4f) -> vec4f {
    let c = clamp(color, vec4f(0.0), vec4f(1.0));
    let bend = abs(c - 0.8);
    return max(reach, vec4f(0.0)) / (1.85 - c + 7.0 * bend * bend * bend);
}

// Along the first texture coordinate, or level without any.
fn grain_of(p: Site) -> vec3f {
    let level = vec3f(p.normal.z, 0.0, -p.normal.x);
    let size = dot(level, level);
    return along_texture(p, vec3f(1.0, 0.0, 0.0), select(beside(p.normal)[0], level / sqrt(max(size, 1e-12)), size > 1e-12));
}

fn tangent_of(p: Site, axis: vec3f, world: bool) -> vec4f {
    let t = along_texture(p, axis, vec3f(0.0));
    if world { return vec4f(t, 0.0); }
    return vec4f(unit_or_zero(moved_vector(p, t, false)), 0.0);
}

fn decode_normal(v: vec4f, scale: vec4f) -> vec3f {
    if all(v.xyz == vec3f(0.0)) { return vec3f(0.0, 0.0, 1.0); }
    return (v.xyz * 2.0 - 1.0) * vec3f(scale.xy, 1.0);
}

fn inverse_of(m: mat4x4f) -> mat4x4f {
    let d = determinant(m);
    if abs(d) <= 1e-6 * length(m[0]) * length(m[1]) * length(m[2]) * length(m[3]) { return mat4x4f(); }
    var out: mat4x4f;
    for (var i = 0; i < 4; i++) {
        for (var j = 0; j < 4; j++) {
            var small: mat3x3f;
            var column = 0;
            for (var c = 0; c < 4; c++) {
                if c == j { continue; }
                var row = 0;
                for (var r = 0; r < 4; r++) {
                    if r == i { continue; }
                    small[column][row] = m[c][r];
                    row++;
                }
                column++;
            }
            out[i][j] = determinant(small) * select(1.0, -1.0, ((i + j) & 1) == 1) / d;
        }
    }
    return out;
}

fn wrapped(i: i32, size: i32, mode: u32) -> i32 {
    switch mode {
        case 0u: { return ((i % size) + size) % size; }
        case 1u: { return select(-1, i, i >= 0 && i < size); }
        case 2u: { return clamp(i, 0, size - 1); }
        default: {
            let p = ((i % (2 * size)) + 2 * size) % (2 * size);
            return min(p, 2 * size - 1 - p);
        }
    }
}

fn graph_picture(index: u32, uv: vec2f, modes: vec2u, nearest: bool, otherwise: vec4f) -> vec4f {
    let image = images[index];
    let size = vec2f(f32(image.width), f32(image.height));
    let place = uv * size - select(0.5, 0.0, nearest);
    let corner = vec2i(floor(place));
    let t = select(place - floor(place), vec2f(0.0), nearest);
    var left = vec4f(0.0);
    var top = vec4f(0.0);
    var row = vec4f(0.0);
    for (var i = 0; i < 4; i++) {
        let x = wrapped(corner.x + (i & 1), i32(image.width), modes.x);
        let y = wrapped(corner.y + (i >> 1u), i32(image.height), modes.y);
        var v = otherwise;
        if x >= 0 && y >= 0 { 
            v = texel(image, vec2i(x, y), true);
            if (image.flags & REC709) != 0u { v = vec4f(view.to_working * v.xyz, v.w); }
        }
        if (i & 1) == 0 { left = v; } else { row = mix(left, v, t.x); }
        if i == 1 { top = row; }
    }
    return mix(top, row, t.y);
}

fn texel_of(index: u32) -> vec2f {
    return 1.0 / vec2f(f32(images[index].width), f32(images[index].height));
}

// Tiles of three hexagons, as in materialx/graph/hex.rs.
struct Hexagons {
    ids: array<vec2f, 3>,
    shares: vec3f,
}

fn hexagons(p: vec2f) -> Hexagons {
    let grid = vec2f(2.0 * (1.7320508 * p.x - p.y), 4.0 * p.y);
    let base = floor(grid);
    let f = grid - base;
    let upper = f.x + f.y >= 1.0;
    let a = select(base, base + 1.0, upper);
    let b = select(vec2f(0.0, 1.0), vec2f(0.0, -1.0), upper);
    let c = select(vec2f(1.0, 0.0), vec2f(-1.0, 0.0), upper);
    let wb = dot(grid - a, b);
    let wc = dot(grid - a, c);
    return Hexagons(array(a, a + b, a + c), vec3f(1.0 - wb - wc, wb, wc));
}

// The place in the picture, and the angle by which it is turned.
fn hexagon_tap(id: vec2f, uv: vec2f, turn: vec3f, size: vec3f, shift: vec3f) -> vec3f {
    let v = id + 0.12345;
    var p = fract(vec3f(v.x * 0.1031, v.y * 0.1030, v.x * 0.0973));
    p += dot(p, vec3f(p.y, p.z, p.x) + 33.33);
    let chance = fract(vec2f((p.x + p.y) * p.z, (p.x + p.z) * p.y));
    let center = vec2f((id.x + id.y * 0.5) / (2.0 * 1.7320508), id.y * 0.25);
    let angle = radians(turn.y + (turn.z - turn.y) * chance.x * turn.x);
    let factor = 1.0 + (size.y + (size.z - size.y) * chance.y - 1.0) * size.x;
    let moved = vec2f(shift.y) + chance * (shift.z - shift.y) * shift.x;
    return vec3f(spun(uv - center, angle) / factor + center + moved, angle);
}

fn gain(x: f32, falloff: f32) -> f32 {
    if falloff == 0.5 { return x; }
    let a = (1.0 / clamp(falloff, 0.001, 0.999) - 2.0) * (1.0 - 2.0 * x);
    if x < 0.5 { return x / (1.0 + a); }
    return (a - x) / (a - 1.0);
}

fn hexagon_shares(raw: vec3f, falloff: f32) -> vec3f {
    let sum = raw.x + raw.y + raw.z;
    if sum == 0.0 { return vec3f(1.0 / 3.0); }
    let w = raw / sum;
    let out = vec3f(gain(w.x, falloff), gain(w.y, falloff), gain(w.z, falloff));
    return out / (out.x + out.y + out.z);
}

fn seventh(w: vec3f) -> vec3f {
    let v = max(w, vec3f(0.0));
    let square = v * v;
    return square * square * square * v;
}

fn hexagon_color(shares: vec3f, taps: array<vec4f, 3>, luma: vec3f, contrast_share: f32, falloff: f32) -> vec4f {
    let levels = vec3f(dot(taps[0].xyz, luma), dot(taps[1].xyz, luma), dot(taps[2].xyz, luma));
    let w = hexagon_shares(seventh(shares) * mix(vec3f(1.0), levels, contrast_share), falloff);
    let rgb = taps[0] * w.x + taps[1] * w.y + taps[2] * w.z;
    return vec4f(rgb.xyz, gain((taps[0].w + taps[1].w + taps[2].w) / 3.0, falloff));
}

fn hexagon_normal(shares: vec3f, taps: array<vec4f, 3>, angles: vec3f, n: vec3f, t: vec3f, b: vec3f, strength: f32, flip: bool, falloff: f32) -> vec4f {
    let w = hexagon_shares(seventh(shares), falloff);
    var normal = n;
    for (var i = 0u; i < 3u; i++) {
        var v = taps[i].xyz * 2.0 - 1.0;
        if flip { v.y = -v.y; }
        let axis = (t * v.x + b * v.y) * strength;
        let c = cos(angles[i]);
        let rotated = axis * c + cross(n, axis) * sin(angles[i]) + n * dot(n, axis) * (1.0 - c);
        let mapped = unit_or_zero(rotated + n * v.z);
        let d = dot(n, mapped);
        normal += (mapped - n * d) * (w[i] / max(abs(d), EPSILON));
    }
    return vec4f(unit_or_zero(normal), 0.0);
}

// The normal of a height field from its slopes along both edges of the face.
fn height_normal(x: vec3f, y: vec3f, scale: f32) -> vec4f {
    let s = vec3f(1.0, 1.0, scale / 16.0);
    var n = cross(x * s, y * s);
    if n.z < 0.0 { n = -n; }
    let size = dot(n, n);
    n = select(vec3f(0.0, 0.0, 1.0), n / sqrt(size), size > 0.0);
    return vec4f(n * 0.5 + 0.5, 0.0);
}

fn color_of(v: vec4f) -> vec3f {
    return clamp(v.xyz, vec3f(0.0), vec3f(1.0));
}

fn factor_of(v: vec4f) -> f32 {
    return clamp(v.x, 0.0, 1.0);
}

fn graph_normal(p: Site, v: vec3f) -> vec3f {
    let size = dot(v, v);
    if size <= 1e-37 || dot(v, p.normal) <= 0.0 { return p.normal; }
    return v / sqrt(size);
}
