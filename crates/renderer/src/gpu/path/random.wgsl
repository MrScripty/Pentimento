// Numbers of a path. Pixel, sample and seed name the stream, and the count of draws names
// the number, so a picture does not depend on how the work was cut. After Jarzynski and
// Olano 2020, "Hash Functions for GPU Rendering" (pcg4d).
var<private> stream: vec4u;

fn begin(pixel: u32, sample: u32) {
    stream = vec4u(pixel, sample, view.seed, 0u);
}

fn draw() -> vec4u {
    var v = stream * 1664525u + 1013904223u;
    stream.w++;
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

fn random() -> f32 {
    return f32(draw().x >> 8u) * (1.0 / 16777216.0);
}

fn random_pair() -> vec2f {
    return vec2f(draw().xy >> vec2u(8u)) * (1.0 / 16777216.0);
}

fn cosine_hemisphere(n: vec3f) -> vec3f {
    let u = random_pair();
    let side = beside(n);
    let angle = TAU * u.x;
    return n * sqrt(1.0 - u.y) + (side[0] * cos(angle) + side[1] * sin(angle)) * sqrt(u.y);
}
