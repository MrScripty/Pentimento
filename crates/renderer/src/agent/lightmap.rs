//! Capture one unfiltered frame for repeated adjustments. A bake is independent
//! and neither reads nor replaces the retained camera frame.
use super::{Code, Failure, Format, Render, Session, encoded, limits, statistics};
use crate::{BakeSettings, FrameLightmap, LightMix, RenderReport};
use base64::prelude::{BASE64_STANDARD, Engine as _};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// Allow 1920 × 1080 with passes while limiting persistent frame storage.
pub(super) const MAX_PIXELS: u64 = 2 * 1024 * 1024;

#[derive(Default, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum MapFormat {
    #[default]
    Stats,
    Exr,
    ExrChunks,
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
        let mut result = self.exports.baked(map, renderer.working_space(), format)?;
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
        let result = self.exports.output(&map, &LightMix::default(), format)?;
        self.lightmap = Some(map);
        Ok(result)
    }

    pub(super) fn archive(&mut self, raw: &str) -> Result<Value, Failure> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Archive {
            #[serde(rename = "op")]
            _op: String,
            #[serde(default, deserialize_with = "limits::object")]
            mix: LightMix,
        }
        let command: Archive = serde_json::from_str(raw)?;
        let map = self
            .lightmap
            .as_ref()
            .ok_or_else(|| Failure::new(Code::NoLightmap, "Capture a lightmap before archiving"))?;
        self.exports
            .store(&map.report, map.archive_exr(&command.mix))
    }

    pub(super) fn receivers(&self, raw: &str) -> Result<Value, Failure> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Page {
            #[serde(rename = "op")]
            _op: String,
            #[serde(default)]
            offset: usize,
        }
        let Page { offset, .. } = serde_json::from_str(raw)?;
        let map = self.lightmap.as_ref().ok_or_else(|| {
            Failure::new(
                Code::NoLightmap,
                "Capture a lightmap before listing receivers",
            )
        })?;
        let entries = map.receivers();
        let total = entries.len();
        if offset > total {
            return Err(Failure::new(
                Code::InvalidRequest,
                "Receiver offset out of range",
            ));
        }
        let objects = entries
            .skip(offset)
            .take(256)
            .map(|(id, label)| json!({"id":id.to_string(),"label":label}))
            .collect::<Vec<_>>();
        Ok(
            json!({"objects":objects,"total":total,"offset":offset,"report":map.report,"sources":map.sources()}),
        )
    }

    pub(super) fn relight(&mut self, raw: &str) -> Result<Value, Failure> {
        let command: Relight = serde_json::from_str(raw)?;
        let map = self.lightmap.as_ref().ok_or_else(|| {
            Failure::new(Code::NoLightmap, "Capture a lightmap before relighting")
        })?;
        self.exports.output(map, &command.mix, command.format)
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReadChunk {
    #[serde(rename = "op")]
    _op: String,
    handle: u64,
    offset: usize,
    length: usize,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Release {
    #[serde(rename = "op")]
    _op: String,
    handle: u64,
}

/// One immutable encoded file per session, separate from the retained raw frame.
#[derive(Default)]
pub(super) struct Exports {
    handle: u64,
    bytes: Option<Box<[u8]>>,
}

impl Exports {
    pub(super) fn baked(
        &mut self,
        map: crate::BakedLightmap,
        working_space: crate::ColorSpace,
        format: MapFormat,
    ) -> Result<Value, Failure> {
        let report = RenderReport {
            device: "CPU".into(),
            size: [map.width(), map.height()],
            paths: map.paths(),
            working_space,
            output_space: map.output_space(),
        };
        let mut result = match format {
            MapFormat::Exr => encoded(Format::Exr, report, map.exr()),
            MapFormat::ExrChunks => self.store(report, map.exr()),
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
        result["light_groups"] = json!(
            map.light_groups()
                .iter()
                .map(|group| json!({"name":group.name,"sources":group.sources}))
                .collect::<Vec<_>>()
        );
        result["visibility"] = json!(map.visibility().is_some());
        result["directional"] = json!(map.directions().is_some());
        Ok(result)
    }

    pub(super) fn clear(&mut self) {
        self.bytes = None;
    }

    pub(super) fn get(&self, handle: u64) -> Result<&[u8], Failure> {
        self.bytes
            .as_deref()
            .filter(|_| self.handle == handle)
            .ok_or_else(|| Failure::new(Code::InvalidHandle, "Unknown or expired EXR handle"))
    }

    pub(super) fn release(&mut self, raw: &str) -> Result<Value, Failure> {
        let command: Release = serde_json::from_str(raw)?;
        self.get(command.handle)?;
        self.clear();
        Ok(json!({"released":true}))
    }

    pub(super) fn read(&self, raw: &str) -> Result<Value, Failure> {
        let ReadChunk {
            handle,
            offset,
            length,
            ..
        } = serde_json::from_str(raw)?;
        if length > limits::CHUNK_BYTES {
            return Err(Failure::limit());
        }
        let bytes = self.get(handle)?;
        if length == 0 || offset >= bytes.len() {
            return Err(Failure::new(
                Code::InvalidRequest,
                "Expected a positive length and an offset inside the EXR",
            ));
        }
        let tail = &bytes[offset..];
        let length = length.min(tail.len());
        let mut result = json!({"handle":handle, "offset":offset, "length":length});
        result["data_base64"] = Value::String(BASE64_STANDARD.encode(&tail[..length]));
        Ok(result)
    }

    pub(super) fn store(
        &mut self,
        report: impl Serialize,
        bytes: Result<Vec<u8>, String>,
    ) -> Result<Value, Failure> {
        let bytes = bytes.map_err(|e| Failure::new(Code::EncodeFailed, e))?;
        self.store_bytes("exr_chunks", report, bytes)
    }

    pub(super) fn store_bytes(
        &mut self,
        format: &str,
        report: impl Serialize,
        bytes: Vec<u8>,
    ) -> Result<Value, Failure> {
        if bytes.len() > limits::EXPORT_BYTES {
            return Err(Failure::limit());
        }
        let handle = self.handle.checked_add(1).ok_or_else(Failure::limit)?;
        let result =
            json!({"format":format,"report":report,"handle":handle,"byte_length":bytes.len()});
        self.bytes = Some(bytes.into_boxed_slice());
        self.handle = handle;
        Ok(result)
    }

    fn output(
        &mut self,
        map: &FrameLightmap,
        mix: &LightMix,
        format: MapFormat,
    ) -> Result<Value, Failure> {
        let mut result = match format {
            MapFormat::Exr => encoded(Format::Exr, &map.report, map.exr(mix)),
            MapFormat::ExrChunks => self.store(&map.report, map.exr(mix)),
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
}
