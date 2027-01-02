// A scene without fog, so nothing of it slows the scene down.
const FOG = false;

fn fog_pass(origin: vec3f, direction: vec3f, distance: f32) -> vec3f {
    return vec3f(1.0);
}

fn fog_segment(distance: f32) -> vec3f {
    return vec3f(1.0);
}
