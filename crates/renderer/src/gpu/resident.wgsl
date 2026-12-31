// One invocation owns one pixel. A batch adds complete camera paths to the
// same working-space sum, including any previous batches for the pixel.
struct Pigment {
    color: vec3f,
    first_face: u32,
}

struct Normals {
    a: vec4f,
    b: vec4f,
    c: vec4f,
}

struct Lamp {
    vector: vec3f,
    point: u32,
    energy: vec3f,
    shadows: u32,
}

struct Camera {
    eye: vec3f,
    scale: f32,
    forward: vec3f,
    aperture: f32,
    right: vec3f,
    focus: f32,
    up: vec3f,
    transparent: u32,
    sky: vec3f,
    light_count: u32,
    size: vec2u,
    seed: u32,
    bounces: u32,
    row: u32,
    rows: u32,
    first: u32,
    count: u32,
    samples: u32,
    filter_enabled: u32,
}

@group(0) @binding(2) var<storage, read> pigments: array<Pigment>;
@group(0) @binding(3) var<storage, read> normals: array<Normals>;
@group(0) @binding(4) var<storage, read> lamps: array<Lamp>;
@group(0) @binding(5) var<storage, read_write> film: array<vec4f>;
@group(0) @binding(6) var<uniform> camera: Camera;

// Three packed planes. On the final batch their running moments become
// the input radiance, albedo/depth and normal/coverage for the GPU filter.
@group(0) @binding(7) var<storage, read_write> statistics: array<vec4f>;

struct Moments {
    color_hits: vec4f,
    normal_depth: vec4f,
    m2: vec4f,
}

const FAR = 3.402823466e+38f;
const PI = 3.141592653589793;

// PCG RXS-M-XS (32-bit input/output). Distinct streams per pixel and
// camera sample make the sequence independent of dispatch partitioning.
fn permute(value: u32) -> u32 {
    let state = value * 747796405u + 2891336453u;
    let word = ((state >> ((state >> 28u) + 4u)) ^ state) * 277803737u;
    return (word >> 22u) ^ word;
}

fn pair(state: ptr<function, u32>) -> vec2f {
    let a = permute(*state);
    let b = permute(*state + 1u);
    *state += 2u;
    return vec2f(vec2u(a,b) >> vec2u(8u)) * (1.0 / 16777216.0);
}

fn disk(sample: vec2f) -> vec2f {
    let angle = sample.x * (2.0 * PI);
    return sqrt(sample.y) * vec2f(cos(angle), sin(angle));
}

fn launch(pixel: vec2u, state: ptr<function, u32>) -> Ray {
    let jitter = pair(state);
    let p = (vec2f(pixel) + jitter - 0.5 * vec2f(camera.size)) * camera.scale;
    let toward = camera.forward + camera.right * p.x - camera.up * p.y;
    if camera.aperture == 0.0 {
        return Ray(camera.eye, 0u, normalize(toward), FAR);
    }
    let lens = camera.aperture * disk(pair(state));
    let offset = lens.x * camera.right + lens.y * camera.up;
    return Ray(camera.eye + offset, 0u, normalize(camera.focus * toward - offset), FAR);
}

fn hemisphere(n: vec3f, sample: vec2f) -> vec3f {
    let tangent = normalize(cross(n, select(vec3f(0,1,0), vec3f(1,0,0), abs(n.y)>0.8)));
    let p = disk(sample);
    return normalize(tangent * p.x + cross(n, tangent) * p.y + n * sqrt(1.0 - sample.y));
}

fn illumination(origin: vec3f, n: vec3f, face: vec3f) -> vec3f {
    var irradiance = vec3f(0);
    for (var i = 0u; i < camera.light_count; i++) {
        let lamp = lamps[i];
        var incoming = lamp.vector;
        var limit = FAR;
        var energy = lamp.energy;
        if lamp.point != 0u {
            let delta = lamp.vector - origin;
            let d2 = dot(delta, delta);
            if d2 <= 0.0 { continue; }
            limit = sqrt(d2);
            incoming = delta / limit;
            energy /= 4.0 * PI * max(d2, 1e-10);
        }
        let angle = dot(n, incoming);
        if angle <= 0.0 || dot(face, incoming) <= 0.0 { continue; }
        if lamp.shadows != 0u && closest_hit(Ray(origin, 0u, incoming, limit)).object != MISS {
            continue;
        }
        irradiance += energy * angle;
    }
    return irradiance;
}

fn path(pixel: vec2u, stream: u32, moments: ptr<function, Moments>) -> vec4f {
    var state = stream;
    var ray = launch(pixel, &state);
    var weight = vec3f(1);
    var radiance = vec3f(0);
    for (var depth = 0u; depth <= camera.bounces; depth++) {
        let hit = closest_hit(ray);
        if hit.object == MISS {
            if depth == 0u && camera.transparent != 0u { return vec4f(0); }
            radiance += weight * camera.sky;
            break;
        }
        let tri = triangles[hit.face];
        let pigment = pigments[hit.object];
        let basis = normals[pigment.first_face + tri.face];
        let w = hit.weights;
        var face = vec3f(basis.a.w, basis.b.w, basis.c.w);
        if dot(face, ray.direction) > 0.0 { face = -face; }
        var n = w.x * basis.a.xyz + w.y * basis.b.xyz + w.z * basis.c.xyz;
        if dot(n,n) > 1e-24 { n = normalize(n); } else { n = face; }
        if dot(n, ray.direction) > 0.0 { n = -n; }

        if camera.filter_enabled != 0u && depth == 0u {
            (*moments).color_hits += vec4f(pigment.color, 1.0);
            (*moments).normal_depth += vec4f(n, distance(ray.origin, hit.position));
        }
        // Project barycentric reconstruction error along the geometric
        // normal, matching the host offset even far from the world origin.
        let scale = abs(tri.a)*w.x + abs(tri.b)*w.y + abs(tri.c)*w.z;
        let origin = hit.position + face * max(4.768371582e-7 * dot(abs(face), scale), 1e-7);
        weight *= pigment.color;
        if all(weight == vec3f(0)) { break; }
        radiance += (weight / PI) * illumination(origin, n, face);

        // With cosine sampling, the Lambertian BRDF times cosine divided
        // by the density is exactly the albedo already applied above.
        let next = hemisphere(n, pair(&state));
        if dot(next, face) <= 0.0 { break; }
        ray = Ray(origin, 0u, next, FAR);
        if depth == camera.bounces {
            // Last diffuse vertex still receives direct sky lighting. All
            // earlier vertices receive sky only through continuation misses.
            if any(camera.sky != vec3f(0)) && closest_hit(ray).object == MISS {
                radiance += weight * camera.sky;
            }
            break;
        }
    }
    return vec4f(radiance, 1.0);
}

@compute @workgroup_size(8,8)
fn integrate(@builtin(global_invocation_id) id: vec3u) {
    if id.x >= camera.size.x || id.y >= camera.rows { return; }
    let pixel = vec2u(id.x, camera.row + id.y);
    let i = pixel.y * camera.size.x + pixel.x;
    let stream = permute(i ^ camera.seed);
    var sum = vec4f(0.0);
    var moments: Moments;
    let area = camera.size.x * camera.size.y;
    let filtered = camera.filter_enabled != 0u;
    if camera.first > 0u {
        sum = film[i];
        if filtered {
            moments = Moments(statistics[i], statistics[i + area], statistics[i + 2u * area]);
        }
    }
    for (var s = 0u; s < camera.count; s++) {
        let sample = camera.first + s;
        let value = path(pixel, permute(stream ^ permute(sample)), &moments);
        let old = sum;
        sum += value;
        if filtered {
            let before = value - old / f32(max(sample, 1u));
            let after = value - sum / f32(sample + 1u);
            moments.m2 += before * after;
        }
    }
    film[i] = sum;
    if !filtered { return; }
    if camera.first + camera.count < camera.samples {
        statistics[i] = moments.color_hits;
        statistics[i + area] = moments.normal_depth;
        statistics[i + 2u * area] = moments.m2;
        return;
    }
    let hits = moments.color_hits.w;
    var estimate = vec4f(0.0);
    var surface = vec4f(0.0);
    var geometry = vec4f(0.0);
    if hits > 0.0 && sum.w > 0.0 {
        // Match the native filter's uncertainty convention, including
        // its relative floor when a single sample has no variance estimate.
        let count = f32(camera.samples);
        let m = moments.m2.xyz;
        let variance = max(0.0, max(m.x,max(m.y,m.z))) / max(count - 1.0, 1.0);
        let stderr = sqrt(variance / count) / (sum.w / count);
        let color = sum.xyz / sum.w;
        let c = abs(color);
        let floor = select(0.02, 0.2, camera.samples == 1u);
        estimate = vec4f(color, max(stderr, floor * max(0.01, max(c.x,max(c.y,c.z)))));
        surface = vec4f(moments.color_hits.xyz, moments.normal_depth.w) / hits;
        var n = moments.normal_depth.xyz;
        if dot(n,n) > 0.0 { n = normalize(n); }
        geometry = vec4f(n, hits / count);
    }
    statistics[i] = estimate;
    statistics[i + area] = surface;
    statistics[i + 2u * area] = geometry;
}
