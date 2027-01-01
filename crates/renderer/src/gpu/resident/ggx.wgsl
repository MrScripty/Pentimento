// Isotropic GGX plus the reciprocal diffuse and metal multiple
// scattering terms from bsdf/lobes.rs. The host shares its integration
// table with this shader. All directions point away from the surface.
struct Budget {
    dielectric: vec3f,
    white: f32,
}

struct Gloss {
    n: vec3f,
    view: vec3f,
    nv: f32,
    color: vec3f,
    pigment_f0: vec3f,
    metallic: f32,
    roughness: f32,
    alpha: f32,
    probability: f32,
    glass: f32,
    eta: f32,
    incoming: Budget,
    average: Budget,
}

fn energy_coefficients(roughness: f32, cosine: f32) -> vec4f {
    let p = 31.0 * clamp(vec2f(cosine, roughness), vec2f(0), vec2f(1));
    let lo = vec2u(p);
    let hi = min(lo + vec2u(1), vec2u(31));
    let t = fract(p);
    let a = mix(maps[32u * lo.y + lo.x], maps[32u * lo.y + hi.x], t.x);
    let b = mix(maps[32u * hi.y + lo.x], maps[32u * hi.y + hi.x], t.x);
    return mix(a, b, t.y);
}

fn energy(f0: vec3f, split: vec2f) -> Budget {
    return Budget(f0 * split.x + vec3f(split.y), min(1.0, split.x + split.y));
}

fn gloss(n: vec3f, view: vec3f, color: vec3f, p: Pigment, eta: f32) -> Gloss {
    let nv = dot(n,view);
    let split = energy_coefficients(p.roughness, nv);
    let v = energy(p.f0, split.xy);
    let average = energy(p.f0, split.zw);
    let d = v.dielectric;
    let dielectric = clamp(max(d.x, max(d.y, d.z)), 0.02, 0.995);
    let probability = mix(dielectric * (1.0 - p.glass), clamp(v.white, 0.02, 0.995), p.metallic);
    let alpha = max(p.roughness * p.roughness, 0.001);
    return Gloss(n,view,nv,color,p.f0,p.metallic,p.roughness,alpha,probability,p.glass,eta,v,average);
}

fn guide(g: Gloss) -> vec3f {
    let reflection = g.incoming.dielectric;
    let matte = reflection + max(vec3f(0), vec3f(1) - reflection) * g.color;
    let f = g.pigment_f0;
    let transmitted = mix(g.color, vec3f(1), max(f.x,max(f.y,f.z)));
    return mix(mix(matte, transmitted, g.glass), g.color, g.metallic);
}

fn broad_lobes(g: Gloss, nl: f32) -> vec3f {
    let v = g.incoming;
    let l = energy(g.pigment_f0, energy_coefficients(g.roughness,nl).xy);
    let avg = g.average;
    let body = max(vec3f(0), vec3f(1) - v.dielectric)
        * max(vec3f(0), vec3f(1) - l.dielectric)
        / max(vec3f(1e-6), vec3f(1) - avg.dielectric);
    let missing = (1.0 - v.white) * (1.0 - l.white) / max(1e-6, 1.0 - avg.white);
    let f = g.color * (20.0 / 21.0) + vec3f(1.0 / 21.0);
    let multiple = f * f * avg.white / (vec3f(1) - f * (1.0 - avg.white));
    return mix(body * g.color * (1.0 - g.glass), multiple * missing, g.metallic) / PI;
}

fn smith_root(alpha: f32, cosine: f32) -> f32 {
    let x = cosine * cosine;
    return sqrt(x + alpha * alpha * (1.0 - x));
}

const CONTINUATION = 0u;
const DELTA_LIGHT = 1u;
const AREA_LIGHT = 2u;

// RGB is the BRDF times cosine. W is the marginal continuation density,
// or the pure visible-normal density for the area connection strategy.
fn reflection(g: Gloss, incoming: vec3f, technique: u32) -> vec4f {
    let nl = dot(incoming,g.n);
    if nl <= 0.0 || g.nv <= 0.0 { return vec4f(0); }
    let half_vector = normalize(g.view + incoming);
    let grazing = 1.0 - clamp(dot(g.view,half_vector),0.0,1.0);
    let square = grazing * grazing;
    let f0 = mix(g.pigment_f0,g.color,g.metallic);
    var fresnel = mix(f0, vec3f(1), square * square * grazing);
    let transmit = (1.0 - g.metallic) * g.glass;
    var reflect_probability = g.probability;
    if GLASS && transmit > 0.0 {
        let f = glass_fresnel(g, 1.0 - grazing);
        let schlick = mix(g.pigment_f0, vec3f(1), square * square * grazing);
        fresnel += transmit * (f - schlick);
        reflect_probability += transmit * (f.x + f.y + f.z) / 3.0;
    }
    // The shared CPU integrator gives analytic lamps a minimum width.
    let alpha = select(g.alpha, max(g.alpha,0.089 * 0.089), technique == DELTA_LIGHT);
    let lateral = cross(g.n, half_vector);
    let height = alpha * dot(g.n, half_vector);
    let ratio = alpha / (dot(lateral, lateral) + height * height);
    let distribution = ratio * ratio / PI;
    let root = smith_root(alpha,g.nv);
    let visibility = 2.0 * (nl * root + g.nv * smith_root(alpha,nl));
    let brdf = fresnel * (distribution / visibility) + broad_lobes(g,nl);
    let density = distribution / (2.0 * (g.nv + root));
    if technique == AREA_LIGHT { return vec4f(brdf * nl, density); }
    if !GLASS || transmit == 0.0 {
        return vec4f(brdf * nl, mix(nl / PI, density, g.probability));
    }
    let diffuse_probability = max(0.0, 1.0 - transmit - g.probability);
    return vec4f(brdf * nl, diffuse_probability * (nl / PI) + reflect_probability * density);
}

// Dupuy and Benyoub's spherical cap construction for visible GGX normals.
// Stretch the view, then unstretch the sampled half vector.
fn visible_normal(g: Gloss, u: vec2f) -> vec3f {
    let n = g.n;
    let tangent = (g.view - n * g.nv) * g.alpha;
    let len = sqrt(dot(tangent,tangent) + g.nv * g.nv);
    let z = 1.0 - u.x * (1.0 + g.nv / len);
    let radius = sqrt(max(0.0,1.0-z*z));
    let x = normalize(cross(n,select(vec3f(0,1,0),vec3f(1,0,0),abs(n.y)>0.8)));
    let phi = (2.0 * PI) * u.y;
    let lateral = tangent / len + radius * (x * cos(phi) + cross(n,x) * sin(phi));
    let half_vector = normalize(n * (g.nv / len + z) + g.alpha * lateral);
    return half_vector;
}

struct Scatter {
    direction: vec3f,
    weight: vec3f,
}

fn sample_gloss(g: Gloss, entering: bool, state: ptr<function,u32>) -> Scatter {
    let choose = pair(state);
    let u = pair(state);
    let transmit = (1.0 - g.metallic) * g.glass;
    var direction: vec3f;
    if choose.x >= g.probability + transmit {
        direction = hemisphere(g.n,u);
    } else {
        let h = visible_normal(g,u);
        if GLASS && choose.x < transmit {
            let tint = select(vec3f(1),g.color,entering);
            let vh = clamp(dot(g.view,h),0.0,1.0);
            let f = glass_fresnel(g,vh);
            let probability = (f.x + f.y + f.z) / 3.0;
            if choose.y >= probability {
                // The glass selection probability cancels against its
                // closure weight. Tint once on entry, scale radiance by eta².
                let eta = g.eta;
                let gain = (vec3f(1) - f) * tint * (eta * eta / (1.0 - probability));
                if eta == 1.0 { return Scatter(-g.view, gain); }
                let outgoing = refract(-g.view,h,eta);
                if dot(g.n,outgoing) >= 0.0 {
                    return Scatter(vec3f(0),vec3f(0));
                }
                return Scatter(normalize(outgoing), gain);
            }
        }
        direction = reflect(-g.view,h);
    }
    let response = reflection(g, direction, CONTINUATION);
    if response.w <= 0.0 { return Scatter(vec3f(0),vec3f(0)); }
    return Scatter(direction, response.xyz / response.w);
}
