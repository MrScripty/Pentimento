// The light of every source and lobe apart, as in shot/native/lightmap.rs. Every pixel has
// a record for the object that its first path met. Paths that meet another object go to a
// list, which the host empties before it can be full.
//
// A record is the sum of places, the object and the number of paths, and then the parts.
const RECORD_HEAD = 5u;
const NO_OBJECT = 0xffffffffu;

struct Others {
    count: atomic<u32>,
    padding_a: u32,
    padding_b: u32,
    padding_c: u32,
    // The first number of a record is its pixel.
    values: array<u32>,
}

@group(0) @binding(13) var<storage, read_write> parts: array<u32>;
@group(0) @binding(14) var<storage, read_write> others: Others;

var<private> record_pixel: u32;
var<private> record_fresh: bool;
var<private> record_at: u32;
// Whether the path belongs to the list, and the last record that this pixel has there.
var<private> record_apart: bool;
var<private> other_at = NONE;
var<private> other_object: u32;

fn record_begin(pixel: vec2u, sample: u32) {
    record_pixel = (pixel.y - view.band) * view.width + pixel.x;
    record_fresh = sample == 0u;
    record_at = NONE;
}

fn add_part(i: u32, value: f32) {
    parts[i] = bitcast<u32>(bitcast<f32>(parts[i]) + value);
}

fn add_other(i: u32, value: f32) {
    others.values[i] = bitcast<u32>(bitcast<f32>(others.values[i]) + value);
}

// Once for a path, before its light.
fn record_surface(found: bool, object: u32, position: vec3f) {
    let at = record_pixel * view.record;
    if record_fresh {
        for (var k = 0u; k < view.record; k++) { parts[at + k] = 0u; }
    }
    let seen = select(NO_OBJECT, object, found);
    if found {
        add_part(at, position.x);
        add_part(at + 1u, position.y);
        add_part(at + 2u, position.z);
    }
    record_apart = parts[at + 4u] != 0u && parts[at + 3u] != seen;
    if !record_apart {
        parts[at + 3u] = seen;
        parts[at + 4u] += 1u;
        record_at = at + RECORD_HEAD;
        return;
    }
    if other_at == NONE || other_object != seen {
        let next = atomicAdd(&others.count, 1u) * view.record;
        // The host tells when this happens.
        if next + view.record > arrayLength(&others.values) { return; }
        for (var k = 0u; k < view.record; k++) { others.values[next + k] = 0u; }
        others.values[next] = record_pixel;
        others.values[next + 3u] = seen;
        other_at = next;
        other_object = seen;
    }
    others.values[other_at + 4u] += 1u;
    record_at = other_at + RECORD_HEAD;
}

fn record(part: u32, value: vec3f) {
    if record_at == NONE || all(value == vec3f(0.0)) { return; }
    let i = record_at + 3u * part;
    if record_apart {
        add_other(i, value.x);
        add_other(i + 1u, value.y);
        add_other(i + 2u, value.z);
    } else {
        add_part(i, value.x);
        add_part(i + 1u, value.y);
        add_part(i + 2u, value.z);
    }
}
