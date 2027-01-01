//! glTF stores transmission and coat in separate red channels. Sheen and
//! emission are colors in sRGB textures with linear material factors.
use super::*;

pub(super) fn textures(
    look: &Look,
    images: &[Picture],
    extra: &mut Vec<Picture>,
    material: &mut Value,
    extensions: &mut Value,
) {
    let Some(map) = &look.finish.map else {
        return;
    };
    let mut texture = |srgb, texel: &(dyn Fn([u8; 4], Vec2) -> [u8; 4] + Sync)| {
        let bytes = map
            .rgba
            .par_chunks_exact(4)
            .enumerate()
            .map(|(i, rgba)| {
                let xy = Vec2::new(
                    (i % map.width as usize) as f32,
                    (i / map.width as usize) as f32,
                );
                let uv = (xy + 0.5) / Vec2::new(map.width as f32, map.height as f32);
                texel(rgba.try_into().unwrap(), uv)
            })
            .collect::<Vec<_>>()
            .into_flattened();
        let index = images.len() + extra.len();
        extra.push(Picture {
            half: false,
            width: map.width,
            height: map.height,
            rgba: bytes,
            srgb,
            repeats: map.repeats,
        });
        json!({"index":index})
    };
    let has = |i: usize| map.rgba.chunks_exact(4).any(|p| p[i] != 0);
    if has(0) {
        let value = texture(false, &|p, _| [p[0], 0, 0, 255]);
        extensions["KHR_materials_transmission"] =
            json!({"transmissionFactor":1.,"transmissionTexture":value});
    }
    let from = &look.from;
    if has(1) {
        let own = (from.clearcoat * 255.).round() as u8;
        let value = texture(false, &|p, _| [p[1].max(own), 0, 0, 255]);
        extensions["KHR_materials_clearcoat"] = json!({"clearcoatFactor":1.,"clearcoatTexture":value,
            "clearcoatRoughnessFactor":if from.clearcoat>0.{from.clearcoat_perceptual_roughness}else{0.12}});
    }
    let pixel =
        |image: Option<usize>, uv| image.map_or(Vec3::ONE, |idx| images[idx].sample(uv).truncate());
    let tint = Vec3::from(from.base_color.to_linear().to_f32_array_no_alpha());
    let srgb = |color: Vec3| {
        let [r, g, b] = color
            .clamp(Vec3::ZERO, Vec3::ONE)
            .to_array()
            .map(painting::srgb::linear_to_srgb);
        [r, g, b, 255]
    };
    if has(2) {
        let light = Vec3::from(from.emissive.to_f32_array_no_alpha());
        let scale = light.max_element() + 4.;
        let value = texture(true, &|p, uv| {
            let base = light * pixel(look.emissive, uv);
            let own = tint * pixel(look.color, uv) * (4. * p[2] as f32 / 255.);
            srgb((base + own) / scale)
        });
        material["emissiveTexture"] = value;
        material["emissiveFactor"] = json!([1., 1., 1.]);
        extensions["KHR_materials_emissive_strength"] = json!({"emissiveStrength":scale});
    }
    if has(3) {
        let value = texture(true, &|p, uv| {
            srgb((tint * pixel(look.color, uv)).map(f32::sqrt) * (p[3] as f32 / 255.))
        });
        extensions["KHR_materials_sheen"] = json!({"sheenColorFactor":[1.,1.,1.],
            "sheenColorTexture":value,"sheenRoughnessFactor":from.perceptual_roughness});
    }
}
