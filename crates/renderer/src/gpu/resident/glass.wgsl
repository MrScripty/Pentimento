// Dielectric interfaces are entered and left in stack order. Camera rays
// that start inside one material can first encounter an unpaired exit.
struct Media {
    objects: array<u32, 16>,
    count: u32,
    left_initial: bool,
}

// Return eta_i / eta_t, or zero for contradictory boundary orientations.
// The first exit from an empty stack assumes a camera inside this material.
fn interface_eta(media: ptr<function, Media>, object: u32, entering: bool) -> f32 {
    let count = (*media).count;
    let ior = pigments[object].ior;
    if entering {
        for (var i = 0u; i < count; i++) {
            if (*media).objects[i] == object { return 0.0; }
        }
        if count == 0u { return 1.0 / ior; }
        return pigments[(*media).objects[count - 1u]].ior / ior;
    }
    if count == 0u {
        return select(ior, 0.0, (*media).left_initial);
    }
    if (*media).objects[count - 1u] != object { return 0.0; }
    if count == 1u { return ior; }
    return ior / pigments[(*media).objects[count - 2u]].ior;
}

fn cross_interface(media: ptr<function, Media>, object: u32, entering: bool) {
    if entering {
        // Only continuation rays enter the stack, bounded by MAX_BOUNCES.
        (*media).objects[(*media).count] = object;
        (*media).count++;
    } else if (*media).count > 0u {
        (*media).count--;
    } else {
        (*media).left_initial = true;
    }
}

fn contrast(a: f32, b: f32) -> f32 {
    let v = (a - b) / (a + b);
    return v * v;
}

// Unpolarized dielectric Fresnel. Match the shared surface model's
// authored F0 at normal incidence and exact critical angle at each exit.
fn glass_fresnel(g: Gloss, vh: f32) -> vec3f {
    let eta = g.eta;
    if eta == 1.0 { return g.pigment_f0; }
    let reference = contrast(eta, 1.0);
    if reference == 1.0 { return vec3f(1); }
    let k = 1.0 - eta * eta * (1.0 - vh * vh);
    if k <= 0.0 { return vec3f(1); }
    let ct = sqrt(k);
    let polarized = contrast(eta * vh, ct) + contrast(vh, eta * ct);
    let edge = clamp((polarized * 0.5 - reference) / (1.0 - reference), 0.0, 1.0);
    return mix(g.pigment_f0, vec3f(1), edge);
}

// Like the general integrator, follow the analytic-light segment straight
// through glass and tint only at entries. Delta lights have no area for a
// direction sampled by the BSDF to reach.
fn shadow_filter(origin: vec3f, incoming: vec3f, distance: f32) -> vec3f {
    var ray = Ray(origin, 0u, incoming, distance);
    var amount = vec3f(1);
    for (var i = 0u; i <= SHADOW_LIMIT; i++) {
        let hit = closest_hit(ray);
        if hit.object == MISS { return amount; }
        let p = pigments[hit.object];
        if p.glass == 0.0 || p.metallic == 1.0 { return vec3f(0); }
        if i == SHADOW_LIMIT { return vec3f(-1); }
        let boundary = surface(hit, incoming);
        amount *= p.glass * (1.0 - p.metallic);
        if boundary.entering { amount *= boundary.color; }
        if max(max(amount.x,amount.y),amount.z) < 1e-5 { return vec3f(0); }
        let next = hit.position - boundary.offset;
        let step = dot(next - ray.origin, incoming);
        if step <= 0.0 { return vec3f(-1); }
        ray.limit -= step;
        if ray.limit <= 0.0 { return amount; }
        ray.origin = next;
    }
    // A negative filter is a frame error. Never skip unknown blockers.
    return vec3f(-1);
}
