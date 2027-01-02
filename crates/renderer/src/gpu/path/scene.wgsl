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
    // See the constants.
    kind: u32,
}

// Nothing can shine through.
const SOLID = 1u;
// The corners are those at moment zero.
const MOVING = 2u;

// Places in the array of attributes, or NONE.
struct Object {
    corners: u32,
    normals: u32,
    uvs: u32,
    colors: u32,
    look: u32,
    root: u32,
    root_count: u32,
    // Its graph with what that needs of the object.
    graph: u32,
    // Its later places, see triangle_at.
    motion: u32,
    // The world from the shape and back, if it shares that, and where the shape is in the
    // tree.
    place: u32,
    inner: u32,
    inner_count: u32,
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
    // Dispersion in z.
    shift: vec4f,
    // Stretch of the highlight and its turn, film in nanometres and its index.
    fine: vec4f,
    // For strands: roughness around them and the tilt of their scales.
    hair: vec4f,
    // Pictures or NONE in the order of the constants, and flags last.
    maps: array<vec4u, 3>,
}

const BASE = 0u;
const NORMAL = 1u;
const SURFACE = 2u;
const OCCLUSION = 3u;
const EMISSION = 4u;
const REFLECTANCE = 5u;
const FINISH = 6u;
const AMOUNTS = 7u;
const REACH = 8u;
const FAR_COLOR = 9u;
const MAPS = 10u;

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
    object: u32,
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
// A picture of a graph in the colors of Rec. 709.
const REC709 = 4u;

// Something moves while the shutter is open. Each path has one moment, from zero to one.
override MOTION: bool = false;
var<private> moment: f32;

// Which two places of an object a moment lies between, and how far it is from the first.
struct Step {
    before: u32,
    count: u32,
    vertices: u32,
    part: f32,
}

// An object that moves begins with the number of its later places and that of its vertices.
// Then come its frames, the first one included, and the vertices and normals of the later
// places, one place after the other.
const FRAMES = 2u;

fn step_at(motion: u32) -> Step {
    let count = attributes[motion];
    let place = moment * f32(count);
    let before = min(u32(place), count - 1u);
    return Step(before, count, attributes[motion + 1u], place - f32(before));
}

fn later_place(motion: u32, step: Step, later: u32, vertex: u32) -> vec3f {
    let at = motion + FRAMES + 12u * (step.count + 1u) + 3u * (later * step.vertices + vertex);
    return bitcast<vec3f>(vec3u(attributes[at], attributes[at + 1u], attributes[at + 2u]));
}

// Hair: a piece of a strand has both radii in place of the last corner of a triangle.
override STRANDS: bool = false;
const STRAND = 4u;
// Pieces reach over their ends by this part of their radius.
const OVERLAP = 0.25;

// Where a ray is nearest to the middle of a strand, as in strands.rs: the distance, and the
// places along and across it.
fn touch(tri: Triangle, ray: Ray, limit: f32) -> vec3f {
    let e = tri.b - tri.a;
    let w = ray.origin - tri.a;
    let dd = dot(ray.direction, ray.direction);
    let de = dot(ray.direction, e);
    let ee = dot(e, e);
    let apart = dd * ee - de * de;
    let none = vec3f(-1.0, 0.0, 0.0);
    if apart <= 1e-6 * dd * ee { return none; }
    let ew = dot(e, w);
    let t = (de * ew - ee * dot(ray.direction, w)) / apart;
    if !(t > 0.0 && t < limit) { return none; }
    let along = (ew + de * t) / ee;
    let inside = clamp(along, 0.0, 1.0);
    let radius = mix(tri.c.x, tri.c.y, inside);
    if radius <= 0.0 || abs(along - inside) * sqrt(ee) > OVERLAP * radius { return none; }
    let side = cross(e, -ray.direction);
    let across = -dot(w + ray.direction * t - e * along, side) / length(side);
    if abs(across) > radius { return none; }
    return vec3f(t, inside, across / radius);
}

// Some objects share a shape, which is kept where it was made.
override COPIES: bool = false;

// The world from a shape, and 12 words later the way back. Directions have no weight.
fn placed(at: u32, v: vec3f, weight: f32) -> vec3f {
    var m: array<vec3f, 4>;
    for (var i = 0u; i < 4u; i++) {
        m[i] = bitcast<vec3f>(vec3u(attributes[at + 3u * i], attributes[at + 3u * i + 1u], attributes[at + 3u * i + 2u]));
    }
    return m[0] * v.x + m[1] * v.y + m[2] * v.z + m[3] * weight;
}

// A triangle of an object where it is at the moment.
fn triangle_at(index: u32, number: u32) -> Triangle {
    var tri = triangles[index];
    if COPIES {
        tri.object = number;
        let place = objects[number].place;
        if place != NONE {
            tri.a = placed(place, tri.a, 1.0);
            tri.b = placed(place, tri.b, 1.0);
            if STRANDS && (tri.kind & STRAND) != 0u {
                let x = placed(place, vec3f(1.0, 0.0, 0.0), 0.0);
                let y = placed(place, vec3f(0.0, 1.0, 0.0), 0.0);
                let z = placed(place, vec3f(0.0, 0.0, 1.0), 0.0);
                tri.c *= pow(abs(dot(x, cross(y, z))), 1.0 / 3.0);
                return tri;
            }
            tri.c = placed(place, tri.c, 1.0);
            return tri;
        }
    }
    if !MOTION || (tri.kind & MOVING) == 0u { return tri; }
    let object = objects[tri.object];
    let corners = corners_of(object, tri.face);
    let step = step_at(object.motion);
    var places = array(tri.a, tri.b, tri.c);
    for (var i = 0u; i < 3u; i++) {
        var start = places[i];
        if step.before > 0u { start = later_place(object.motion, step, step.before - 1u, corners[i]); }
        places[i] = start + (later_place(object.motion, step, step.before, corners[i]) - start) * step.part;
    }
    tri.a = places[0];
    tri.b = places[1];
    if !STRANDS || (tri.kind & STRAND) == 0u { tri.c = places[2]; }
    return tri;
}

fn normal_at(object: Object, vertex: u32, strand: bool) -> vec3f {
    let first = unpack_normal(attributes[object.normals + vertex]);
    if COPIES && object.place != NONE {
        // Strands have their direction in place of a normal.
        if STRANDS && strand { return placed(object.place, first, 0.0); }
        var back: vec3f;
        for (var i = 0u; i < 3u; i++) {
            let at = object.place + 12u + 3u * i;
            back[i] = dot(bitcast<vec3f>(vec3u(attributes[at], attributes[at + 1u], attributes[at + 2u])), first);
        }
        let size = dot(back, back);
        return select(vec3f(0.0), back / sqrt(size), size > 0.0);
    }
    if !MOTION || object.motion == NONE { return first; }
    let step = step_at(object.motion);
    let normals = object.motion + FRAMES + 12u * (step.count + 1u) + 3u * step.count * step.vertices + vertex;
    var start = first;
    if step.before > 0u { start = unpack_normal(attributes[normals + (step.before - 1u) * step.vertices]); }
    return mix(start, unpack_normal(attributes[normals + step.before * step.vertices]), step.part);
}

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
// A node, or triangles with their count in the upper bits, and the distance to its box.
var<private> stack: array<vec2u, STACK>;
const COUNT_SHIFT = 28u;
const PLACE = 0x0fffffffu;
// In place of the count: an object that shares its shape, and the way back from there.
const ENTER = 15u;
const LEAVE = 0xfffffffeu;

// A ray with what tests of boxes and triangles need of it.
struct Aim {
    ray: Ray,
    inverse: vec3f,
    axis: vec3u,
    shear: vec3f,
}

fn aim_of(ray: Ray) -> Aim {
    let d = ray.direction;
    let inverse = 1.0 / select(d, vec3f(1.0), d == vec3f(0.0));
    let major = select(0u, 1u, abs(d.y) > abs(d.x));
    let z = select(major, 2u, abs(d.z) > abs(d[major]));
    let axis = vec3u((z + 1u) % 3u, (z + 2u) % 3u, z);
    return Aim(ray, inverse, axis, vec3f(d[axis.x], d[axis.y], 1.0) * inverse[z]);
}

// The nearest surface below a node, or below the triangles of a leaf if `count` is not
// zero. With `any_solid` the first thing that holds back all light ends the search.
fn intersect(ray: Ray, root: u32, root_count: u32, any_solid: bool) -> Contact {
    var aim = aim_of(ray);
    // The object whose shared shape the ray is in.
    var inside = NONE;
    var nearest = ray.limit;
    var hit = Contact(vec3f(0.0), NONE, vec3f(0.0), FAR, NONE);
    var height = 0u;
    var next = root | (root_count << COUNT_SHIFT);
    if all(ray.direction == vec3f(0.0)) || root == NONE { return hit; }
    loop {
        let count = next >> COUNT_SHIFT;
        if next == NONE {
            // Take another one from the stack.
        } else if COPIES && count == ENTER {
            if next == LEAVE {
                aim = aim_of(ray);
                inside = NONE;
            } else {
                inside = next & PLACE;
                let object = objects[inside];
                let back = object.place + 12u;
                aim = aim_of(Ray(placed(back, ray.origin, 1.0), placed(back, ray.direction, 0.0), ray.limit));
                stack[height] = vec2u(LEAVE, 0u);
                height++;
                next = object.inner | (object.inner_count << COUNT_SHIFT);
                continue;
            }
        } else if count > 0u {
            let first = next & PLACE;
            var ends = false;
            for (var i = first; i < first + count; i++) {
                if STRANDS && (triangles[i].kind & STRAND) != 0u {
                    var piece = triangles[i];
                    if MOTION && (piece.kind & MOVING) != 0u { piece = triangle_at(i, piece.object); }
                    let at = touch(piece, aim.ray, nearest);
                    if at.x > 0.0 {
                        nearest = at.x;
                        hit.triangle = i;
                        hit.weights = vec3f(1.0 - at.y, at.y, at.z);
                        if COPIES { hit.object = inside; }
                        if any_solid { ends = true; break; }
                    }
                    continue;
                }
                var a = triangles[i].a;
                var b = triangles[i].b;
                var c = triangles[i].c;
                if MOTION && (triangles[i].kind & MOVING) != 0u {
                    let now = triangle_at(i, triangles[i].object);
                    a = now.a;
                    b = now.b;
                    c = now.c;
                }
                a = project(a - aim.ray.origin, aim.axis, aim.shear);
                b = project(b - aim.ray.origin, aim.axis, aim.shear);
                c = project(c - aim.ray.origin, aim.axis, aim.shear);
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
                    if COPIES { hit.object = inside; }
                    if any_solid && (triangles[i].kind & SOLID) != 0u { ends = true; break; }
                }
            }
            if ends { break; }
        } else {
            let node = nodes[next];
            let a = enters(node.low_a, node.high_a, aim.ray, aim.inverse, nearest);
            let b = enters(node.low_b, node.high_b, aim.ray, aim.inverse, nearest);
            let left = node.child_a | (node.count_a << COUNT_SHIFT);
            let right = node.child_b | (node.count_b << COUNT_SHIFT);
            if a < FAR && b < FAR {
                // Visit the nearer child first, so the farther one is usually culled.
                let first = a <= b;
                stack[height] = vec2u(select(left, right, first), bitcast<u32>(max(a, b)));
                height++;
                next = select(right, left, first);
                continue;
            }
            if a < FAR { next = left; continue; }
            if b < FAR { next = right; continue; }
        }
        // Skip what begins behind the nearest hit. A loop of its own for that makes the
        // Mesa driver for Intel lose hits.
        if height == 0u { break; }
        height--;
        next = stack[height].x;
        if bitcast<f32>(stack[height].y) > nearest { next = NONE; }
    }
    if hit.triangle != NONE {
        if hit.object == NONE { hit.object = triangles[hit.triangle].object; }
        if STRANDS && (triangles[hit.triangle].kind & STRAND) != 0u {
            hit.position = ray.origin + ray.direction * nearest;
            hit.distance = nearest;
            return hit;
        }
        let tri = triangle_at(hit.triangle, hit.object);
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

// Drivers copy a function to every place that calls it, and take long for large shaders.
// So everything around these three has one call in a loop instead of several.
fn texel(image: Image, xy: vec2i, color: bool) -> vec4f {
    let size = vec2i(i32(image.width), i32(image.height));
    var p = clamp(xy, vec2i(0), size - vec2i(1));
    if (image.flags & REPEATS) != 0u {
        // The footprint crosses each border by one at most.
        p = select(xy, size - vec2i(1), xy < vec2i(0));
        p = select(p, vec2i(0), p >= size);
    }
    let words = select(select(1u, 2u, image.kind == HALVES), 4u, image.kind == FLOATS);
    let first = image.first + words * (u32(p.y) * image.width + u32(p.x));
    var raw = vec4u(0u);
    for (var i = 0u; i < words; i++) { raw[i] = word(image.page, first + i); }
    switch image.kind {
        case BYTES: {
            let v = unpack4x8unorm(raw.x);
            if color && (image.flags & SRGB) != 0u { return vec4f(srgb_to_linear(v.xyz), v.w); }
            return v;
        }
        case HALVES: { return vec4f(unpack2x16float(raw.x), unpack2x16float(raw.y)); }
        case FLOATS: { return bitcast<vec4f>(raw); }
        default: { return vec4f(vec3f(bitcast<f32>(raw.x)), 1.0); }
    }
}

// Interpolate around a place in texels. It goes around the horizon for a panorama.
fn blend(image: Image, place: vec2f, color: bool, around: bool) -> vec4f {
    let corner = vec2i(floor(place));
    let t = place - floor(place);
    var left = vec4f(0.0);
    var top = vec4f(0.0);
    var row = vec4f(0.0);
    for (var i = 0; i < 4; i++) {
        var at = corner + vec2i(i & 1, i >> 1u);
        if around {
            let width = i32(image.width);
            at.x = ((at.x % width) + width) % width;
        }
        let v = texel(image, at, color);
        if (i & 1) == 0 { left = v; } else { row = mix(left, v, t.x); }
        if i == 1 { top = row; }
    }
    // Shares that add up in steps keep even pictures exact.
    return mix(top, row, t.y);
}

fn sample_image(image: Image, uv: vec2f, color: bool) -> vec4f {
    let at = select(clamp(uv, vec2f(0.0), vec2f(1.0)), uv - floor(uv), (image.flags & REPEATS) != 0u);
    return blend(image, at * vec2f(f32(image.width), f32(image.height)) - vec2f(0.5), color, false);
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
    // A stretched highlight: where to, and its widths. Zero for a round one.
    along: vec3f,
    dispersion: f32,
    widths: vec2f,
    // A film in nanometres.
    film: f32,
    film_ior: f32,
    // Only graphs set these: the color of glass, and another kind of diffuse reflection.
    tint: vec3f,
    diffuse: u32,
    diffuse_roughness: f32,
    film_share: f32,
    // What the chosen surface of a mixture counts for, and glass without its reflection.
    share: vec3f,
    clear: bool,
    // Glass at some places and something else at others.
    patchy: bool,
    // Fibers on top of everything.
    fuzz: f32,
    fuzz_color: vec3f,
    fuzz_roughness: f32,
    fuzz_zeltner: bool,
    // A strand of hair. Then the vector above for stretched highlights is its direction, and
    // both widths are its roughness.
    hair: bool,
    across: f32,
    radius: f32,
    tilt: f32,
}

// The interpolated normal of the object, or that of the face.
fn authored_normal(object: Object, corners: vec3u, w: vec3f, face: vec3f, strand: bool) -> vec3f {
    let n = w.x * normal_at(object, corners.x, strand)
        + w.y * normal_at(object, corners.y, strand)
        + w.z * normal_at(object, corners.z, strand);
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
    let tri = triangle_at(contact.triangle, contact.object);
    let object = objects[tri.object];
    let look = looks[object.look];
    let flags = look.maps[2].z;
    let strand = STRANDS && (tri.kind & STRAND) != 0u;
    var w = contact.weights;
    if strand { w.z = 0.0; }
    let corners = corners_of(object, tri.face);
    let across = cross(tri.b - tri.a, tri.c - tri.a);
    let face_length = length(across);
    var plane = across / max(face_length, 1e-37);
    var authored = authored_normal(object, corners, w, plane, strand);
    let way = authored;
    if strand {
        let across_way = cross(way, cross(way, direction));
        let size = length(across_way);
        authored = select(beside(way)[0], across_way / size, size > 0.0);
    }
    if strand || face_length == 0.0 { plane = authored; }
    var growth = 1.0;
    if MOTION && (tri.kind & MOVING) != 0u {
        // Lights are chosen by their areas as the shutter opens.
        let first = triangles[contact.triangle];
        growth = face_length / max(length(cross(first.b - first.a, first.c - first.a)), 1e-37);
    }

    var hit: Hit;
    hit.found = true;
    hit.share = vec3f(1.0);
    hit.object = tri.object;
    hit.position = contact.position;
    var normal = authored;
    let entering = dot(normal, direction) <= 0.0;
    if GRAPHS && object.graph != NONE {
        graph_at(attributes[object.graph], contact.triangle, contact.object, w, contact.position, -direction, &hit);
        hit.entering = entering;
        if !entering { hit.normal = -hit.normal; }
        if dot(hit.normal, direction) > 0.0 { hit.normal = select(-authored, authored, entering); }
        hit.emission *= view.unit;
        return settle(hit, tri, w, direction, plane, authored, growth);
    }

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
    // What the pictures of the material say here.
    var maps: array<vec4f, MAPS>;
    var drawn = 0u;
    for (var i = 0u; i < MAPS; i++) {
        let index = looks[object.look].maps[i >> 2u][i & 3u];
        if index == NONE || !textured { continue; }
        let image = images[index];
        let color = i == BASE || i == EMISSION;
        var v = sample_image(image, uv, color);
        // Extended colors were converted when they were packed.
        if color && image.kind == BYTES { v = vec4f(view.to_working * v.xyz, v.w); }
        maps[i] = v;
        drawn |= 1u << i;
    }
    if (drawn & (1u << BASE)) != 0u { base *= maps[BASE]; }
    hit.unlit = (flags & UNLIT) != 0u;
    hit.color = select(clamp(base.xyz, vec3f(0.0), vec3f(1.0)), base.xyz, hit.unlit);
    hit.opacity = 1.0;
    if (flags & MASK) != 0u { hit.opacity = select(0.0, 1.0, base.w >= look.surface.w); }
    if (flags & BLEND) != 0u { hit.opacity = clamp(base.w, 0.0, 1.0); }

    // Glass, coat, glow and sheen.
    var finish = look.finish;
    if (drawn & (1u << FINISH)) != 0u { finish = maps[FINISH]; }
    var rough = vec4f(1.0);
    if (drawn & (1u << SURFACE)) != 0u { rough = maps[SURFACE]; }
    hit.occlusion = 1.0;
    if (drawn & (1u << OCCLUSION)) != 0u { hit.occlusion = maps[OCCLUSION].x; }

    var reflections = look.f0.w;
    var scatter = look.coat.z;
    var glow = look.coat.w;
    var through = look.reach.w;
    var reach = look.reach.xyz;
    var far_color = look.far_color.xyz;
    if (drawn & (1u << AMOUNTS)) != 0u {
        let amounts = maps[AMOUNTS];
        reflections = amounts.x;
        scatter = amounts.y;
        glow = min(amounts.z / max(scatter, 1e-3), 1.0);
        through = amounts.w;
        // Without a picture these are black.
        reach = maps[REACH].xyz * look.far_color.w / max(scatter, 1e-3);
        far_color = min(maps[FAR_COLOR].xyz / max(through, 1e-3), vec3f(1.0));
    }
    if (drawn & (1u << REFLECTANCE)) != 0u { reflections *= maps[REFLECTANCE].w; }

    // Along the first texture coordinate and across it, or the horizontal without any.
    var along = vec3f(0.0);
    let stretched = look.fine.x > 0.0;
    if stretched {
        let level = vec3f(normal.z, 0.0, -normal.x);
        if dot(level, level) > 1e-12 { along = normalize(level); } else { along = beside(normal)[0]; }
    }
    var across_grain = cross(normal, along);
    if stretched && textured || (drawn & (1u << NORMAL)) != 0u {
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
                along = tangent;
                across_grain = other;
                var t = select(vec3f(0.0, 0.0, 1.0), maps[NORMAL].xyz * 2.0 - 1.0, (drawn & (1u << NORMAL)) != 0u);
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
    if stretched {
        let width = alpha_of(hit.roughness);
        hit.along = along * cos(look.fine.y) + across_grain * sin(look.fine.y);
        hit.widths = vec2f(mix(width, 1.0, look.fine.x * look.fine.x), width);
        // One width with the same area stands for both in the tables.
        hit.roughness = min(sqrt(sqrt(hit.widths.x * hit.widths.y)), 1.0);
    }
    hit.tint = hit.color;
    hit.dispersion = look.shift.z;
    hit.film = look.fine.z;
    hit.film_ior = look.fine.w;
    hit.film_share = 1.0;
    if hit.unlit {
        hit.emission = hit.color * view.unit;
    } else {
        let weight = look.emission.w;
        hit.emission = look.emission.xyz * select(vec3f(1.0), maps[EMISSION].xyz, (drawn & (1u << EMISSION)) != 0u)
            * (view.exposure_unit * (1.0 - weight) + weight)
            + base.xyz * (4.0 * finish.z * view.exposure_unit);
    }
    if strand {
        // What its material says holds for both sides of a strand.
        hit.hair = true;
        hit.along = normalize(way);
        hit.widths = vec2f(hit.roughness, look.hair.x);
        hit.tilt = look.hair.y;
        hit.across = contact.weights.z;
        hit.radius = mix(tri.c.x, tri.c.y, w.y);
        hit.normal = authored;
        hit.entering = true;
        hit.unlit = false;
        hit.opacity = 1.0;
        hit.emission = vec3f(0.0);
        hit.metallic = 0.0;
        hit.glass = 0.0;
        hit.sheet = 0.0;
        hit.below = 0.0;
        return hit;
    }
    return settle(hit, tri, w, direction, plane, authored, growth);
}

// Which side was hit, and how far the next ray has to start from the face.
fn settle(found: Hit, tri: Triangle, w: vec3f, direction: vec3f, plane: vec3f, authored: vec3f, growth: f32) -> Hit {
    var hit = found;
    let facing = dot(plane, direction);
    let toward = select(plane, -plane, facing > 0.0);
    hit.light_cosine = abs(facing) * growth;
    // Project the rounding error of the reconstruction onto the face normal.
    var scale = abs(tri.a) * w.x + abs(tri.b) * w.y + abs(tri.c) * w.z;
    // Rays go to a shared shape and come back from there.
    if COPIES && objects[tri.object].place != NONE {
        scale = 2.0 * (scale + abs(placed(objects[tri.object].place, vec3f(0.0), 1.0)));
    }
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
