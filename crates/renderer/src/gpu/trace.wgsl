@group(0) @binding(2) var<storage, read> rays: array<Ray>;
@group(0) @binding(3) var<storage, read_write> contacts: array<Contact>;

@compute @workgroup_size(64)
fn trace(@builtin(global_invocation_id) id: vec3u) {
    if id.x >= rays[0].count { return; }
    var hit = closest_hit(rays[id.x]);
    if hit.object != MISS { hit.face = triangles[hit.face].face; }
    contacts[id.x] = hit;
}
