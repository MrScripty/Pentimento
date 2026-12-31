// Geometry, images and materials of the packed scene. The layouts are those of scene.rs,
// and the shading follows surface.rs.
struct Node {
    low_a: vec3f,
    child_a: u32,
    high_a: vec3f,
    child_b: u32,
    low_b: vec3f,
    count_a: u32,
    high_b: vec3f,
    count_b: u32,
}

struct Triangle {
    a: vec3f,
    object: u32,
    b: vec3f,
    face: u32,
    c: vec3f,
    // Nothing can shine through.
    solid: u32,
}

// Places in the array of attributes, or NONE.
struct Object {
    corners: u32,
    normals: u32,
    uvs: u32,
    colors: u32,
    look: u32,
    root: u32,
    root_count: u32,
    padding: u32,
}

struct Look {
    base: vec4f,
    // Weight of the exposure in w.
    emission: vec4f,
    // Reflections in w.
    f0: vec4f,
    // Metallic, roughness, index of refraction, alpha threshold.
    surface: vec4f,
    // Transmission, finish coat, glow, sheen.
    finish: vec4f,
    // Coat, its roughness, scatter, glow of the body.
    coat: vec4f,
    // Through in w.
    reach: vec4f,
    // Scale of the texture of the reach in w.
    far_color: vec4f,
    uv: vec4f,
    shift: vec4f,
    // Base, normal, surface, occlusion.
    maps_a: vec4u,
    // Emission, reflectance, finish, amounts.
    maps_b: vec4u,
    // Reach, far color, flags.
    maps_c: vec4u,
}

struct Image {
    page: u32,
    first: u32,
    width: u32,
    height: u32,
    kind: u32,
    flags: u32,
    padding_a: u32,
    padding_b: u32,
}

struct Ray {
    origin: vec3f,
    direction: vec3f,
    limit: f32,
}

struct Contact {
    position: vec3f,
    // Index of the packed triangle, or NONE.
    triangle: u32,
    weights: vec3f,
    distance: f32,
}

@group(0) @binding(0) var<storage, read> nodes: array<Node>;
@group(0) @binding(1) var<storage, read> triangles: array<Triangle>;
@group(0) @binding(2) var<storage, read> attributes: array<u32>;
@group(0) @binding(3) var<storage, read> objects: array<Object>;
@group(0) @binding(4) var<storage, read> looks: array<Look>;
@group(0) @binding(5) var<storage, read> images: array<Image>;
@group(0) @binding(6) var<storage, read> tables: array<vec2f>;
@group(1) @binding(0) var<storage, read> page_0: array<u32>;
@group(1) @binding(1) var<storage, read> page_1: array<u32>;
@group(1) @binding(2) var<storage, read> page_2: array<u32>;
@group(1) @binding(3) var<storage, read> page_3: array<u32>;

const NONE = 0xffffffffu;
const FAR = 3.402823466e+38;
const PI = 3.141592653589793;
const TAU = 6.283185307179586;

const UNLIT = 1u;
const FLIP_Y = 2u;
const MASK = 4u;
const BLEND = 8u;

const BYTES = 0u;
const HALVES = 1u;
const FLOATS = 2u;
const NUMBERS = 3u;
const SRGB = 1u;
const REPEATS = 2u;

fn enters(low: vec3f, high: vec3f, ray: Ray, inverse: vec3f, limit: f32) -> f32 {
    // A ray parallel to a slab either never enters it or remains inside.
    let parallel = ray.direction == vec3f(0.0);
    if any(parallel & ((ray.origin < low) | (ray.origin > high))) { return FAR; }
    let a = (low - ray.origin) * inverse;
    let b = (high - ray.origin) * inverse;
    let near = select(min(a, b), vec3f(0.0), parallel);
    let last = select(max(a, b), vec3f(limit), parallel);
    let start = max(max(near.x, near.y), max(0.0, near.z));
    let end = min(min(last.x, last.y), min(limit, last.z));
    return select(FAR, start, start <= end * 1.0000005 + 1.1754944e-38);
}

// Project onto a plane perpendicular to the dominant axis. Shared edges get the same
// projected endpoints whatever the winding of the triangle is.
fn project(p: vec3f, axis: vec3u, shear: vec3f) -> vec3f {
    let z = p[axis.z];
    return vec3f(vec2f(p[axis.x], p[axis.y]) - z * shear.xy, z * shear.z);
}

fn edge(a: vec3f, b: vec3f) -> f32 {
    return a.x * b.y - a.y * b.x;
}

const STACK = 64u;
var<private> stack: array<vec2u, STACK>;

// The nearest surface below a node, or below the triangles of a leaf if `count` is not
// zero. With `any_solid` the first thing that holds back all light ends the search.
fn intersect(ray: Ray, root: u32, root_count: u32, any_solid: bool) -> Contact {
    let d = ray.direction;
    let inverse = 1.0 / select(d, vec3f(1.0), d == vec3f(0.0));
    let major = select(0u, 1u, abs(d.y) > abs(d.x));
    let z = select(major, 2u, abs(d.z) > abs(d[major]));
    let axis = vec3u((z + 1u) % 3u, (z + 2u) % 3u, z);
    let shear = vec3f(d[axis.x], d[axis.y], 1.0) * inverse[z];

    var nearest = ray.limit;
    var hit = Contact(vec3f(0.0), NONE, vec3f(0.0), FAR);
    var height = 0u;
    var next = vec2u(root, root_count);
    if d[z] == 0.0 || root == NONE { return hit; }
    loop {
        var found = NONE;
        if next.y > 0u {
            for (var i = next.x; i < next.x + next.y; i++) {
                let a = project(triangles[i].a - ray.origin, axis, shear);
                let b = project(triangles[i].b - ray.origin, axis, shear);
                let c = project(triangles[i].c - ray.origin, axis, shear);
                let areas = vec3f(edge(b, c), edge(c, a), edge(a, b));
                let total = areas.x + areas.y + areas.z;
                if total == 0.0 { continue; }
                let weights = areas / total;
                if any(weights < vec3f(-1.0e-7)) { continue; }
                let t = dot(weights, vec3f(a.z, b.z, c.z));
                if t > 0.0 && t < nearest {
                    nearest = t;
                    hit.triangle = i;
                    hit.weights = weights;
                    if any_solid && triangles[i].solid != 0u { found = i; break; }
                }
            }
            if found != NONE { break; }
        } else {
            let node = nodes[next.x];
            let a = enters(node.low_a, node.high_a, ray, inverse, nearest);
            let b = enters(node.low_b, node.high_b, ray, inverse, nearest);
            let left = vec2u(node.child_a, node.count_a);
            let right = vec2u(node.child_b, node.count_b);
            if a < FAR && b < FAR {
                // Visit the nearer child first, so the farther one is usually culled.
                let first = a <= b;
                stack[height] = select(left, right, first);
                height++;
                next = select(right, left, first);
                continue;
            }
            if a < FAR { next = left; continue; }
            if b < FAR { next = right; continue; }
        }
        if height == 0u { break; }
        height--;
        next = stack[height];
    }
    if hit.triangle != NONE {
        let tri = triangles[hit.triangle];
        let w = clamp(hit.weights, vec3f(0.0), vec3f(1.0));
        hit.weights = w;
        hit.position = tri.a * w.x + tri.b * w.y + tri.c * w.z;
        hit.distance = nearest;
    }
    return hit;
}

fn word(page: u32, at: u32) -> u32 {
    switch page {
        case 0u: { return page_0[at]; }
        case 1u: { return page_1[at]; }
        case 2u: { return page_2[at]; }
        default: { return page_3[at]; }
    }
}

fn srgb_to_linear(v: vec3f) -> vec3f {
    let curve = pow((v + vec3f(0.055)) / 1.055, vec3f(2.4));
    return select(curve, v / 12.92, v <= vec3f(0.04045));
}

fn texel(image: Image, xy: vec2i, color: bool) -> vec4f {
    let size = vec2i(i32(image.width), i32(image.height));
    var p = clamp(xy, vec2i(0), size - vec2i(1));
    if (image.flags & REPEATS) != 0u {
        // The footprint crosses each border by one at most.
        p = select(xy, size - vec2i(1), xy < vec2i(0));
        p = select(p, vec2i(0), p >= size);
    }
    let at = u32(p.y) * image.width + u32(p.x);
    switch image.kind {
        case BYTES: {
            let v = unpack4x8unorm(word(image.page, image.first + at));
            if color && (image.flags & SRGB) != 0u {
                return vec4f(srgb_to_linear(v.xyz), v.w);
            }
            return v;
        }
        case HALVES: {
            let i = image.first + 2u * at;
            return vec4f(unpack2x16float(word(image.page, i)), unpack2x16float(word(image.page, i + 1u)));
        }
        case FLOATS: {
            let i = image.first + 4u * at;
            return bitcast<vec4f>(vec4u(word(image.page, i), word(image.page, i + 1u),
                word(image.page, i + 2u), word(image.page, i + 3u)));
        }
        default: {
            return vec4f(vec3f(bitcast<f32>(word(image.page, image.first + at))), 1.0);
        }
    }
}

// Interpolate around a place in texels.
fn blend(image: Image, place: vec2f, color: bool) -> vec4f {
    let corner = vec2i(floor(place));
    let t = place - floor(place);
    let top = mix(texel(image, corner, color), texel(image, corner + vec2i(1, 0), color), t.x);
    let bottom = mix(texel(image, corner + vec2i(0, 1), color), texel(image, corner + vec2i(1, 1), color), t.x);
    return mix(top, bottom, t.y);
}

fn sample_image(image: Image, uv: vec2f, color: bool) -> vec4f {
    let at = select(clamp(uv, vec2f(0.0), vec2f(1.0)), uv - floor(uv), (image.flags & REPEATS) != 0u);
    return blend(image, at * vec2f(f32(image.width), f32(image.height)) - vec2f(0.5), color);
}

fn data_map(index: u32, uv: vec2f) -> vec4f {
    return sample_image(images[index], uv, false);
}

fn color_map(index: u32, uv: vec2f, textured: bool) -> vec4f {
    if index == NONE || !textured { return vec4f(1.0); }
    let image = images[index];
    let v = sample_image(image, uv, true);
    // Extended colors were converted when they were packed.
    if image.kind != BYTES { return v; }
    return vec4f(view.to_working * v.xyz, v.w);
}

fn unpack_normal(bits: u32) -> vec3f {
    if bits == 0x80008000u { return vec3f(0.0); }
    let e = unpack2x16snorm(bits);
    var n = vec3f(e, 1.0 - abs(e.x) - abs(e.y));
    let fold = max(-n.z, 0.0);
    n.x += select(fold, -fold, n.x >= 0.0);
    n.y += select(fold, -fold, n.y >= 0.0);
    return normalize(n);
}

fn corner_vector(first: u32, vertex: u32) -> vec4f {
    let i = first + 4u * vertex;
    return bitcast<vec4f>(vec4u(attributes[i], attributes[i + 1u], attributes[i + 2u], attributes[i + 3u]));
}

struct Hit {
    found: bool,
    object: u32,
    position: vec3f,
    normal: vec3f,
    // Geometric normal towards the ray, long enough to clear the triangle.
    offset: vec3f,
    light_cosine: f32,
    entering: bool,
    unlit: bool,
    opacity: f32,
    occlusion: f32,
    ior: f32,
    f0: vec3f,
    color: vec3f,
    emission: vec3f,
    metallic: f32,
    roughness: f32,
    glass: f32,
    coat: f32,
    coat_roughness: f32,
    sheen: f32,
    sheet: f32,
    sheet_color: vec3f,
    // Light that spreads below the surface.
    below: f32,
    width: vec3f,
    below_glow: f32,
}

// The interpolated normal of the object, or that of the face.
fn authored_normal(object: Object, corners: vec3u, w: vec3f, face: vec3f) -> vec3f {
    let n = w.x * unpack_normal(attributes[object.normals + corners.x])
        + w.y * unpack_normal(attributes[object.normals + corners.y])
        + w.z * unpack_normal(attributes[object.normals + corners.z]);
    let square = dot(n, n);
    if square > 1e-24 { return n / sqrt(square); }
    return face;
}

fn corners_of(object: Object, face: u32) -> vec3u {
    let i = object.corners + 3u * face;
    return vec3u(attributes[i], attributes[i + 1u], attributes[i + 2u]);
}

fn uv_of(object: Object, vertex: u32) -> vec2f {
    let i = object.uvs + 2u * vertex;
    return bitcast<vec2f>(vec2u(attributes[i], attributes[i + 1u]));
}

fn surface(contact: Contact, direction: vec3f) -> Hit {
    let tri = triangles[contact.triangle];
    let object = objects[tri.object];
    let look = looks[object.look];
    let flags = look.maps_c.z;
    let w = contact.weights;
    let corners = corners_of(object, tri.face);
    let across = cross(tri.b - tri.a, tri.c - tri.a);
    let face_length = length(across);
    var plane = across / max(face_length, 1e-37);
    let authored = authored_normal(object, corners, w, plane);
    if face_length == 0.0 { plane = authored; }

    var hit: Hit;
    hit.found = true;
    hit.object = tri.object;
    hit.position = contact.position;
    var normal = authored;
    let entering = dot(normal, direction) <= 0.0;

    let textured = object.uvs != NONE;
    var uv = vec2f(0.0);
    var uvs: array<vec2f, 3>;
    if textured {
        uvs = array(uv_of(object, corners.x), uv_of(object, corners.y), uv_of(object, corners.z));
        let raw = uvs[0] * w.x + uvs[1] * w.y + uvs[2] * w.z;
        uv = look.uv.xy * raw.x + look.uv.zw * raw.y + look.shift.xy;
    }
    var base = look.base;
    if object.colors != NONE {
        let c = corner_vector(object.colors, corners.x) * w.x
            + corner_vector(object.colors, corners.y) * w.y
            + corner_vector(object.colors, corners.z) * w.z;
        base *= vec4f(view.to_working * c.xyz, c.w);
    }
    base *= color_map(look.maps_a.x, uv, textured);
    hit.unlit = (flags & UNLIT) != 0u;
    hit.color = select(clamp(base.xyz, vec3f(0.0), vec3f(1.0)), base.xyz, hit.unlit);
    hit.opacity = 1.0;
    if (flags & MASK) != 0u { hit.opacity = select(0.0, 1.0, base.w >= look.surface.w); }
    if (flags & BLEND) != 0u { hit.opacity = clamp(base.w, 0.0, 1.0); }

    // Glass, coat, glow and sheen.
    var finish = look.finish;
    if look.maps_b.z != NONE && textured { finish = data_map(look.maps_b.z, uv); }
    var rough = vec4f(1.0);
    if look.maps_a.z != NONE && textured { rough = data_map(look.maps_a.z, uv); }
    hit.occlusion = 1.0;
    if look.maps_a.w != NONE && textured { hit.occlusion = data_map(look.maps_a.w, uv).x; }

    var reflections = look.f0.w;
    var scatter = look.coat.z;
    var glow = look.coat.w;
    var through = look.reach.w;
    var reach = look.reach.xyz;
    var far_color = look.far_color.xyz;
    if look.maps_b.w != NONE && textured {
        let amounts = data_map(look.maps_b.w, uv);
        reflections = amounts.x;
        scatter = amounts.y;
        glow = min(amounts.z / max(scatter, 1e-3), 1.0);
        through = amounts.w;
        reach = vec3f(0.0);
        if look.maps_c.x != NONE {
            reach = data_map(look.maps_c.x, uv).xyz * look.far_color.w / max(scatter, 1e-3);
        }
        far_color = vec3f(0.0);
        if look.maps_c.y != NONE {
            far_color = min(data_map(look.maps_c.y, uv).xyz / max(through, 1e-3), vec3f(1.0));
        }
    }
    if look.maps_b.y != NONE && textured { reflections *= data_map(look.maps_b.y, uv).w; }

    if look.maps_a.y != NONE && textured {
        let first = uvs[1] - uvs[0];
        let second = uvs[2] - uvs[0];
        let determinant = first.x * second.y - first.y * second.x;
        if abs(determinant) > 1e-12 {
            let raw = ((tri.b - tri.a) * second.y - (tri.c - tri.a) * first.y) / determinant;
            let lateral = raw - normal * dot(raw, normal);
            let size = dot(lateral, lateral);
            if size > 0.0 {
                let tangent = lateral / sqrt(size);
                let side = sign_of(dot(across, normal)) * sign_of(determinant);
                let other = cross(normal, tangent) * side;
                var t = data_map(look.maps_a.y, uv).xyz * 2.0 - 1.0;
                if (flags & FLIP_Y) != 0u { t.y = -t.y; }
                let bent = tangent * t.x + other * t.y + normal * t.z;
                let mapped = normalize(bent);
                if dot(bent, bent) > 1e-24 && (dot(mapped, direction) <= 0.0) == entering {
                    normal = mapped;
                }
            }
        }
    }
    if !entering { normal = -normal; }
    hit.normal = normal;
    hit.entering = entering;

    hit.sheet = through;
    hit.sheet_color = clamp(view.to_working * far_color, vec3f(0.0), vec3f(1.0));
    let share = clamp((scatter * (1.0 - finish.x) - LEAST_BELOW) / (1.0 - LEAST_BELOW), 0.0, 1.0);
    if share > 0.0 && max(reach.x, max(reach.y, reach.z)) > 1e-6 && hit.opacity >= 1.0 {
        hit.below = share;
        hit.width = max(reach * BELOW_WIDTH, vec3f(1e-7));
        hit.below_glow = glow;
    }
    hit.ior = look.surface.z;
    hit.f0 = clamp(look.f0.xyz * reflections * reflections, vec3f(0.0), vec3f(1.0));
    hit.coat_roughness = select(look.coat.y, 0.12, finish.y >= look.coat.x);
    hit.glass = clamp(finish.x, 0.0, 1.0);
    hit.coat = clamp(max(finish.y, look.coat.x), 0.0, 1.0);
    hit.sheen = clamp(finish.w, 0.0, 1.0);
    hit.metallic = clamp(look.surface.x * rough.z, 0.0, 1.0);
    hit.roughness = clamp(look.surface.y * rough.y, 0.0, 1.0);
    if hit.unlit {
        hit.emission = hit.color * view.unit;
    } else {
        let weight = look.emission.w;
        hit.emission = look.emission.xyz * color_map(look.maps_b.x, uv, textured).xyz
            * (view.exposure_unit * (1.0 - weight) + weight)
            + base.xyz * (4.0 * finish.z * view.exposure_unit);
    }

    let facing = dot(plane, direction);
    let toward = select(plane, -plane, facing > 0.0);
    hit.light_cosine = abs(facing);
    // Project the rounding error of the reconstruction onto the face normal.
    let scale = abs(tri.a) * w.x + abs(tri.b) * w.y + abs(tri.c) * w.z;
    hit.offset = toward * max(4.768371582e-7 * dot(abs(toward), scale), 1e-7);
    if is_boundary(hit) {
        // The unperturbed normal selects the outside, then the face decides which side
        // was hit.
        let outside = dot(authored, hit.offset) >= 0.0;
        if outside != hit.entering {
            hit.entering = outside;
            hit.normal = toward;
        }
    }
    return hit;
}

fn sign_of(v: f32) -> f32 {
    return select(1.0, -1.0, v < 0.0);
}

fn is_boundary(hit: Hit) -> bool {
    return hit.glass > 0.0 && hit.metallic < 1.0 && !hit.unlit;
}

// Two directions at right angles to a unit vector and to each other.
fn beside(n: vec3f) -> mat2x3f {
    let side = sign_of(n.z);
    let a = -1.0 / (side + n.z);
    let b = n.x * n.y * a;
    return mat2x3f(vec3f(1.0 + side * n.x * n.x * a, side * b, -side * n.x),
        vec3f(b, side + n.y * n.y * a, -n.y));
}

fn any_nonfinite(v: vec4f) -> bool {
    return any((bitcast<vec4u>(v) & vec4u(0x7f800000u)) == vec4u(0x7f800000u));
}
