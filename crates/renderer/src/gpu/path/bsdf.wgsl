// Scattering at a surface, as in bsdf.rs and bsdf/lobes.rs. All directions point away from
// the surface.
const COAT_F0 = 0.04;
const POINT_WIDTH = 0.089;

fn schlick(f0: vec3f, cosine: f32) -> vec3f {
    let g = 1.0 - clamp(cosine, 0.0, 1.0);
    let square = g * g;
    return mix(f0, vec3f(1.0), square * square * g);
}

fn alpha_of(roughness: f32) -> f32 {
    return clamp(roughness * roughness, 0.001, 1.0);
}

fn smith_root(alpha: f32, cosine: f32) -> f32 {
    let square = cosine * cosine;
    return sqrt(square + alpha * alpha * (1.0 - square));
}

fn distribution(alpha: f32, n: vec3f, h: vec3f) -> f32 {
    // The cross product preserves precision near a sharp highlight.
    let lateral = cross(n, h);
    let height = alpha * dot(n, h);
    let ratio = alpha / (dot(lateral, lateral) + height * height);
    return ratio * ratio / PI;
}

fn lobe_reflection(alpha: f32, n: vec3f, h: vec3f, nv: f32, nl: f32) -> f32 {
    return distribution(alpha, n, h) / (2.0 * (nl * smith_root(alpha, nv) + nv * smith_root(alpha, nl)));
}

fn lobe_density(alpha: f32, n: vec3f, h: vec3f, nv: f32) -> f32 {
    return distribution(alpha, n, h) / (2.0 * (nv + smith_root(alpha, nv)));
}

fn lobe_visibility(alpha: f32, nv: f32, nl: f32) -> f32 {
    let root = smith_root(alpha, nv);
    return nl * (nv + root) / (nl * root + nv * smith_root(alpha, nl));
}

// Dupuy and Benyoub 2023, "Sampling Visible GGX Normals with Spherical Caps".
fn visible_normal(alpha: f32, n: vec3f, outward: vec3f, nv: f32, u: vec2f) -> vec3f {
    let tangent = (outward - n * nv) * alpha;
    let len = sqrt(dot(tangent, tangent) + nv * nv);
    let z = 1.0 - u.x * (1.0 + nv / len);
    let radius = sqrt(max(0.0, 1.0 - z * z));
    let side = beside(n);
    let angle = TAU * u.y;
    let lateral = tangent / len + radius * (side[0] * cos(angle) + side[1] * sin(angle));
    let h = n * (nv / len + z) + alpha * lateral;
    return h / max(length(h), 1e-20);
}

// Tables of the energy that a rough surface returns, in the order of tables.rs.
const AVERAGES = 1024u;
const EXITS = 1056u;
const COAT_AVERAGES = 33824u;

struct Between {
    low: u32,
    high: u32,
    part: f32,
}

fn between(x: f32) -> Between {
    let place = clamp(x, 0.0, 1.0) * 31.0;
    let low = u32(place);
    return Between(low, min(low + 1u, 31u), place - f32(low));
}

fn row_of(first: u32, at: Between) -> vec2f {
    return mix(tables[first + at.low], tables[first + at.high], at.part);
}

struct Budget {
    open: f32,
    dielectric: vec3f,
    white: f32,
}

// Below zero the cosine stands for the average over all directions.
fn budget(hit: Hit, cosine: f32) -> Budget {
    let average = cosine < 0.0;
    let r = between(hit.roughness);
    let c = between(cosine);
    var base: vec2f;
    if average {
        base = row_of(AVERAGES, r);
    } else {
        base = mix(row_of(32u * r.low, c), row_of(32u * r.high, c), r.part);
    }
    var open = 1.0;
    if hit.coat > 0.0 {
        let k = between(hit.coat_roughness);
        var coat: vec2f;
        var correction: vec2f;
        if average {
            coat = row_of(AVERAGES, k);
            let low = COAT_AVERAGES + 64u * r.low;
            let high = COAT_AVERAGES + 64u * r.high;
            let once = mix(mix(tables[low + 2u * k.low], tables[low + 2u * k.high], k.part),
                mix(tables[high + 2u * k.low], tables[high + 2u * k.high], k.part), r.part);
            let twice = mix(mix(tables[low + 2u * k.low + 1u], tables[low + 2u * k.high + 1u], k.part),
                mix(tables[high + 2u * k.low + 1u], tables[high + 2u * k.high + 1u], k.part), r.part);
            correction = once - hit.coat * twice;
        } else {
            coat = mix(row_of(32u * k.low, c), row_of(32u * k.high, c), k.part);
            let low = EXITS + 1024u * r.low;
            let high = EXITS + 1024u * r.high;
            correction = mix(mix(row_of(low + 32u * k.low, c), row_of(low + 32u * k.high, c), k.part),
                mix(row_of(high + 32u * k.low, c), row_of(high + 32u * k.high, c), k.part), r.part);
        }
        open -= hit.coat * (COAT_F0 * coat.x + coat.y);
        base -= hit.coat * correction;
        if average { base /= open; }
    }
    return Budget(clamp(open, 0.0, 1.0), hit.f0 * base.x + vec3f(base.y), min(1.0, base.x + base.y));
}

fn coat_share(b: Budget, hit: Hit) -> f32 {
    let coat = 1.0 - b.open;
    let base = mix(b.dielectric, hit.color * b.white, hit.metallic);
    return coat / max(coat + b.open * (base.x + base.y + base.z) / 3.0, 1e-6);
}

fn specular_share(b: Budget, metal: bool) -> f32 {
    let d = b.dielectric;
    return clamp(select(max(d.x, max(d.y, d.z)), b.white, metal), 0.02, 0.995);
}

fn body_of(b: Budget) -> vec3f {
    return max(vec3f(0.0), vec3f(1.0) - b.dielectric) * b.open;
}

fn metal_of(b: Budget) -> f32 {
    return (1.0 - b.white) * b.open;
}

fn matte_energy(hit: Hit, v: Budget, l: Budget) -> vec3f {
    return body_of(v) * body_of(l) / max(body_of(budget(hit, -1.0)), vec3f(1e-6));
}

fn metal_energy(hit: Hit, v: Budget, l: Budget) -> vec3f {
    let mean = budget(hit, -1.0);
    let missing = metal_of(v) * metal_of(l) / max(metal_of(mean), 1e-6);
    let f = min(hit.color, vec3f(1.0)) * (20.0 / 21.0) + vec3f(1.0 / 21.0);
    return f * f * mean.white / (vec3f(1.0) - f * (1.0 - mean.white)) * missing;
}

fn eta_of(hit: Hit) -> f32 {
    return select(hit.ior, 1.0 / hit.ior, hit.entering);
}

fn contrast(a: f32, b: f32) -> f32 {
    let v = (a - b) / (a + b);
    return v * v;
}

// Unpolarized dielectric reflection, mapped to the authored value at normal incidence.
fn glass_reflection(hit: Hit, cosine: f32) -> vec3f {
    let eta = eta_of(hit);
    if eta == 1.0 { return hit.f0; }
    let reference = contrast(eta, 1.0);
    if reference == 1.0 { return vec3f(1.0); }
    let square = 1.0 - eta * eta * (1.0 - cosine * cosine);
    if square <= 0.0 { return vec3f(1.0); }
    let transmitted = sqrt(square);
    let polarized = contrast(eta * cosine, transmitted) + contrast(cosine, eta * transmitted);
    let rim = clamp((polarized * 0.5 - reference) / (1.0 - reference), 0.0, 1.0);
    return mix(hit.f0, vec3f(1.0), rim);
}

fn matte_color(hit: Hit, nv: f32, nl: f32, sheet: bool) -> vec3f {
    if sheet { return hit.sheet_color; }
    let a = 1.0 - nv;
    let b = 1.0 - nl;
    let fibers = min(sqrt(max(hit.color, vec3f(0.0))) * hit.sheen, max(vec3f(0.0), vec3f(1.0) - hit.color));
    return hit.color + fibers * (6.0 * a * a * b * b);
}

// Diffuse reflection, or transmission through a leaf.
fn matte(hit: Hit, outward: vec3f, incoming: vec3f, sheet: bool) -> vec3f {
    let nv = dot(hit.normal, outward);
    let nl = dot(hit.normal, incoming);
    let opaque_share = (1.0 - hit.glass) * (1.0 - hit.metallic);
    if nv <= 0.0 || (!sheet && nl <= 0.0) || opaque_share == 0.0 { return vec3f(0.0); }
    let color = matte_color(hit, nv, abs(nl), sheet);
    let share = select(1.0 - hit.sheet, hit.sheet, sheet);
    return matte_energy(hit, budget(hit, nv), budget(hit, abs(nl))) * color * (opaque_share / PI * share);
}

fn shine(hit: Hit, outward: vec3f, incoming: vec3f, least: f32) -> vec3f {
    let nv = dot(hit.normal, outward);
    let nl = dot(hit.normal, incoming);
    let middle = outward + incoming;
    let size = dot(middle, middle);
    if nv <= 0.0 || nl <= 0.0 || size == 0.0 { return vec3f(0.0); }
    let h = middle / sqrt(size);
    let vh = clamp(dot(outward, h), 0.0, 1.0);
    var dielectric = schlick(hit.f0, vh);
    if hit.glass > 0.0 { dielectric = mix(dielectric, glass_reflection(hit, vh), hit.glass); }
    let specular = mix(dielectric, schlick(hit.color, vh), hit.metallic);
    let v = budget(hit, nv);
    let l = budget(hit, nl);
    var sum = specular * (lobe_reflection(alpha_of(max(hit.roughness, least)), hit.normal, h, nv, nl)
        * v.open * l.open);
    if hit.metallic > 0.0 { sum += metal_energy(hit, v, l) * (hit.metallic / PI); }
    if hit.coat > 0.0 {
        sum += hit.coat * schlick(vec3f(COAT_F0), vh)
            * lobe_reflection(alpha_of(max(hit.coat_roughness, least)), hit.normal, h, nv, nl);
    }
    return sum;
}

// A direction from the two highlights for a lamp with an area. Zero if there is none.
fn glance(hit: Hit, outward: vec3f) -> vec3f {
    let nv = dot(hit.normal, outward);
    if nv <= 0.0 { return vec3f(0.0); }
    let coat = random() < coat_share(budget(hit, nv), hit);
    let width = select(hit.roughness, hit.coat_roughness, coat);
    let h = visible_normal(alpha_of(width), hit.normal, outward, nv, random_pair());
    let direction = reflect(-outward, h);
    return select(vec3f(0.0), direction, dot(direction, hit.normal) > 0.0);
}

fn glance_density(hit: Hit, outward: vec3f, incoming: vec3f) -> f32 {
    let nv = dot(hit.normal, outward);
    let middle = outward + incoming;
    let size = dot(middle, middle);
    if nv <= 0.0 || dot(hit.normal, incoming) <= 0.0 || size == 0.0 { return 0.0; }
    let h = middle / sqrt(size);
    let coat = coat_share(budget(hit, nv), hit);
    return (1.0 - coat) * lobe_density(alpha_of(hit.roughness), hit.normal, h, nv)
        + coat * lobe_density(alpha_of(hit.coat_roughness), hit.normal, h, nv);
}

// Density of all reflections that `scatter` can choose.
fn reflection_density(hit: Hit, outward: vec3f, incoming: vec3f) -> f32 {
    let nv = dot(hit.normal, outward);
    let nl = dot(hit.normal, incoming);
    let middle = outward + incoming;
    let size = dot(middle, middle);
    if nv <= 0.0 || nl <= 0.0 || size == 0.0 { return 0.0; }
    let h = middle / sqrt(size);
    let v = budget(hit, nv);
    let opaque_share = (1.0 - hit.metallic) * (1.0 - hit.glass);
    let diffuse = opaque_share * (1.0 - specular_share(v, false)) * (1.0 - hit.sheet)
        + hit.metallic * (1.0 - specular_share(v, true));
    var glossy = hit.metallic * specular_share(v, true) + opaque_share * specular_share(v, false);
    if hit.glass > 0.0 {
        let f = glass_reflection(hit, clamp(dot(outward, h), 0.0, 1.0));
        glossy += (1.0 - hit.metallic) * hit.glass * (f.x + f.y + f.z) / 3.0;
    }
    let base = diffuse * nl / PI + glossy * lobe_density(alpha_of(hit.roughness), hit.normal, h, nv);
    return v.open * base + (1.0 - v.open) * lobe_density(alpha_of(hit.coat_roughness), hit.normal, h, nv);
}

struct Scatter {
    direction: vec3f,
    weight: vec3f,
    // Zero if the path ends here.
    going: bool,
    sharp: bool,
    // A diffuse bounce, which can move to where light entered the surface.
    body: bool,
}

const SHARP_LIMIT = 0.2;

fn scatter(hit: Hit, outward: vec3f) -> Scatter {
    var out: Scatter;
    let n = hit.normal;
    let nv = dot(n, outward);
    if nv <= 0.0 { return out; }
    let v = budget(hit, nv);
    let coat = 1.0 - v.open;
    if random() < coat {
        let alpha = alpha_of(hit.coat_roughness);
        let h = visible_normal(alpha, n, outward, nv, random_pair());
        out.direction = reflect(-outward, h);
        let nl = dot(n, out.direction);
        if nl <= 0.0 { return out; }
        out.weight = hit.coat * schlick(vec3f(COAT_F0), dot(outward, h)) / coat * lobe_visibility(alpha, nv, nl);
        out.going = true;
        out.sharp = alpha < SHARP_LIMIT;
        return out;
    }
    let choice = random_pair();
    let metal = choice.x < hit.metallic;
    let glass = !metal && choice.y < hit.glass;
    let tint = select(vec3f(1.0), hit.color, hit.entering);
    if glass && hit.ior == 1.0 && all(hit.f0 == vec3f(0.0)) {
        return Scatter(-outward, tint, true, true, false);
    }
    let specular = select(specular_share(v, metal), 1.0, glass);
    if !glass && random() >= specular {
        let sheet = !metal && hit.sheet > 0.0 && random() < hit.sheet;
        out.direction = cosine_hemisphere(select(n, -n, sheet));
        let nl = abs(dot(n, out.direction));
        let l = budget(hit, nl);
        if metal {
            out.weight = metal_energy(hit, v, l);
        } else {
            out.weight = matte_energy(hit, v, l) * matte_color(hit, nv, nl, sheet);
        }
        out.weight /= v.open * (1.0 - specular);
        out.going = true;
        out.body = !metal && !sheet;
        return out;
    }
    let alpha = alpha_of(hit.roughness);
    let h = visible_normal(alpha, n, outward, nv, random_pair());
    let vh = clamp(dot(outward, h), 0.0, 1.0);
    if glass {
        let f = glass_reflection(hit, vh);
        let probability = (f.x + f.y + f.z) / 3.0;
        if random() >= probability {
            let eta = eta_of(hit);
            let bent = refract(-outward, h, eta);
            if dot(bent, bent) == 0.0 || dot(n, bent) >= 0.0 { return out; }
            // Radiance changes by the square of the relative index.
            return Scatter(normalize(bent), tint * (eta * eta / (1.0 - probability)) * (vec3f(1.0) - f), true, true, false);
        }
        out.weight = f / probability;
    } else {
        out.weight = schlick(select(hit.f0, hit.color, metal), vh) / specular;
    }
    out.direction = reflect(-outward, h);
    let nl = dot(n, out.direction);
    if nl <= 0.0 { return out; }
    out.weight *= budget(hit, nl).open * lobe_visibility(alpha, nv, nl);
    out.going = true;
    out.sharp = alpha < SHARP_LIMIT;
    return out;
}

// How much of the light around it a surface returns, for the noise filter.
fn guide_color(hit: Hit, outward: vec3f) -> vec3f {
    if hit.unlit { return hit.color; }
    let v = budget(hit, max(dot(hit.normal, outward), 0.0));
    let body = mix(hit.color, hit.sheet_color, hit.sheet);
    let glass = mix(hit.color, vec3f(1.0), max(hit.f0.x, max(hit.f0.y, hit.f0.z)));
    let dull = v.dielectric * v.open + body_of(v) * body;
    return mix(mix(dull, glass * v.open, hit.glass), hit.color * v.open, hit.metallic) + vec3f(1.0 - v.open);
}
