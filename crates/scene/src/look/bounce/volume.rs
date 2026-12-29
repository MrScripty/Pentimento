//! Encode six directional lobes per cell in Bevy's ambient cube layout.
use crate::export::tracer::indirect::Field;
use bevy::asset::RenderAssetUsages;
use bevy::image::ImageSampler;
use bevy::prelude::*;
use bevy::render::render_resource::{Extent3d, TextureDimension, TextureFormat};
use exr::prelude::f16;

pub(in crate::look) struct Volume {
    pub image: Image,
    pub place: Transform,
    pub intensity: f32,
}

/// Two distances in one half float. Integers up to 1025 are exact. Each
/// direction has 31 positions inside this cell, plus 31 for no obstruction.
/// Values 0 and 1 remain available to ordinary engine light volumes.
fn distances(plus: f32, minus: f32) -> f16 {
    let encode = |v: f32| {
        if v > 1. {
            31.
        } else {
            (v.max(0.) * 30.).round()
        }
    };
    f16::from_f32(2. + encode(plus) + 32. * encode(minus))
}

impl Volume {
    pub fn encode(field: &Field, strength: f32) -> Result<Self, String> {
        let mut max = 0f32;
        for i in 0..field.cells.len() {
            for side in 0..6 {
                let color = field.light(i, side, strength);
                if !color.is_finite() {
                    return Err(
                        "Reduce the intensity of the light sources to compute bounced light".into(),
                    );
                }
                max = max.max(color.max_element());
            }
        }
        let intensity = (max / 65000.).max(1.);
        let [w, h, d] = field.size.to_array();
        let mut bytes = Vec::new();
        bytes
            .try_reserve_exact(field.cells.len() * 48)
            .map_err(|e| format!("Cannot allocate a light texture: {e}"))?;
        for axis in 0..3 {
            let stride = (w * h) as usize;
            for (z, gaps) in field.clearance.chunks_exact(stride).enumerate() {
                for sign in 0..2 {
                    for (offset, open) in gaps.iter().enumerate() {
                        let cell = z * stride + offset;
                        let light = field.light(cell, axis * 2 + sign, strength);
                        let color = (light / intensity).max(Vec3::ZERO);
                        for channel in color.to_array() {
                            bytes.extend_from_slice(&f16::from_f32(channel).to_le_bytes());
                        }
                        bytes.extend_from_slice(
                            &distances(open[axis * 2], open[axis * 2 + 1]).to_le_bytes(),
                        );
                    }
                }
            }
        }
        let mut image = Image::new(
            Extent3d {
                width: w,
                height: h * 2,
                depth_or_array_layers: d * 3,
            },
            TextureDimension::D3,
            bytes,
            TextureFormat::Rgba16Float,
            RenderAssetUsages::RENDER_WORLD,
        );
        image.sampler = ImageSampler::linear();
        Ok(Self {
            image,
            place: field.place,
            intensity,
        })
    }
}
