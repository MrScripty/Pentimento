// Numbers of a path. Pixel, sample and seed name the stream, and the count of draws names
// the number, so a picture does not depend on how the work was cut. After Jarzynski and
// Olano 2020, "Hash Functions for GPU Rendering" (pcg4d).
var<private> stream: vec4u;

fn begin(pixel: u32, sample: u32) {
    stream = vec4u(pixel, sample, view.seed, 0u);
}

fn draw() -> vec4u {
    let v = scramble(stream);
    stream.w++;
    return v;
}

fn scramble(key: vec4u) -> vec4u {
    var v = key * 1664525u + 1013904223u;
    v.x += v.y * v.w;
    v.y += v.z * v.x;
    v.z += v.x * v.y;
    v.w += v.y * v.z;
    v ^= v >> vec4u(16u);
    v.x += v.y * v.w;
    v.y += v.z * v.x;
    v.z += v.x * v.y;
    v.w += v.y * v.z;
    return v;
}

// The first numbers of a path come from Halton's sequence, as in sampling.rs. Every pixel
// turns each of them by an amount of its own.
override HALTON: bool = false;
const BASES = 16u;
var<private> bases: array<u32, BASES> = array(2u, 3u, 5u, 7u, 11u, 13u, 17u, 19u, 23u, 29u, 31u, 37u, 41u, 43u, 47u, 53u);

fn spread_evenly(dimension: u32) -> f32 {
    let base = bases[dimension];
    var turned = 0u;
    var size = 1u;
    for (var n = stream.y; n > 0u; n /= base) {
        turned = turned * base + n % base;
        size *= base;
    }
    let shift = scramble(vec4u(stream.x, dimension, stream.z, 0x68616c74u)).x >> 8u;
    let place = u32(f32(turned) / f32(size) * 16777216.0) + shift;
    return f32(place & 0xffffffu) * (1.0 / 16777216.0);
}

fn random() -> f32 {
    if HALTON && stream.w < BASES {
        stream.w++;
        return spread_evenly(stream.w - 1u);
    }
    return f32(draw().x >> 8u) * (1.0 / 16777216.0);
}

fn random_pair() -> vec2f {
    if HALTON && stream.w < BASES { return vec2f(random(), random()); }
    return vec2f(draw().xy >> vec2u(8u)) * (1.0 / 16777216.0);
}

fn cosine_hemisphere(n: vec3f) -> vec3f {
    let u = random_pair();
    let side = beside(n);
    let angle = TAU * u.x;
    return n * sqrt(1.0 - u.y) + (side[0] * cos(angle) + side[1] * sin(angle)) * sqrt(u.y);
}
