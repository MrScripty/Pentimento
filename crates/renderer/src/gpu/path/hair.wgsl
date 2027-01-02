// Light in a strand of hair, as in bsdf/hair.rs: mirrored by its surface, through it,
// mirrored once inside, and all other ways.
const WAYS = 4u;
const SMOOTHEST = 0.03;
const LN_2 = 0.6931472;

struct Strand {
    along: vec3f,
    side: vec3f,
    up: vec3f,
    sin_out: f32,
    cos_out: f32,
    wide: vec4f,
    around: f32,
    // Sines and cosines of the outgoing angle as the scales turn it.
    sines: vec4f,
    cosines: vec4f,
    // The middle of each way around the strand.
    middle: vec3f,
    passing: array<vec3f, 4>,
    chance: vec4f,
}

fn fresnel_exact(cosine: f32, ior: f32) -> f32 {
    let c = clamp(cosine, 0.0, 1.0);
    let inside = sqrt(max(1.0 - (1.0 - c * c) / (ior * ior), 0.0));
    let parallel = (ior * c - inside) / (ior * c + inside);
    let across = (c - ior * inside) / (c + ior * inside);
    return 0.5 * (parallel * parallel + across * across);
}

fn log_bessel(x: f32) -> f32 {
    if x > 12.0 { return x + 0.5 * (-log(TAU) - log(x) + 1.0 / (8.0 * x)); }
    var sum = 1.0;
    var term = 1.0;
    for (var i = 1; i < 14; i++) {
        let step = 0.5 * x / f32(i);
        term *= step * step;
        sum += term;
    }
    return log(sum);
}

// Sines in x and cosines in y.
fn longitudinal(incoming: vec2f, outgoing: vec2f, wide: f32) -> f32 {
    let a = incoming.y * outgoing.y / wide;
    let b = incoming.x * outgoing.x / wide;
    var size: f32;
    if wide <= 0.1 {
        size = -1.0 / wide + LN_2 - log(2.0 * wide);
    } else {
        size = -log(sinh(1.0 / wide) * 2.0 * wide);
    }
    return exp(log_bessel(a) - b + size);
}

fn below_logistic(x: f32, s: f32) -> f32 {
    return 1.0 / (1.0 + exp(-x / s));
}

fn logistic(x: f32, s: f32) -> f32 {
    let e = exp(-abs(x) / s);
    return e / (s * (1.0 + e) * (1.0 + e) * (2.0 * below_logistic(PI, s) - 1.0));
}

fn around_zero(angle: f32) -> f32 {
    return angle - TAU * floor((angle + PI) / TAU);
}

// The next ray begins behind the strand or beside it.
fn clearance(hit: Hit, direction: vec3f) -> f32 {
    return 1.01 * hit.radius / max(length(cross(hit.along, direction)), 0.05);
}

fn strand_of(hit: Hit, outward: vec3f) -> Strand {
    var s: Strand;
    let rough = clamp(hit.widths.x, SMOOTHEST, 1.0);
    let around = clamp(hit.widths.y, SMOOTHEST, 1.0);
    let h = clamp(hit.across, -0.9999, 0.9999);
    let sine = clamp(dot(outward, hit.along), -0.9999, 0.9999);
    let cosine = sqrt(1.0 - sine * sine);
    s.along = hit.along;
    s.side = normalize((outward - hit.along * sine) / cosine);
    s.up = cross(s.along, s.side);
    s.sin_out = sine;
    s.cos_out = cosine;
    var first = 0.726 * rough + 0.812 * rough * rough + 3.7 * pow(rough, 20.0);
    first *= first;
    s.wide = first * vec4f(1.0, 0.25, 4.0, 4.0);
    s.around = 0.6266571 * (0.265 * around + 1.194 * around * around + 5.372 * pow(around, 22.0));

    let sin_inside = sine / hit.ior;
    let cos_inside = sqrt(1.0 - sin_inside * sin_inside);
    let bent = sqrt(hit.ior * hit.ior - sine * sine) / cosine;
    let out = asin(h);
    let inside = asin(clamp(h / bent, -1.0, 1.0));
    let n = around;
    let fit = 5.969 + n * (-0.215 + n * (2.532 + n * (-10.73 + n * (5.574 + n * 0.245))));
    let dark = log(clamp(hit.color, vec3f(1e-3), vec3f(0.999))) / fit;
    let kept = exp(dark * dark * (-2.0 * cos(inside) / cos_inside));

    let mirrored = fresnel_exact(cosine * cos(out), hit.ior);
    s.passing[0] = vec3f(mirrored);
    s.passing[1] = kept * (1.0 - mirrored) * (1.0 - mirrored);
    s.passing[2] = s.passing[1] * kept * mirrored;
    s.passing[3] = s.passing[2] * kept * mirrored / (vec3f(1.0) - kept * mirrored);
    for (var i = 0u; i < WAYS; i++) {
        s.chance[i] = (s.passing[i].x + s.passing[i].y + s.passing[i].z) / 3.0;
    }
    s.chance /= dot(s.chance, vec4f(1.0));
    let turns = vec4f(2.0, -1.0, -4.0, 0.0) * hit.tilt;
    s.sines = sine * cos(turns) - cosine * sin(turns);
    s.cosines = abs(cosine * cos(turns) + sine * sin(turns));
    s.middle = vec3f(0.0, 1.0, 2.0) * (2.0 * inside + PI) - vec3f(2.0 * out);
    return s;
}

// Light that leaves, and the density of this direction in w.
fn strand_response(s: Strand, incoming: vec3f) -> vec4f {
    let sine = clamp(dot(incoming, s.along), -1.0, 1.0);
    let coming = vec2f(sine, sqrt(1.0 - sine * sine));
    let angle = atan2(dot(incoming, s.up), dot(incoming, s.side));
    var sum = vec4f(0.0);
    for (var i = 0u; i < WAYS; i++) {
        var around = 1.0 / TAU;
        if i < 3u { around = logistic(around_zero(angle - s.middle[i]), s.around); }
        let share = longitudinal(coming, vec2f(s.sines[i], s.cosines[i]), s.wide[i]) * around;
        sum += vec4f(s.passing[i], s.chance[i]) * share;
    }
    return sum;
}

fn hair_response(hit: Hit, outward: vec3f, incoming: vec3f) -> vec4f {
    return strand_response(strand_of(hit, outward), incoming);
}

// What light from a sampled direction counts for. Zero in w if there is none.
struct HairSample {
    direction: vec3f,
    weight: vec4f,
}

fn hair_sample(hit: Hit, outward: vec3f) -> HairSample {
    let s = strand_of(hit, outward);
    var out: HairSample;
    var pick = random();
    var i = 0u;
    while i + 1u < WAYS && pick >= s.chance[i] {
        pick -= s.chance[i];
        i++;
    }
    let u = random_pair();
    let wide = s.wide[i];
    let cosine = 1.0 + wide * log(max(u.x, 1e-5) + (1.0 - u.x) * exp(-2.0 / wide));
    let sine = sqrt(max(1.0 - cosine * cosine, 0.0));
    let along = -cosine * s.sines[i] + sine * cos(TAU * u.y) * s.cosines[i];
    let flat_part = sqrt(max(1.0 - along * along, 0.0));
    let v = random();
    var angle = TAU * v;
    if i < 3u {
        let low = below_logistic(-PI, s.around);
        let at = low + v * (1.0 - 2.0 * low);
        angle = s.middle[i] + clamp(-s.around * log(1.0 / at - 1.0), -PI, PI);
    }
    out.direction = normalize(s.along * along + flat_part * (s.side * cos(angle) + s.up * sin(angle)));
    let light = strand_response(s, out.direction);
    if light.w > 0.0 { out.weight = vec4f(light.xyz / light.w, 1.0); }
    if any_nonfinite(out.weight) { out.weight = vec4f(0.0); }
    return out;
}

fn is_hair(hit: Hit) -> bool {
    return STRANDS && hit.hair;
}

// How much a surface is turned towards a light. Hair has that in its response.
fn facing(hit: Hit, direction: vec3f) -> f32 {
    return select(dot(hit.normal, direction), 1.0, is_hair(hit));
}
