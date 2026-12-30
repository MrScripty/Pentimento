//! Capture one unfiltered frame for repeated adjustments. A bake is independent
//! and neither reads nor replaces the retained camera frame.
use super::{Code, Failure, Format, Render, Session, encoded, limits, statistics};
use crate::{BakeSettings, FrameLightmap, LightMix, RenderReport};
use serde::Deserialize;
use serde_json::{Value, json};

/// Allow 1920 × 1080 with passes while limiting persistent frame storage.
pub(super) const MAX_PIXELS: u64 = 2 * 1024 * 1024;

#[derive(Default, Deserialize)]
#[serde(rename_all = "snake_case")]
enum MapFormat {
    #[default]
    Stats,
    Exr,
}

fn exr() -> MapFormat {
    MapFormat::Exr
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Bake {
    #[serde(rename = "op")]
    _op: String,
    #[serde(deserialize_with = "limits::object")]
    settings: BakeSettings,
    #[serde(default = "exr")]
    format: MapFormat,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Relight {
    #[serde(rename = "op")]
    _op: String,
    #[serde(default, deserialize_with = "limits::object")]
    mix: LightMix,
    #[serde(default)]
    format: MapFormat,
}

impl Session {
    pub(super) fn bake(&mut self, raw: &str) -> Result<Value, Failure> {
        let Bake {
            settings, format, ..
        } = serde_json::from_str(raw)?;
        limits::work(
            settings.width,
            settings.height,
            settings.samples,
            settings.bounces,
            super::MAX_PIXELS,
        )?;
        if settings.uvs.len() > 3 * limits::TRIANGLES {
            return Err(Failure::limit());
        }
        settings
            .validate()
            .map_err(|e| Failure::new(Code::InvalidRequest, e))?;
        let renderer = self
            .renderer
            .as_mut()
            .ok_or_else(|| Failure::new(Code::NoScene, "Load a scene before baking"))?;
        let map = renderer
            .bake(&settings, |_, _| true)
            .map_err(|e| Failure::new(Code::RenderFailed, e))?
            .ok_or_else(|| Failure::new(Code::RenderFailed, "Bake cancelled"))?;
        let report = RenderReport {
            device: "CPU".into(),
            size: [map.width(), map.height()],
            paths: map.paths(),
            working_space: renderer.working_space(),
            output_space: map.output_space(),
        };
        let mut result = match format {
            MapFormat::Exr => encoded(Format::Exr, report, map.exr()),
            MapFormat::Stats => {
                // UV padding deliberately keeps RGB in uncovered texels.
                let rgba = map
                    .pixels()
                    .iter()
                    .zip(map.coverage())
                    .map(|(&[r, g, b], &a)| [r, g, b, a]);
                statistics(report, rgba)
            }
        }?;
        result["object"] = json!(settings.object);
        Ok(result)
    }

    pub(super) fn capture(&mut self, raw: &str) -> Result<Value, Failure> {
        limits::render(raw)?;
        let command: Render<MapFormat> = serde_json::from_str(raw)?;
        let (format, job) = command.resolve(&self.defaults, MAX_PIXELS)?;
        let renderer = self.renderer.as_mut().ok_or_else(|| {
            Failure::new(Code::NoScene, "Load a scene before capturing a lightmap")
        })?;
        let map = renderer
            .lightmap(&job, |_, _| true)
            .map_err(|e| Failure::new(Code::RenderFailed, e))?
            .ok_or_else(|| Failure::new(Code::RenderFailed, "Lightmap cancelled"))?;
        // Encoding, including its size check, is part of the transaction.
        let result = output(&map, &LightMix::default(), format)?;
        self.lightmap = Some(map);
        Ok(result)
    }

    pub(super) fn relight(&self, raw: &str) -> Result<Value, Failure> {
        let command: Relight = serde_json::from_str(raw)?;
        let map = self.lightmap.as_ref().ok_or_else(|| {
            Failure::new(Code::NoLightmap, "Capture a lightmap before relighting")
        })?;
        output(map, &command.mix, command.format)
    }
}

fn output(map: &FrameLightmap, mix: &LightMix, format: MapFormat) -> Result<Value, Failure> {
    let mut result = match format {
        MapFormat::Exr => encoded(Format::Exr, &map.report, map.exr(mix)),
        MapFormat::Stats => {
            let pixels = map
                .pixels(mix)
                .map_err(|e| Failure::new(Code::InvalidRequest, e))?;
            statistics(&map.report, pixels.into_iter())
        }
    }?;
    result["sources"] = json!(map.sources());
    Ok(result)
}
