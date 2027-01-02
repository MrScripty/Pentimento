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

// One highlight. If it is stretched it has two widths, along the surface and across.
struct Lobe {
    normal: vec3f,
    alpha: f32,
    along: vec3f,
    stretched: bool,
    across: vec3f,
    widths: vec2f,
}

fn round_lobe(n: vec3f, roughness: f32, least: f32) -> Lobe {
    var out: Lobe;
    out.normal = n;
    out.alpha = alpha_of(max(roughness, least));
    return out;
}

fn base_lobe(hit: Hit, least: f32) -> Lobe {
    var out = round_lobe(hit.normal, hit.roughness, least);
    if hit.widths.x > 0.0 {
        out.stretched = true;
        out.widths = max(hit.widths, vec2f(alpha_of(least)));
        out.alpha = max(out.widths.x, out.widths.y);
        // A normal map can turn the normal away from the direction.
        let lateral = hit.along - hit.normal * dot(hit.along, hit.normal);
        let size = dot(lateral, lateral);
        if size > 1e-12 { out.along = lateral / sqrt(size); } else { out.along = beside(hit.normal)[0]; }
        out.across = cross(hit.normal, out.along);
    }
    return out;
}

fn coat_lobe(hit: Hit, least: f32) -> Lobe {
    return round_lobe(hit.normal, hit.coat_roughness, least);
}

fn smith_root(lobe: Lobe, v: vec3f, cosine: f32) -> f32 {
    let square = cosine * cosine;
    if lobe.stretched {
        let lateral = vec2f(dot(v, lobe.along), dot(v, lobe.across)) * lobe.widths;
        return sqrt(square + dot(lateral, lateral));
    }
    return sqrt(square + lobe.alpha * lobe.alpha * (1.0 - square));
}

fn distribution(lobe: Lobe, h: vec3f) -> f32 {
    let cosine = dot(lobe.normal, h);
    if lobe.stretched {
        let lateral = vec2f(dot(h, lobe.along), dot(h, lobe.across)) / lobe.widths;
        let spread = dot(lateral, lateral) + cosine * cosine;
        return 1.0 / (PI * lobe.widths.x * lobe.widths.y * spread * spread);
    }
    // The cross product preserves precision near a sharp highlight.
    let lateral = cross(lobe.normal, h);
    let height = lobe.alpha * cosine;
    let ratio = lobe.alpha / (dot(lateral, lateral) + height * height);
    return ratio * ratio / PI;
}

fn lobe_reflection(lobe: Lobe, h: vec3f, outward: vec3f, incoming: vec3f) -> f32 {
    let nv = dot(lobe.normal, outward);
    let nl = dot(lobe.normal, incoming);
    return distribution(lobe, h) / (2.0 * (nl * smith_root(lobe, outward, nv) + nv * smith_root(lobe, incoming, nl)));
}

fn lobe_density(lobe: Lobe, h: vec3f, outward: vec3f) -> f32 {
    let nv = dot(lobe.normal, outward);
    return distribution(lobe, h) / (2.0 * (nv + smith_root(lobe, outward, nv)));
}

fn lobe_visibility(lobe: Lobe, outward: vec3f, incoming: vec3f) -> f32 {
    let nv = dot(lobe.normal, outward);
    let nl = dot(lobe.normal, incoming);
    let root = smith_root(lobe, outward, nv);
    return nl * (nv + root) / (nl * root + nv * smith_root(lobe, incoming, nl));
}

fn widen(lobe: Lobe, v: vec3f) -> vec3f {
    if lobe.stretched {
        return lobe.along * (dot(v, lobe.along) * lobe.widths.x) + lobe.across * (dot(v, lobe.across) * lobe.widths.y);
    }
    return v * lobe.alpha;
}

// Dupuy and Benyoub 2023, "Sampling Visible GGX Normals with Spherical Caps".
fn visible_normal(lobe: Lobe, outward: vec3f, u: vec2f) -> vec3f {
    let n = lobe.normal;
    let nv = dot(n, outward);
    let tangent = widen(lobe, outward - n * nv);
    let len = sqrt(dot(tangent, tangent) + nv * nv);
    let z = 1.0 - u.x * (1.0 + nv / len);
    let radius = sqrt(max(0.0, 1.0 - z * z));
    let side = beside(n);
    let angle = TAU * u.y;
    let lateral = tangent / len + radius * (side[0] * cos(angle) + side[1] * sin(angle));
    let h = n * (nv / len + z) + widen(lobe, lateral);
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

// A clear film as thin as the waves of light, as in bsdf/film.rs.
const FILM_VANISHING = 0.03;
const FILM_PLACES = vec3f(0.3357107, 0.7071068, 0.9419653);
const FILM_SHARES = vec3f(0.2777778, 0.4444444, 0.2777778);

fn film_wave(value: f32, place: f32, variance: f32, phase: f32, turn: vec3f) -> vec3f {
    return value * sqrt(TAU * variance) * exp(-variance * phase * phase) * cos(vec3f(place * phase) + turn);
}

// What the eye makes of waves that are late by `way` nanometres and turned by `turn`.
fn interference(way: f32, turn: vec3f) -> vec3f {
    let phase = TAU * way * 1e-9;
    // The sensitivities are scaled beforehand, which keeps them in the range of floats.
    let x = film_wave(5.1339261e-6, 1.6810e6, 4.3278e9, phase, turn)
        + film_wave(9.1221339e-7, 2.2399e6, 4.5282e9, phase, turn);
    let y = film_wave(4.1367337e-6, 1.7953e6, 9.3046e9, phase, turn);
    let z = film_wave(4.9116519e-6, 2.2084e6, 6.6121e9, phase, turn);
    // Each channel has its own turn, so each needs all three curves.
    let m = view.to_working * mat3x3f(3.2404542, -0.969266, 0.0556434, -1.5371385, 1.8760108, -0.2040259,
        -0.4985314, 0.041556, 1.0572252);
    return vec3f(m[0].x * x.x + m[1].x * y.x + m[2].x * z.x,
        m[0].y * x.y + m[1].y * y.y + m[2].y * z.y,
        m[0].z * x.z + m[1].z * y.z + m[2].z * z.z);
}

// Reflectance of the film and what is below it. The cosine is the one in air.
fn film_reflection(hit: Hit, f0: vec3f, outer_cosine: f32) -> vec3f {
    let cosine = clamp(outer_cosine, 0.0, 1.0);
    let ior = mix(1.0, hit.film_ior, smoothstep(0.0, FILM_VANISHING, hit.film));
    let square = 1.0 - (1.0 - cosine * cosine) / (ior * ior);
    if square <= 0.0 { return vec3f(1.0); }
    let below = sqrt(square);
    if cosine == 0.0 { return vec3f(1.0); }
    let outer = 0.5 * (contrast(cosine, ior * below) + contrast(ior * cosine, below));
    let root = sqrt(clamp(f0, vec3f(0.0), vec3f(0.9999)));
    let base_ior = (1.0 + root) / (1.0 - root);
    let step = (base_ior - ior) / (base_ior + ior);
    let inner = schlick(step * step, below);
    // A reflection from a denser material turns the wave around.
    let turn = select(vec3f(0.0), vec3f(PI), base_ior < vec3f(ior)) + PI;
    let way = 2.0 * ior * hit.film * below;
    let through = 1.0 - outer;
    let both = clamp(inner * outer, vec3f(1e-5), vec3f(0.9999));
    let loss = sqrt(both);
    let series = inner * (through * through) / (1.0 - both);
    var light = outer + series;
    var share = series - through;
    for (var order = 1.0; order < 2.5; order += 1.0) {
        share *= loss;
        light += share * 2.0 * interference(order * way, turn * order);
    }
    light = clamp(light, vec3f(0.0), vec3f(1.0));
    // Only graphs have films with holes.
    if GRAPHS { light = mix(schlick(f0, cosine), light, hit.film_share); }
    return light;
}

// What the energy tables take for the reflectance. Below zero the cosine stands for all
// directions.
fn table_f0(hit: Hit, metal: bool, cosine: f32) -> vec3f {
    if hit.film == 0.0 { return select(hit.f0, hit.color, metal); }
    let i = select(0u, 3u, metal);
    let a = film_f0[i];
    let b = film_f0[i + 1u];
    let c = film_f0[i + 2u];
    if cosine < 0.0 { return a * FILM_SHARES.x + b * FILM_SHARES.y + c * FILM_SHARES.z; }
    let p = clamp((vec2f(cosine) - FILM_PLACES.xy) / (FILM_PLACES.yz - FILM_PLACES.xy), vec2f(0.0), vec2f(1.0));
    return mix(mix(a, b, p.x), c, p.y);
}

// What the film on the surface at hand makes of the reflectance at three cosines. Apart
// from the hit, which would be slower to hand around with it.
var<private> film_f0: array<vec3f, 6>;

// To be called for each surface before it is lit.
fn lay_film(hit: Hit) {
    if hit.film == 0.0 { return; }
    for (var i = 0u; i < 6u; i++) {
        let cosine = FILM_PLACES[i % 3u];
        let side = 1.0 - cosine;
        let rim = side * side * side * side * side;
        let f = film_reflection(hit, select(hit.f0, hit.color, i >= 3u), cosine);
        film_f0[i] = clamp((f - rim) / (1.0 - rim), vec3f(0.0), vec3f(1.0));
    }
}

// At a small part of the surface with this cosine.
fn reflected(hit: Hit, metal: bool, cosine: f32) -> vec3f {
    let f0 = select(hit.f0, hit.color, metal);
    if hit.film > 0.0 { return film_reflection(hit, f0, cosine); }
    return schlick(f0, cosine);
}

// The energy of a stretched highlight, as in bsdf/stretched.rs.
const STRETCHED = 35872u;
const STRETCHED_AVERAGES = 48160u;
const STRETCHED_SIZE = vec4u(16u, 8u, 16u, 6u);

fn stretched_energy(hit: Hit, direction: vec3f, cosine: f32) -> vec2f {
    let wide = max(hit.widths.x, hit.widths.y);
    var along = dot(direction, hit.along);
    along = along * along / max(1.0 - cosine * cosine, 1e-6);
    if hit.widths.x < hit.widths.y { along = 1.0 - along; }
    let average = cosine < 0.0;
    let at = clamp(vec4f(sqrt(wide), sqrt(min(hit.widths.x, hit.widths.y) / wide), cosine, along), vec4f(0.0), vec4f(1.0))
        * vec4f(STRETCHED_SIZE - vec4u(1u));
    let low = min(vec4u(at), STRETCHED_SIZE - vec4u(2u));
    let part = at - vec4f(low);
    var sum = vec2f(0.0);
    for (var corner = 0u; corner < select(16u, 4u, average); corner++) {
        let high = (vec4u(corner) >> vec4u(0u, 1u, 2u, 3u)) & vec4u(1u);
        let share = mix(1.0 - part, part, vec4f(high));
        let i = low + high;
        if average {
            sum += tables[STRETCHED_AVERAGES + i.x * 8u + i.y] * (share.x * share.y);
        } else {
            sum += tables[STRETCHED + ((i.x * 8u + i.y) * 16u + i.z) * 6u + i.w] * (share.x * share.y * share.z * share.w);
        }
    }
    return sum;
}

struct Budget {
    open: f32,
    dielectric: vec3f,
    white: f32,
}

// For a direction, which can also be below the surface.
fn budget(hit: Hit, direction: vec3f) -> Budget {
    return budget_at(hit, direction, abs(dot(hit.normal, direction)));
}

// Below zero the cosine stands for the average over all directions.
fn budget_at(hit: Hit, direction: vec3f, cosine: f32) -> Budget {
    let average = cosine < 0.0;
    let r = between(hit.roughness);
    let c = between(cosine);
    var base: vec2f;
    if hit.widths.x > 0.0 {
        base = stretched_energy(hit, direction, cosine);
    } else if average {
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
    return Budget(clamp(open, 0.0, 1.0), table_f0(hit, false, cosine) * base.x + vec3f(base.y), min(1.0, base.x + base.y));
}

fn coat_share(b: Budget, hit: Hit) -> f32 {
    let coat = 1.0 - b.open;
    let base = mix(b.dielectric, table_f0(hit, true, -1.0) * b.white, hit.metallic);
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
    return body_of(v) * body_of(l) / max(body_of(budget_at(hit, vec3f(0.0), -1.0)), vec3f(1e-6));
}

fn metal_energy(hit: Hit, v: Budget, l: Budget) -> vec3f {
    let mean = budget_at(hit, vec3f(0.0), -1.0);
    let missing = metal_of(v) * metal_of(l) / max(metal_of(mean), 1e-6);
    let f = min(table_f0(hit, true, -1.0), vec3f(1.0)) * (20.0 / 21.0) + vec3f(1.0 / 21.0);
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
    if hit.film > 0.0 {
        // A film counts the angle outside, which Snell's law gives from within.
        let inner = 1.0 - eta * eta * (1.0 - cosine * cosine);
        let outside = select(inner, cosine * cosine, hit.entering);
        if outside <= 0.0 { return vec3f(1.0); }
        return film_reflection(hit, hit.f0, sqrt(outside));
    }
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

// What graphs can ask for instead of an even body, alone or below a highlight.
const OREN = 1u;
const BURLEY = 2u;
const ONLY_DIFFUSE = 4u;
const EVEN = 8u;

// What the chosen surface of a mixture counts for.
fn share_of(hit: Hit) -> vec3f {
    if GRAPHS { return hit.share; }
    return vec3f(1.0);
}

fn mirror_of(hit: Hit, cosine: f32) -> vec3f {
    if GRAPHS && hit.clear { return vec3f(0.0); }
    return glass_reflection(hit, cosine);
}

fn only_diffuse(hit: Hit) -> bool {
    return GRAPHS && (hit.diffuse & ONLY_DIFFUSE) != 0u;
}

fn tint_of(hit: Hit) -> vec3f {
    if GRAPHS { return hit.tint; }
    return hit.color;
}

// As in bsdf/diffuse.rs, in parts of an even reflection.
fn diffuse_response(hit: Hit, color: vec3f, nv: f32, nl: f32, vl: f32) -> vec3f {
    if (hit.diffuse & EVEN) != 0u {
        let r = hit.diffuse_roughness;
        let scale = 1.0 / (1.0 + (0.5 - 2.0 / (3.0 * PI)) * r);
        var retro = vl - nv * nl;
        if retro > 0.0 { retro /= max(nv, nl); }
        let mean = scale * (1.0 + (2.0 / 3.0 - 28.0 / (15.0 * PI)) * r);
        let again = color * color * mean / (1.0 - color * max(1.0 - mean, 0.0));
        let missing = max(vec3f(1.0) - vec3f(even_once(nv, r, scale), even_once(nl, r, scale), mean), vec3f(1.1920929e-7));
        return color * (scale * (1.0 + r * retro)) + again * (missing.x * missing.y / missing.z);
    }
    return color * rough_response(hit, nv, nl, vl);
}

// What one bounce of the energy preserving model returns from a direction.
fn even_once(cosine: f32, r: f32, scale: f32) -> f32 {
    let c = clamp(cosine, 1e-4, 1.0);
    let s = sqrt(1.0 - c * c);
    let g = s * (acos(c) - s * c) + 2.0 / 3.0 * (s / c * (1.0 - s * s * s) - s);
    return scale * (1.0 + r * g / PI);
}

fn rough_response(hit: Hit, nv: f32, nl: f32, vl: f32) -> f32 {
    if (hit.diffuse & BURLEY) != 0u {
        let edge = hit.diffuse_roughness * (1.0 + vl) - 0.5;
        let a = 1.0 - nv;
        let b = 1.0 - nl;
        return (1.0 + edge * (a * a * a * a * a)) * (1.0 + edge * (b * b * b * b * b));
    }
    let variance = hit.diffuse_roughness * hit.diffuse_roughness;
    let base = 1.0 - 0.5 * variance / (variance + 0.33);
    let retro = 0.45 * variance / (variance + 0.09);
    return base + retro * max(vl - nv * nl, 0.0) / max(max(nv, nl), 1.1920929e-7);
}

fn matte_color(hit: Hit, nv: f32, nl: f32, vl: f32, sheet: bool) -> vec3f {
    if sheet { return hit.sheet_color; }
    let a = 1.0 - nv;
    let b = 1.0 - nl;
    let fibers = min(sqrt(max(hit.color, vec3f(0.0))) * hit.sheen, max(vec3f(0.0), vec3f(1.0) - hit.color));
    let color = hit.color + fibers * (6.0 * a * a * b * b);
    if GRAPHS && hit.diffuse != 0u { return diffuse_response(hit, color, nv, nl, vl); }
    return color;
}

// Diffuse reflection, or transmission through a leaf.
fn matte(hit: Hit, outward: vec3f, incoming: vec3f, sheet: bool) -> vec3f {
    let nv = dot(hit.normal, outward);
    let nl = dot(hit.normal, incoming);
    let opaque_share = (1.0 - hit.glass) * (1.0 - hit.metallic);
    if nv <= 0.0 || (!sheet && nl <= 0.0) || opaque_share == 0.0 { return vec3f(0.0); }
    let color = matte_color(hit, nv, abs(nl), dot(outward, incoming), sheet) * share_of(hit) * below_fuzz(hit, nv);
    if only_diffuse(hit) { return color / PI; }
    let share = select(1.0 - hit.sheet, hit.sheet, sheet);
    return matte_energy(hit, budget(hit, outward), budget(hit, incoming)) * color * (opaque_share / PI * share);
}

fn shine(hit: Hit, outward: vec3f, incoming: vec3f, least: f32) -> vec3f {
    let bare = highlights(hit, outward, incoming, least);
    if !has_fuzz(hit) { return bare * share_of(hit); }
    return share_of(hit) * (bare * below_fuzz(hit, max(dot(hit.normal, outward), 0.0)) + fuzz_reflection(hit, outward, incoming));
}

fn highlights(hit: Hit, outward: vec3f, incoming: vec3f, least: f32) -> vec3f {
    let nv = dot(hit.normal, outward);
    let nl = dot(hit.normal, incoming);
    let middle = outward + incoming;
    let size = dot(middle, middle);
    if only_diffuse(hit) || nv <= 0.0 || nl <= 0.0 || size == 0.0 { return vec3f(0.0); }
    let h = middle / sqrt(size);
    let vh = clamp(dot(outward, h), 0.0, 1.0);
    var dielectric = reflected(hit, false, vh);
    if hit.glass > 0.0 { dielectric = mix(dielectric, mirror_of(hit, vh), hit.glass); }
    let specular = mix(dielectric, reflected(hit, true, vh), hit.metallic);
    let v = budget(hit, outward);
    let l = budget(hit, incoming);
    var sum = specular * (lobe_reflection(base_lobe(hit, least), h, outward, incoming)
        * v.open * l.open);
    if hit.metallic > 0.0 { sum += metal_energy(hit, v, l) * (hit.metallic / PI); }
    if hit.coat > 0.0 {
        sum += hit.coat * schlick(vec3f(COAT_F0), vh)
            * lobe_reflection(coat_lobe(hit, least), h, outward, incoming);
    }
    return sum;
}

// A direction from the two highlights for a lamp with an area. Zero if there is none.
fn glance(hit: Hit, outward: vec3f) -> vec3f {
    let nv = dot(hit.normal, outward);
    if only_diffuse(hit) || nv <= 0.0 { return vec3f(0.0); }
    let coat = random() < coat_share(budget(hit, outward), hit);
    var lobe = base_lobe(hit, 0.0);
    if coat { lobe = coat_lobe(hit, 0.0); }
    let h = visible_normal(lobe, outward, random_pair());
    let direction = reflect(-outward, h);
    return select(vec3f(0.0), direction, dot(direction, hit.normal) > 0.0);
}

fn glance_density(hit: Hit, outward: vec3f, incoming: vec3f) -> f32 {
    let nv = dot(hit.normal, outward);
    let middle = outward + incoming;
    let size = dot(middle, middle);
    if only_diffuse(hit) || nv <= 0.0 || dot(hit.normal, incoming) <= 0.0 || size == 0.0 { return 0.0; }
    let h = middle / sqrt(size);
    let coat = coat_share(budget(hit, outward), hit);
    return (1.0 - coat) * lobe_density(base_lobe(hit, 0.0), h, outward)
        + coat * lobe_density(coat_lobe(hit, 0.0), h, outward);
}

// Density of all reflections that `scatter` can choose.
fn reflection_density(hit: Hit, outward: vec3f, incoming: vec3f) -> f32 {
    if is_hair(hit) { return hair_response(hit, outward, incoming).w; }
    let bare = bare_density(hit, outward, incoming);
    let nv = dot(hit.normal, outward);
    if !has_fuzz(hit) || nv <= 0.0 { return bare; }
    return mix(fuzz_density(hit, outward, incoming), bare, below_fuzz(hit, nv));
}

fn bare_density(hit: Hit, outward: vec3f, incoming: vec3f) -> f32 {
    let nv = dot(hit.normal, outward);
    let nl = dot(hit.normal, incoming);
    let middle = outward + incoming;
    let size = dot(middle, middle);
    if nv <= 0.0 || nl <= 0.0 || size == 0.0 { return 0.0; }
    if only_diffuse(hit) { return nl / PI * (1.0 - hit.sheet); }
    let h = middle / sqrt(size);
    let v = budget(hit, outward);
    let opaque_share = (1.0 - hit.metallic) * (1.0 - hit.glass);
    let diffuse = opaque_share * (1.0 - specular_share(v, false)) * (1.0 - hit.sheet)
        + hit.metallic * (1.0 - specular_share(v, true));
    var glossy = hit.metallic * specular_share(v, true) + opaque_share * specular_share(v, false);
    if hit.glass > 0.0 {
        let f = mirror_of(hit, clamp(dot(outward, h), 0.0, 1.0));
        glossy += (1.0 - hit.metallic) * hit.glass * (f.x + f.y + f.z) / 3.0;
    }
    let base = diffuse * nl / PI + glossy * lobe_density(base_lobe(hit, 0.0), h, outward);
    return v.open * base + (1.0 - v.open) * lobe_density(coat_lobe(hit, 0.0), h, outward);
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
    if is_hair(hit) {
        let next = hair_sample(hit, outward);
        var out: Scatter;
        out.direction = next.direction;
        out.weight = next.weight.xyz;
        out.going = next.weight.w > 0.0;
        return out;
    }
    var out = scatter_bare(hit, outward);
    out.weight *= share_of(hit);
    return out;
}

fn scatter_bare(hit: Hit, outward: vec3f) -> Scatter {
    var out: Scatter;
    let n = hit.normal;
    let nv = dot(n, outward);
    if nv <= 0.0 { return out; }
    if has_fuzz(hit) {
        // The chance of what is below is the part of the light that reaches it.
        let open = below_fuzz(hit, nv);
        if random() >= open {
            out.direction = fuzz_sample(hit, outward);
            let density = (1.0 - open) * fuzz_density(hit, outward, out.direction);
            if density <= 0.0 { return out; }
            out.weight = fuzz_reflection(hit, outward, out.direction) * (dot(n, out.direction) / density);
            out.going = true;
            return out;
        }
    }
    if only_diffuse(hit) {
        let sheet = hit.sheet > 0.0 && random() < hit.sheet;
        out.direction = cosine_hemisphere(select(n, -n, sheet));
        out.weight = matte_color(hit, nv, abs(dot(n, out.direction)), dot(outward, out.direction), sheet);
        out.going = true;
        out.body = !sheet;
        return out;
    }
    let v = budget(hit, outward);
    let coat = 1.0 - v.open;
    if random() < coat {
        let lobe = coat_lobe(hit, 0.0);
        let h = visible_normal(lobe, outward, random_pair());
        out.direction = reflect(-outward, h);
        let nl = dot(n, out.direction);
        if nl <= 0.0 { return out; }
        out.weight = hit.coat * schlick(vec3f(COAT_F0), dot(outward, h)) / coat * lobe_visibility(lobe, outward, out.direction);
        out.going = true;
        out.sharp = lobe.alpha < SHARP_LIMIT;
        return out;
    }
    let choice = random_pair();
    let metal = choice.x < hit.metallic;
    let glass = !metal && choice.y < hit.glass;
    let tint = select(vec3f(1.0), tint_of(hit), hit.entering);
    if glass && hit.ior == 1.0 && all(hit.f0 == vec3f(0.0)) {
        return Scatter(-outward, tint, true, true, false);
    }
    let specular = select(specular_share(v, metal), 1.0, glass);
    if !glass && random() >= specular {
        let sheet = !metal && hit.sheet > 0.0 && random() < hit.sheet;
        out.direction = cosine_hemisphere(select(n, -n, sheet));
        let nl = abs(dot(n, out.direction));
        let l = budget(hit, out.direction);
        if metal {
            out.weight = metal_energy(hit, v, l);
        } else {
            out.weight = matte_energy(hit, v, l) * matte_color(hit, nv, nl, dot(outward, out.direction), sheet);
        }
        out.weight /= v.open * (1.0 - specular);
        out.going = true;
        out.body = !metal && !sheet;
        return out;
    }
    let lobe = base_lobe(hit, 0.0);
    let h = visible_normal(lobe, outward, random_pair());
    let vh = clamp(dot(outward, h), 0.0, 1.0);
    if glass {
        let f = glass_reflection(hit, vh);
        let mirrored = mirror_of(hit, vh);
        let probability = (mirrored.x + mirrored.y + mirrored.z) / 3.0;
        if random() >= probability {
            let eta = eta_of(hit);
            let bent = refract(-outward, h, eta);
            if dot(bent, bent) == 0.0 || dot(n, bent) >= 0.0 { return out; }
            // Radiance changes by the square of the relative index.
            return Scatter(normalize(bent), tint * (eta * eta / (1.0 - probability)) * (vec3f(1.0) - f), true, true, false);
        }
        out.weight = f / probability;
    } else {
        out.weight = reflected(hit, metal, vh) / specular;
    }
    out.direction = reflect(-outward, h);
    let nl = dot(n, out.direction);
    if nl <= 0.0 { return out; }
    out.weight *= budget(hit, out.direction).open * lobe_visibility(lobe, outward, out.direction);
    out.going = true;
    out.sharp = lobe.alpha < SHARP_LIMIT;
    return out;
}

// How much of the light around it a surface returns, for the noise filter.
fn guide_color(hit: Hit, outward: vec3f) -> vec3f {
    if is_hair(hit) { return hit.color; }
    let bare = bare_color(hit, outward) * share_of(hit);
    if !has_fuzz(hit) || hit.unlit { return bare; }
    let nv = max(dot(hit.normal, outward), 0.0);
    return bare * below_fuzz(hit, nv) + hit.fuzz_color * share_of(hit) * (1.0 - below_fuzz(hit, nv));
}

fn bare_color(hit: Hit, outward: vec3f) -> vec3f {
    if hit.unlit || only_diffuse(hit) { return mix(hit.color, hit.sheet_color, hit.sheet); }
    let v = budget(hit, outward);
    let body = mix(hit.color, hit.sheet_color, hit.sheet);
    let glass = mix(tint_of(hit), vec3f(1.0), max(hit.f0.x, max(hit.f0.y, hit.f0.z)));
    let dull = v.dielectric * v.open + body_of(v) * body;
    return mix(mix(dull, glass * v.open, hit.glass), table_f0(hit, true, -1.0) * v.open, hit.metallic) + vec3f(1.0 - v.open);
}

// Fine fibers on top of a surface, as in bsdf/fuzz.rs.
fn has_fuzz(hit: Hit) -> bool {
    return GRAPHS && hit.fuzz > 0.0;
}

fn fiber_width(roughness: f32, zeltner: bool) -> f32 {
    return clamp(roughness, select(0.005, 0.01, zeltner), 1.0);
}

fn fuzz_width(hit: Hit) -> f32 {
    return fiber_width(hit.fuzz_roughness, hit.fuzz_zeltner);
}

fn fuzz_share(hit: Hit, nv: f32) -> f32 {
    return fiber_share(nv, hit.fuzz_roughness, hit.fuzz_zeltner);
}

// The share of even light that white fibers return at this cosine.
fn fiber_share(nv: f32, roughness: f32, zeltner: bool) -> f32 {
    let x = clamp(nv, 1e-4, 1.0);
    let y = fiber_width(roughness, zeltner);
    if zeltner {
        let s = y * (0.0206607 + 1.58491 * y) / (0.0379424 + y * (1.32227 + y));
        let m = y * (-0.193854 + y * (-1.14885 + y * (1.7932 - 0.95943 * y * y))) / (0.046391 + y);
        let o = y * (0.000654023 + (-0.0207818 + 0.119681 * y) * y) / (1.26264 + y * (-1.92021 + y));
        let place = (x - m) / s;
        return clamp(exp(-0.5 * place * place) / (s * sqrt(TAU)) + o, 0.0, 1.0);
    }
    let parts = vec2f(13.673, 1.0) + vec2f(-68.78018, 61.57746) * x + vec2f(799.08825, 442.78211) * y
        + vec2f(-905.00061, 2597.49308) * (x * y) + vec2f(60.28956, 121.81241) * (x * x)
        + vec2f(1086.96473, 3045.55075) * (y * y);
    return clamp(parts.x / parts.y, 0.0, 1.0);
}

// The light that the fibers leave to what is below.
fn below_fuzz(hit: Hit, nv: f32) -> f32 {
    if !has_fuzz(hit) { return 1.0; }
    return 1.0 - hit.fuzz * fuzz_share(hit, nv);
}

// The plane of view, and the change of the lobe of Zeltner and others.
struct FuzzLobe {
    along: vec3f,
    across: vec3f,
    a: f32,
    b: f32,
}

fn fuzz_lobe(hit: Hit, outward: vec3f) -> FuzzLobe {
    let n = hit.normal;
    let x = clamp(dot(n, outward), 0.0, 1.0);
    let y = fuzz_width(hit);
    let lateral = outward - n * dot(n, outward);
    let size = dot(lateral, lateral);
    var out: FuzzLobe;
    if size > 1e-12 { out.along = lateral / sqrt(size); } else { out.along = beside(n)[0]; }
    out.across = cross(n, out.along);
    out.a = (2.58126 * x + 0.813703 * y) * y / (1.0 + 0.310327 * x * x + 2.60994 * x * y);
    out.b = sqrt(1.0 - x) * (y - 1.0) * y * y * y / (0.0000254053 + 1.71228 * x - 1.71506 * x * y + 1.34174 * y * y);
    return out;
}

fn fuzz_density(hit: Hit, outward: vec3f, incoming: vec3f) -> f32 {
    let nl = dot(hit.normal, incoming);
    if nl <= 0.0 { return 0.0; }
    if !hit.fuzz_zeltner { return nl / PI; }
    let lobe = fuzz_lobe(hit, outward);
    let place = vec3f(lobe.a * dot(incoming, lobe.along) + lobe.b * nl, lobe.a * dot(incoming, lobe.across), nl);
    let change = lobe.a / dot(place, place);
    return nl / PI * change * change;
}

fn fuzz_reflection(hit: Hit, outward: vec3f, incoming: vec3f) -> vec3f {
    let nv = dot(hit.normal, outward);
    let nl = dot(hit.normal, incoming);
    let middle = outward + incoming;
    let size = dot(middle, middle);
    if nv <= 0.0 || nl <= 0.0 || size == 0.0 { return vec3f(0.0); }
    var value: f32;
    if hit.fuzz_zeltner {
        value = fuzz_share(hit, nv) * fuzz_density(hit, outward, incoming) / nl;
    } else {
        let nh = dot(hit.normal, middle) / sqrt(size);
        let sharp = 1.0 / fuzz_width(hit);
        value = (2.0 + sharp) * pow(max(1.0 - nh * nh, 0.0), sharp * 0.5) / (TAU * 4.0 * (nl + nv - nl * nv));
    }
    return hit.fuzz_color * (hit.fuzz * value);
}

fn fuzz_sample(hit: Hit, outward: vec3f) -> vec3f {
    let even = cosine_hemisphere(hit.normal);
    if !hit.fuzz_zeltner { return even; }
    let lobe = fuzz_lobe(hit, outward);
    let z = dot(even, hit.normal);
    return normalize(lobe.along * ((dot(even, lobe.along) - z * lobe.b) / lobe.a)
        + lobe.across * (dot(even, lobe.across) / lobe.a) + hit.normal * z);
}

// The coefficients of Schlick's approximation for the light that one highlight returns.
fn energy_split(cosine: f32, roughness: f32) -> vec2f {
    let r = between(roughness);
    let c = between(cosine);
    return mix(row_of(32u * r.low, c), row_of(32u * r.high, c), r.part);
}
