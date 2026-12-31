// Native beauty denoising in working primaries. The alpha component holds
// the uncertainty of straight RGB. A zero value excludes a background pixel.
@group(0) @binding(0) var<storage, read> source: array<vec4<f32>>;
@group(0) @binding(1) var<storage, read> albedo_depth: array<vec4<f32>>;
@group(0) @binding(2) var<storage, read> normal_coverage: array<vec4<f32>>;
@group(0) @binding(3) var<storage, read_write> destination: array<vec4<f32>>;
@group(0) @binding(4) var<uniform> params: vec4<u32>;

// A resident film keeps its original alpha on the GPU. The hybrid path
// leaves params.w zero and performs this final multiplication on the host.
@group(0) @binding(5) var<storage, read> original: array<vec4f>;

const kernel = array<f32,5>(1.0, 4.0, 6.0, 4.0, 1.0);

fn square(v: f32) -> f32 {
    return v * v;
}

// Scaled hypot avoids squaring a large finite uncertainty. Both inputs are
// positive because a pixel with zero uncertainty never participates.
fn uncertainty(a: f32, b: f32) -> f32 {
    let high = max(a, b);
    return high * sqrt(1.0 + square(min(a, b) / high));
}

@compute @workgroup_size(8, 8)
fn filter_beauty(@builtin(global_invocation_id) id: vec3<u32>) {
    let size = params.xy;
    if any(id.xy >= size) {
        return;
    }
    let i = id.y * size.x + id.x;
    let center = source[i];
    if center.w == 0.0 {
        if params.w != 0u { destination[i] = original[i]; }
        else { destination[i] = center; }
        return;
    }
    let step = i32(params.z);
    let surface = albedo_depth[i];
    let geometry = normal_coverage[i];
    var total = 0.0;
    var sum = vec3<f32>(0.0);
    for (var y = 0; y < 5; y++) {
        let row = i32(id.y) + (y - 2) * step;
        if row < 0 || row >= i32(size.y) { continue; }
        for (var x = 0; x < 5; x++) {
            let column = i32(id.x) + (x - 2) * step;
            if column < 0 || column >= i32(size.x) { continue; }
            let j = u32(row) * size.x + u32(column);
            let other = source[j];
            if other.w == 0.0 { continue; }
            let near_surface = albedo_depth[j];
            let near_geometry = normal_coverage[j];
            let depth = max(max(surface.w, near_surface.w), 1e-6);
            let albedo = surface.xyz - near_surface.xyz;
            let normal = geometry.xyz - near_geometry.xyz;
            let guides = dot(albedo, albedo) / square(0.12)
                + dot(normal, normal) / square(0.25)
                + square((surface.w - near_surface.w) / (0.02 * depth))
                + square((geometry.w - near_geometry.w) / 0.12);
            let contrast = abs(center.xyz - other.xyz);
            let noise = max(contrast.x, max(contrast.y, contrast.z))
                / (2.0 * uncertainty(center.w, other.w));
            let weight = kernel[x] * kernel[y] * exp(-0.5 * (guides + square(noise)));
            sum += other.xyz * weight;
            total += weight;
        }
    }
    let rgb = sum / total;
    if params.w != 0u {
        let alpha = original[i].w;
        destination[i] = vec4f(rgb * alpha, alpha);
    } else {
        destination[i] = vec4f(rgb, center.w * 0.5);
    }
}
