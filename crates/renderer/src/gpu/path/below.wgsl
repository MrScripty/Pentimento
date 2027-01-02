// Light that enters a surface, spreads below it and comes out elsewhere, as in below.rs.
const LEAST_BELOW = 0.0625;
const BELOW_WIDTH = 0.25;
const WHOLE = 0.998;
const MEETINGS = 16u;
const TURNS = 256u;

struct Entry {
    found: bool,
    position: vec3f,
    normal: vec3f,
    keep: vec3f,
}

fn coming_out(distance: f32, width: vec3f) -> vec3f {
    let falling = exp(-distance / (3.0 * width));
    return falling * (vec3f(1.0) + falling * falling) / (8.0 * PI * width * max(distance, 1e-9));
}

// Golubev 2019, "Sampling Burley's Normalized Diffusion Profiles".
fn distance_of(share: f32) -> f32 {
    let left = 1.0 - share;
    let g = 1.0 + 4.0 * left * (2.0 * left + sqrt(1.0 + 4.0 * left * left));
    let root = pow(g, -1.0 / 3.0);
    return 3.0 * log((1.0 + g * root * root + root) / (4.0 * left));
}

// The share of light that goes on at a turn, so that a flat body returns the color.
fn kept_at_a_turn(color: vec3f) -> vec3f {
    let b = 1.139 + 1.17 * color;
    let s = (b - sqrt(max(b * b - 0.556 * (1.0 - color), vec3f(0.0)))) / 0.278;
    return clamp(1.0 - s * s, vec3f(0.0), vec3f(1.0));
}

// Follow the light backwards through the body. False if the shape is open there.
fn walk_below(hit: Hit, out: ptr<function, Entry>) -> bool {
    let object = objects[hit.object];
    let color = clamp(matte_color(hit, 1.0, 1.0, 1.0, false), vec3f(1e-4), vec3f(1.0));
    let kept = kept_at_a_turn(color);
    let bend = abs(color - 0.8);
    let sigma = 1.0 / (hit.width * (1.85 - color + 7.0 * bend * bend * bend));
    var keep = vec3f(1.0);
    var ray = Ray(hit.position - hit.offset, -cosine_hemisphere(hit.normal), FAR);
    for (var i = 0u; i < TURNS; i++) {
        // Each color goes by its own law, as often as its light is left.
        let sum = keep.x + keep.y + keep.z;
        let u = random_pair();
        let pick = u.x * sum;
        let c = select(select(2u, 1u, pick < keep.x + keep.y), 0u, pick < keep.x);
        let way = -log(max(1.0 - u.y, 1e-37)) / sigma[c];
        // The first look tells whether there is another side at all.
        if i > 0u { ray.limit = way; }
        let next = intersect(ray, object.root, object.root_count, false);
        if i == 0u && next.triangle == NONE { return false; }
        let left = select(vec3f(FAR), sigma, keep > vec3f(0.0));
        let least = min(left.x, min(left.y, left.z));
        let rest = min(vec3f(least) - sigma, vec3f(0.0));
        if next.triangle != NONE && next.distance <= way {
            let through = exp(rest * next.distance);
            keep *= through * (sum / dot(keep, through));
            let tri = triangle_at(next.triangle, hit.object);
            let across = cross(tri.b - tri.a, tri.c - tri.a);
            let area = length(across);
            if area == 0.0 { return true; }
            let plane = across * (sign_of(dot(across, ray.direction)) / area);
            var normal = authored_normal(object, corners_of(object, tri.face), next.weights, plane, false);
            normal *= sign_of(dot(normal, plane));
            if dot(normal, hit.normal) <= 0.0 { keep *= hit.below_glow; }
            // The diffuse reflection that follows has the color already.
            *out = Entry(true, next.position, normal, keep / color);
            return true;
        }
        let through = sigma * exp(rest * way);
        keep *= kept * through * (sum / dot(keep, through));
        let most = max(keep.x, max(keep.y, keep.z));
        if most < 1.0 {
            if random() >= most { return true; }
            keep /= most;
        }
        ray.origin += ray.direction * way;
        let turn = random_pair();
        let height = 1.0 - 2.0 * turn.x;
        let wide = sqrt(max(1.0 - height * height, 0.0));
        ray.direction = vec3f(wide * cos(TAU * turn.y), wide * sin(TAU * turn.y), height);
    }
    *out = Entry(true, hit.position, hit.normal, keep / color);
    return true;
}

// Where light that leaves at a point entered the object.
fn entry_of(hit: Hit) -> Entry {
    var out: Entry;
    if walk_below(hit, &out) { return out; }
    let side = beside(hit.normal);
    // Rays along the surface find what stands steeply beside the point.
    let axes = array(hit.normal, side[0], side[1]);
    let shares = array(0.5, 0.25, 0.25);
    let pick = random_pair();
    let axis = select(select(2u, 1u, pick.x < 0.75), 0u, pick.x < 0.5);
    let along = axes[axis];
    let a = axes[(axis + 1u) % 3u];
    let b = axes[(axis + 2u) % 3u];
    let color = min(u32(pick.y * 3.0), 2u);
    let u = random_pair();
    let distance = distance_of(u.x * WHOLE) * hit.width[color];
    let farthest = distance_of(WHOLE) * hit.width[color];
    let angle = TAU * u.y;
    let reach = sqrt(max(farthest * farthest - distance * distance, 0.0));
    let start = hit.position + (a * cos(angle) + b * sin(angle)) * distance + along * reach;

    // Any of the surfaces on the way may be the one. Each gets the same chance.
    let object = objects[hit.object];
    var chosen: Contact;
    chosen.triangle = NONE;
    var count = 0.0;
    var ray = Ray(start, -along, 2.0 * reach);
    for (var i = 0u; i < MEETINGS; i++) {
        let next = intersect(ray, object.root, object.root_count, false);
        if next.triangle == NONE { break; }
        count += 1.0;
        if random() * count <= 1.0 { chosen = next; }
        let p = abs(next.position);
        let step = next.distance + 1e-5 * max(max(p.x, max(p.y, p.z)), 1.0);
        ray.origin -= along * step;
        ray.limit -= step;
        if ray.limit <= 0.0 { break; }
    }
    if chosen.triangle == NONE { return out; }
    let tri = triangle_at(chosen.triangle, hit.object);
    let across = cross(tri.b - tri.a, tri.c - tri.a);
    let area = length(across);
    if area == 0.0 { return out; }
    var plane = across / area;
    var normal = authored_normal(object, corners_of(object, tri.face), chosen.weights, plane, false);
    plane *= sign_of(dot(plane, normal));
    // An object may be seen from inside.
    if !hit.entering { normal = -normal; }

    let offset = chosen.position - hit.position;
    let apart = length(offset);
    var chance = 0.0;
    for (var i = 0u; i < 3u; i++) {
        let lateral = length(offset - axes[i] * dot(offset, axes[i]));
        // The farther a color goes, the longer the rays that look for it.
        let light = coming_out(lateral, hit.width) / WHOLE;
        let reaches = vec3f(apart) <= distance_of(WHOLE) * hit.width;
        let found = select(vec3f(0.0), light, reaches);
        chance += shares[i] * (found.x + found.y + found.z) / 3.0 * abs(dot(plane, axes[i]));
    }
    if chance <= 0.0 { return out; }
    out.keep = coming_out(apart, hit.width) * count / chance;
    if dot(normal, hit.normal) <= 0.0 { out.keep *= hit.below_glow; }
    out.position = chosen.position;
    out.normal = normal;
    out.found = true;
    return out;
}
