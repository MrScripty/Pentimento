// Layout and tag values are shared with resident/lamps.rs. Positions,
// full-diameter vectors and normalized directions use world coordinates.
struct Lamp {
    vector: vec3f,
    kind: u32,
    energy: vec3f,
    shadows: u32,
    normal: vec3f,
    area: f32,
    axis_u: vec3f,
    cos_inner: f32,
    axis_v: vec3f,
    cos_outer: f32,
}

const DIRECTIONAL = 0u;
const POINT = 1u;
const SPOT = 2u;
const RECTANGLE = 3u;
const DISK = 4u;

fn spot_gain(lamp: Lamp, incoming: vec3f) -> f32 {
    let cosine = -dot(lamp.normal, incoming);
    if cosine < lamp.cos_outer { return 0.0; }
    // Equal inner and outer cutoffs describe a hard edge.
    if cosine >= lamp.cos_inner { return 1.0; }
    let t = (cosine - lamp.cos_outer) / (lamp.cos_inner - lamp.cos_outer);
    return t * t * (3.0 - 2.0 * t);
}

// Intersect a direction sampled from the visible GGX normals with the
// emitter plane. The dual basis also handles nonorthogonal diameters.
fn area_distance(lamp: Lamp, origin: vec3f, incoming: vec3f) -> f32 {
    let cosine = -dot(lamp.normal, incoming);
    if cosine <= 0.0 { return 0.0; }
    let base = origin - lamp.vector;
    let distance = dot(base, lamp.normal) / cosine;
    if distance <= 0.0 { return 0.0; }
    let p = base + incoming * distance;
    let uv = vec2f(dot(cross(p, lamp.axis_v), lamp.normal),
                   dot(cross(lamp.axis_u, p), lamp.normal))
           / dot(cross(lamp.axis_u, lamp.axis_v), lamp.normal);
    if lamp.kind == DISK {
        if dot(uv,uv) > 0.25 { return 0.0; }
    } else if any(abs(uv) > vec2f(0.5)) {
        return 0.0;
    }
    return distance;
}

fn illumination(origin: vec3f, n: vec3f, face: vec3f, g: Gloss, state: ptr<function,u32>) -> vec4f {
    var irradiance = vec3f(0);
    for (var i = 0u; i < camera.light_count; i++) {
        let lamp = lamps[i];
        let extended = lamp.kind == RECTANGLE || lamp.kind == DISK;
        let attempts = select(1u, 2u, GGX && extended);
        for (var attempt = 0u; attempt < attempts; attempt++) {
            var incoming = lamp.vector;
            var limit = FAR;
            var energy = lamp.energy;
            if attempt == 1u {
                let h = visible_normal(g, pair(state));
                incoming = normalize(reflect(-g.view,h));
                limit = area_distance(lamp, origin, incoming);
                if limit <= 0.0 { continue; }
            } else if lamp.kind != DIRECTIONAL {
                var delta = lamp.vector - origin;
                if extended {
                    let u = pair(state);
                    var uv = u - vec2f(0.5);
                    if lamp.kind == DISK { uv = disk(u.yx) * 0.5; }
                    delta += lamp.axis_u * uv.x + lamp.axis_v * uv.y;
                }
                let d2 = dot(delta, delta);
                if d2 <= 0.0 { continue; }
                limit = sqrt(d2);
                incoming = delta / limit;
                if lamp.kind == POINT {
                    energy /= 4.0 * PI * max(d2, 1e-10);
                } else if lamp.kind == SPOT {
                    let gain = spot_gain(lamp, incoming);
                    if gain <= 0.0 { continue; }
                    energy *= gain / max(d2, 1e-10);
                }
            }
            let angle = dot(n, incoming);
            if angle <= 0.0 || dot(face, incoming) <= 0.0 { continue; }
            var pdf = 0.0;
            if extended {
                let cosine = -dot(lamp.normal, incoming);
                if cosine <= 0.0 { continue; }
                pdf = limit * limit / (lamp.area * cosine);
                if !(pdf > 0.0 && pdf <= FAR) { continue; }
            }
            if lamp.shadows != 0u {
                if GLASS {
                    let tint = shadow_filter(origin, incoming, limit);
                    if tint.x < 0.0 { return vec4f(0,0,0,-2); }
                    energy *= tint;
                } else if closest_hit(Ray(origin, 0u, incoming, limit)).object != MISS {
                    continue;
                }
            }
            if GGX {
                let response = reflection(g, incoming, select(DELTA_LIGHT, AREA_LIGHT, extended));
                // One draw from each strategy. The balance heuristic gives
                // the same combined denominator to both projected BRDFs.
                if extended { energy /= pdf + response.w; }
                irradiance += energy * response.xyz;
            } else {
                if extended { energy /= pdf; }
                irradiance += energy * angle;
            }
        }
    }
    return vec4f(irradiance,0);
}
