//! User-supplied display view and full precision transfer for external processors.
use super::{Code, Failure, Format, Session, encoded, lightmap::Exports};
use crate::{DisplayLut, LightMix, RenderReport};
use base64::prelude::{BASE64_STANDARD, Engine as _};
use serde::Deserialize;
use serde_json::{Value, json};

pub(super) const MAX_SIZE: usize = 65;

pub(super) struct Display {
    name: String,
    pub(super) lut: DisplayLut,
    pub(super) exposure_stops: f32,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Install {
    #[serde(rename = "op")]
    _op: String,
    name: String,
    size: usize,
    #[serde(default)]
    exposure_stops: f32,
    data_base64: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct View {
    #[serde(rename = "op")]
    _op: String,
    #[serde(default)]
    mix: LightMix,
    format: Format,
    downsample: Option<u32>,
}

impl Display {
    pub(super) fn describe(&self) -> Value {
        json!({"name":self.name,"size":self.lut.size(),"exposure_stops":self.exposure_stops})
    }
}

impl Session {
    pub(super) fn display(&self) -> Result<&Display, Failure> {
        self.display.as_ref().ok_or_else(|| {
            Failure::new(
                Code::InvalidRequest,
                "Install a view with set_display before previewing",
            )
        })
    }

    pub(super) fn set_display(&mut self, raw: &str) -> Result<Value, Failure> {
        let Install {
            name,
            size,
            exposure_stops,
            data_base64,
            ..
        } = serde_json::from_str(raw)?;
        if name.len() > 256 || size > MAX_SIZE {
            return Err(Failure::limit());
        }
        if name.trim().is_empty() || !(-32.0..=32.0).contains(&exposure_stops) {
            return Err(Failure::new(
                Code::InvalidRequest,
                "Supply a view name and exposure within ±32 stops",
            ));
        }
        let count =
            DisplayLut::sample_count(size).map_err(|e| Failure::new(Code::InvalidRequest, e))?;
        // Each RGB32F sample encodes as exactly 16 base64 characters.
        if data_base64.len() != count * 16 {
            return Err(Failure::new(
                Code::InvalidRequest,
                "Display cube length does not match size",
            ));
        }
        let data = BASE64_STANDARD
            .decode(data_base64)
            .map_err(|_| Failure::new(Code::InvalidRequest, "Invalid display cube base64"))?;
        let (samples, tail) = data.as_chunks::<12>();
        if !tail.is_empty() {
            return Err(Failure::new(Code::InvalidRequest, "Incomplete RGB sample"));
        }
        let rgb = samples
            .iter()
            .map(|sample| {
                sample
                    .as_chunks::<4>()
                    .0
                    .as_array::<3>()
                    .unwrap()
                    .map(f32::from_le_bytes)
            })
            .collect();
        let lut = DisplayLut::new(size, rgb).map_err(|e| Failure::new(Code::InvalidRequest, e))?;
        let display = Display {
            name,
            lut,
            exposure_stops,
        };
        let info = display.describe();
        self.display = Some(display);
        Ok(info)
    }

    pub(super) fn view(&mut self, raw: &str) -> Result<Value, Failure> {
        let View {
            mix,
            format,
            downsample,
            ..
        } = serde_json::from_str(raw)?;
        let map = self
            .lightmap
            .as_ref()
            .ok_or_else(|| Failure::new(Code::NoLightmap, "Capture a lightmap before viewing"))?;
        match format {
            Format::Preview | Format::Png => {
                let factor = downsample.unwrap_or(1);
                if !(1..=64).contains(&factor) {
                    return Err(Failure::new(
                        Code::InvalidRequest,
                        "Use a downsample factor from 1 to 64",
                    ));
                }
                let view = if matches!(format, Format::Preview) {
                    Some(self.display()?)
                } else {
                    None
                };
                let [width, height] = map.report.size.map(|v| v.div_ceil(factor));
                let mut result = encoded(format, &map.report, preview(map, &mix, view, factor))?;
                result["size"] = json!([width, height]);
                Ok(result)
            }
            Format::Rgba32f if downsample.is_none() => {
                let pixels = map
                    .pixels(&mix)
                    .map_err(|e| Failure::new(Code::InvalidRequest, e))?;
                self.exports.raw(&map.report, pixels.into_iter())
            }
            _ => Err(Failure::new(
                Code::InvalidRequest,
                "Use png, preview or full-resolution rgba32f for view",
            )),
        }
    }
}

impl Exports {
    pub(super) fn raw(
        &mut self,
        report: &RenderReport,
        pixels: impl ExactSizeIterator<Item = [f32; 4]>,
    ) -> Result<Value, Failure> {
        let mut bytes = Vec::with_capacity(16 * pixels.len());
        for pixel in pixels {
            for value in pixel {
                bytes.extend(value.to_le_bytes());
            }
        }
        self.store_bytes("rgba32f", report, bytes)
    }
}

// Filter premultiplied linear values before the display transform. The last
// block of each row or column may contain fewer than factor samples per side.
fn preview(
    map: &crate::FrameLightmap,
    mix: &LightMix,
    view: Option<&Display>,
    factor: u32,
) -> Result<Vec<u8>, String> {
    use glam::Vec4;
    use rayon::prelude::*;
    let pixels = map.pixels(mix)?;
    let space = map.report.output_space;
    let matrix = space.transform_to(crate::ColorSpace::Rec709);
    let [width, height] = map.report.size;
    let w = width.div_ceil(factor);
    let h = height.div_ceil(factor);
    let mut bytes = vec![0u8; (w * h) as usize * 4];
    bytes
        .par_chunks_exact_mut(4)
        .enumerate()
        .try_for_each(|(i, rgba)| -> Result<(), String> {
            let x = (i as u32 % w) * factor;
            let y = (i as u32 / w) * factor;
            let mut pixel = Vec4::ZERO;
            let mut count = 0;
            for row in y..height.min(y + factor) {
                for col in x..width.min(x + factor) {
                    pixel += Vec4::from(pixels[(row * width + col) as usize]);
                    count += 1;
                }
            }
            pixel /= count as f32;
            if !pixel.is_finite() {
                return Err("Nonfinite preview color".into());
            }
            if let Some(view) = view {
                rgba.copy_from_slice(&view.lut.rgba8(
                    pixel.to_array(),
                    space,
                    view.exposure_stops,
                )?);
            } else if pixel.w > 0. {
                let rgb = matrix * (pixel.truncate() / pixel.w);
                rgba[..3].copy_from_slice(&rgb.to_array().map(painting::srgb::linear_to_srgb));
                rgba[3] = (255. * pixel.w).round() as u8;
            }
            Ok(())
        })?;
    crate::encoding::png_file(&bytes, w, h)
}
