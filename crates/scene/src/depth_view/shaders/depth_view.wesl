// The inspection pass maps scene depth to gray. WebGL also uses this
// attachment to apply lens and atmospheric effects before tone mapping.
import bevy_core_pipeline::fullscreen_vertex_shader::FullscreenVertexOutput;

struct DepthEffects {
    camera: vec4<f32>,
    lens: vec4<f32>,
    extinction: vec4<f32>,
    haze: vec4<f32>,
    toward: vec4<f32>,
    beam: vec4<f32>,
    dust: vec4<f32>,
}

struct DepthViewUniform {
    near_plane: f32,
    scene_near: f32,
    scene_far: f32,
    depth_only: u32,
    effects: DepthEffects,
}

@group(0) @binding(0) var<uniform> uniforms: DepthViewUniform;
@group(0) @binding(1) var depth_texture: texture_2d<f32>;
@group(0) @binding(2) var nearest: sampler;
@group(0) @binding(3) var lit: texture_2d<f32>;

fn depth(uv: vec2<f32>) -> f32 {
    return textureSampleLevel(depth_texture, nearest, uv, 0.0).r;
}

fn color_at(uv: vec2<f32>) -> vec4<f32> {
    return textureSampleLevel(lit, nearest, uv, 0.0);
}

// Reciprocal depth varies linearly on a flat surface. Use the nearer
// neighbour in depth to keep the tangent plane on this side of an edge.
fn slope(uv: vec2<f32>, offset: vec2<f32>, center: f32) -> f32 {
    let plus = depth(uv + offset) - center;
    let minus = center - depth(uv - offset);
    return select(minus, plus, abs(plus) < abs(minus));
}

fn horizon(uv: vec2<f32>, z: f32, plane: f32, radius: f32) -> f32 {
    let camera = uniforms.effects.camera;
    let near = depth(uv);
    let angle = max(0.0, (near - plane) * z * z / (camera.x * radius) - 0.035);
    let dz = abs(z - camera.x / max(near, 1e-8));
    let falloff = 1.0 - smoothstep(0.5 * camera.w, camera.w, dz);
    return angle * inverseSqrt(1.0 + angle * angle) * falloff;
}

fn occlusion(uv: vec2<f32>, size: vec2<f32>, z: f32) -> f32 {
    let camera = uniforms.effects.camera;
    if (camera.z == 0.0 || z > 10000.0) {
        return 1.0;
    }
    let step = camera.y * z / size.y;
    let center = camera.x / z;
    let gradient = vec2(slope(uv, vec2(1.0 / size.x, 0.0), center),
                        slope(uv, vec2(0.0, 1.0 / size.y), center));
    var sum = 0.0;
    for (var i = 0; i < i32(camera.z); i += 1) {
        let angle = 2.399963 * f32(i);
        let reach = max(2.0, min(0.7 * camera.w / step, 48.0));
        let pixels = 1.0 + reach * (f32(i) + 0.5) / camera.z;
        let delta = round(vec2(cos(angle), sin(angle)) * pixels);
        let offset = delta / size;
        let change = dot(gradient, delta);
        let r = pixels * step;
        sum += horizon(uv + offset, z, center + change, r)
             + horizon(uv - offset, z, center - change, r);
    }
    return clamp(1.0 - 0.65 * sum / camera.z, 0.28, 1.0);
}

// Thin lens, using the same sensor height, aperture and focus as the
// offline camera. Reject sharper foreground samples through a blurred edge.
fn through_lens(uv: vec2<f32>, size: vec2<f32>, z: f32) -> vec4<f32> {
    let effects = uniforms.effects;
    let lens = effects.lens;
    let radius = min(lens.z, size.y * lens.y * abs(1.0 - lens.x / z));
    var sum = color_at(uv);
    if (radius < 0.55) {
        return sum;
    }
    var total = 1.0;
    for (var i = 0; i < 32; i += 1) {
        let angle = 2.399963 * f32(i);
        let r = radius * sqrt((f32(i) + 0.5) / 32.0);
        let point = uv + r * vec2(cos(angle), sin(angle)) / size;
        let other = effects.camera.x / max(depth(point), 1e-8);
        let other_radius = size.y * lens.y * abs(1.0 - lens.x / other);
        let weight = select(smoothstep(r - 1.0, r + 1.0, other_radius), 1.0, other >= z);
        sum += color_at(point) * weight;
        total += weight;
    }
    return sum / total;
}

fn particles(uv: vec2<f32>, distance: f32, size: vec2<f32>) -> f32 {
    let dust = uniforms.effects.dust;
    if (dust.x <= 0.0) {
        return 0.0;
    }
    var amount = 0.0;
    for (var layer = 1; layer <= 3; layer += 1) {
        let scale = 12.0 * f32(layer);
        let point = uv * size * (scale / size.y) + vec2(0.08, -0.05) * dust.z * f32(layer);
        let key = floor(point);
        let hash = fract(sin(dot(key, vec2(11.1, 71.7))) * vec3(173.17, 375.35, 591.59));
        let offset = length(fract(point) - mix(vec2(0.1), vec2(0.9), hash.xy));
        let radius = scale / size.y * clamp(dust.y / f32(layer), 0.6, 4.0);
        let present = select(0.0, 1.0, hash.z < dust.x);
        amount += present * (1.0 - smoothstep(0.0, radius * 2.0, offset))
            * saturate(distance / max(0.001, dust.w * f32(layer)));
    }
    return amount;
}

fn through_medium(uv: vec2<f32>, size: vec2<f32>, z: f32, color: vec3<f32>) -> vec3<f32> {
    let e = uniforms.effects;
    if (e.extinction.x == 0.0) {
        return color;
    }
    let plane = (uv - 0.5) * vec2(size.x / size.y, -1.0) * e.camera.y;
    let ray = vec3(plane, -1.0);
    let distance = max(0.0, z * length(ray) - e.extinction.w);
    let keep = exp(-distance * e.extinction.xyz);
    let facing = max(0.0, dot(normalize(ray), e.toward.xyz));
    var shaft = 0.0;
    if (e.haze.w > 0.0 && facing > 0.0) {
        let toward = e.toward.xy * vec2(size.y / size.x, -1.0) / e.camera.y;
        for (var i = 1; i <= 8; i += 1) {
            let f = 0.045 * f32(i);
            let point = uv + (toward + e.toward.z * (uv - 0.5)) * f;
            let free = e.camera.x / max(depth(point), 1e-8);
            shaft += saturate((free - z * (1.0 - f)) / max(e.dust.w, 0.001));
        }
    }
    let glow = e.toward.w * pow(facing, 32.0) + e.haze.w * shaft * facing / 8.0;
    let fog = e.haze.rgb + glow * e.beam.rgb;
    let dust = particles(uv, distance, size);
    return mix(fog, color, keep) + dust * (0.2 + fog);
}

@fragment
fn fragment(in: FullscreenVertexOutput) -> @location(0) vec4<f32> {
    // Infinite reverse-Z, with zero reserved for the sky.
    let raw = depth(in.uv);
    if (uniforms.depth_only != 0u) {
        let linear = select(uniforms.scene_far, uniforms.near_plane / max(raw, 1e-30), raw > 0.0);
        let span = max(uniforms.scene_far - uniforms.scene_near, 0.001);
        let gray = 1.0 - saturate((linear - uniforms.scene_near) / span);
        return vec4(vec3(gray), 1.0);
    }
    let size = vec2<f32>(textureDimensions(lit));
    let z = uniforms.effects.camera.x / max(raw, 1e-8);
    let sharp = through_lens(in.uv, size, z);
    let shaded = sharp.rgb * occlusion(in.uv, size, z);
    return vec4(through_medium(in.uv, size, z, shaded), sharp.a);
}
