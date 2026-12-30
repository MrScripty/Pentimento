// Host layout and skip links are defined in tree.rs.
struct Node {
    low: vec3f,
    start_or_skip: u32,
    high: vec3f,
    end: u32,
}

struct Triangle {
    a: vec3f,
    object: u32,
    b: vec3f,
    face: u32,
    c: vec3f,
    padding: u32,
}

struct Ray {
    origin: vec3f,
    count: u32,
    direction: vec3f,
    limit: f32,
}

struct Contact {
    position: vec3f,
    object: u32,
    weights: vec3f,
    face: u32,
}

@group(0) @binding(0) var<storage, read> nodes: array<Node>;
@group(0) @binding(1) var<storage, read> triangles: array<Triangle>;
@group(0) @binding(2) var<storage, read> rays: array<Ray>;
@group(0) @binding(3) var<storage, read_write> contacts: array<Contact>;

const MISS = 0xffffffffu;

fn crosses(node: Node, ray: Ray, inverse: vec3f, limit: f32) -> bool {
    // A ray parallel to the slab either never enters it or remains inside.
    let parallel = ray.direction == vec3f(0.0);
    if any(parallel & ((ray.origin < node.low) | (ray.origin > node.high))) {
        return false;
    }
    let a = (node.low - ray.origin) * inverse;
    let b = (node.high - ray.origin) * inverse;
    let near = select(min(a, b), vec3f(0.0), parallel);
    let far = select(max(a, b), vec3f(limit), parallel);
    let first = max(max(near.x, near.y), max(0.0, near.z));
    let last = min(min(far.x, far.y), min(limit, far.z));
    return first <= last * 1.0000005 + 1.1754944e-38;
}

// Project onto a plane perpendicular to the dominant axis. Shared edges
// get the same projected endpoints regardless of the triangle's winding.
fn project(p: vec3f, axis: vec3u, shear: vec3f) -> vec3f {
    let z = p[axis.z];
    return vec3f(vec2f(p[axis.x], p[axis.y]) - z * shear.xy, z * shear.z);
}

fn edge(a: vec3f, b: vec3f) -> f32 {
    return a.x * b.y - a.y * b.x;
}

@compute @workgroup_size(64)
fn trace(@builtin(global_invocation_id) id: vec3u) {
    if id.x >= rays[0].count { return; }
    let ray = rays[id.x];
    let d = ray.direction;
    let inverse = 1.0 / select(d, vec3f(1.0), d == vec3f(0.0));
    let major = select(0u, 1u, abs(d.y) > abs(d.x));
    let z = select(major, 2u, abs(d.z) > abs(d[major]));
    let axis = vec3u((z + 1u) % 3u, (z + 2u) % 3u, z);
    let shear = vec3f(d[axis.x], d[axis.y], 1.0) * inverse[z];

    var closest = ray.limit;
    var hit = Contact(vec3f(0.0), MISS, vec3f(0.0), MISS);
    var cursor = 0u;
    while cursor < arrayLength(&nodes) && d[z] != 0.0 {
        let node = nodes[cursor];
        cursor++;
        if !crosses(node, ray, inverse, closest) {
            if node.end == 0u {
                cursor = node.start_or_skip;
            }
            continue;
        }
        for (var i = node.start_or_skip; i < node.end; i++) {
            let tri = triangles[i];
            let a = project(tri.a - ray.origin, axis, shear);
            let b = project(tri.b - ray.origin, axis, shear);
            let c = project(tri.c - ray.origin, axis, shear);
            let areas = vec3f(edge(b, c), edge(c, a), edge(a, b));
            let total = areas.x + areas.y + areas.z;
            if total == 0.0 { continue; }
            let weights = areas / total;
            if any(weights < vec3f(-1.0e-7)) { continue; }
            let t = dot(weights, vec3f(a.z, b.z, c.z));
            if t > 0.0 && t < closest {
                closest = t;
                let w = clamp(weights, vec3f(0.0), vec3f(1.0));
                let p = tri.a * w.x + tri.b * w.y + tri.c * w.z;
                hit = Contact(p, tri.object, w, tri.face);
            }
        }
    }
    contacts[id.x] = hit;
}
