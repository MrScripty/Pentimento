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
        let View { mix, format, .. } = serde_json::from_str(raw)?;
        let map = self
            .lightmap
            .as_ref()
            .ok_or_else(|| Failure::new(Code::NoLightmap, "Capture a lightmap before viewing"))?;
        match format {
            Format::Preview => {
                let display = self.display()?;
                encoded(
                    format,
                    &map.report,
                    map.display_png(&mix, &display.lut, display.exposure_stops),
                )
            }
            Format::Rgba32f => {
                let pixels = map
                    .pixels(&mix)
                    .map_err(|e| Failure::new(Code::InvalidRequest, e))?;
                self.exports.raw(&map.report, pixels.into_iter())
            }
            _ => Err(Failure::new(
                Code::InvalidRequest,
                "view requires preview or rgba32f",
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
