//! A layout belongs to one scene's geometry. Repainting a material or
//! releasing an encoded file leaves the layout intact for the next bake.
use super::{Code, Failure, Session, lightmap::MapFormat, limits};
use crate::{AtlasLayout, AtlasSettings, BakeSettings, ColorSpace};
use serde::Deserialize;
use serde_json::{Value, json};

pub(super) const PAGE: usize = 4096;

#[derive(Default)]
pub(super) struct Layouts {
    sequence: u64,
    layout: Option<AtlasLayout>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Pack {
    #[serde(rename = "op")]
    _op: String,
    #[serde(default, deserialize_with = "limits::object")]
    settings: AtlasSettings,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Page {
    #[serde(rename = "op")]
    _op: String,
    atlas_id: u64,
    object: u64,
    offset: usize,
    count: usize,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Bake {
    #[serde(rename = "op")]
    _op: String,
    atlas_id: u64,
    samples: Option<u32>,
    bounces: Option<u32>,
    seed: Option<u32>,
    seconds: Option<f32>,
    output_space: Option<ColorSpace>,
    #[serde(default)]
    directional: bool,
    ao_distance: Option<f32>,
    #[serde(default)]
    per_light: bool,
    #[serde(default)]
    light_groups: std::collections::BTreeMap<String, Vec<String>>,
    #[serde(default)]
    format: MapFormat,
}

impl Layouts {
    pub(super) fn clear(&mut self) {
        self.layout = None;
    }

    pub(super) fn current(&self) -> Option<u64> {
        self.layout.as_ref().map(|_| self.sequence)
    }

    fn get(&self, id: u64) -> Result<&AtlasLayout, Failure> {
        self.layout
            .as_ref()
            .filter(|_| self.sequence == id)
            .ok_or_else(|| Failure::new(Code::InvalidHandle, "Unknown or expired atlas_id"))
    }

    pub(super) fn page(&self, raw: &str) -> Result<Value, Failure> {
        let page: Page = serde_json::from_str(raw)?;
        let layout = self.get(page.atlas_id)?;
        if page.count > PAGE {
            return Err(Failure::limit());
        }
        let obj = layout
            .objects
            .iter()
            .find(|o| o.object == page.object)
            .ok_or_else(|| Failure::new(Code::InvalidRequest, "Object is outside this atlas"))?;
        if page.count == 0 || page.offset >= obj.charts.len() {
            return Err(Failure::new(
                Code::InvalidRequest,
                "Expected positive count and a triangle offset within the object",
            ));
        }
        let end = page.offset + page.count.min(obj.charts.len() - page.offset);
        Ok(
            json!({"atlas_id":page.atlas_id,"object":page.object,"offset":page.offset,
            "count":end-page.offset,"charts":&obj.charts[page.offset..end],
            "uvs":&obj.uvs[3*page.offset..3*end]}),
        )
    }
}

impl Session {
    pub(super) fn atlas(&mut self, raw: &str) -> Result<Value, Failure> {
        let Pack { settings, .. } = serde_json::from_str(raw)?;
        limits::work(settings.width, settings.height, 1, 0, super::MAX_PIXELS)?;
        if settings.objects.len() > limits::MESHES {
            return Err(Failure::limit());
        }
        settings
            .validate()
            .map_err(|e| Failure::new(Code::InvalidRequest, e))?;
        let renderer = self
            .renderer
            .as_ref()
            .ok_or_else(|| Failure::new(Code::NoScene, "Load geometry before creating an atlas"))?;
        // Project workers can start with a scene larger than an inline load.
        // Bound the selected geometry before allocating charts.
        let selection: std::collections::HashSet<_> = settings.objects.iter().copied().collect();
        let mut meshes = 0;
        let mut triangles = 0usize;
        for g in &renderer.studio.objects {
            if selection.is_empty() || selection.contains(&g.id) {
                meshes += 1;
                triangles = triangles.saturating_add(g.surface.face_count());
                if meshes > limits::MESHES || triangles > limits::TRIANGLES {
                    return Err(Failure::limit());
                }
            }
        }
        let atlas_id = self
            .atlas
            .sequence
            .checked_add(1)
            .ok_or_else(Failure::limit)?;
        let layout = renderer
            .atlas(&settings)
            .map_err(|e| Failure::new(Code::InvalidRequest, e))?;
        let objects: Vec<_> = layout
            .objects
            .iter()
            .map(|o| {
                json!({
                    "object":o.object,"triangles":o.charts.len(),"generated":o.generated
                })
            })
            .collect();
        let result = json!({"atlas_id":atlas_id,"objects":objects,"size":[layout.width,layout.height],
            "padding":layout.padding,"texels_per_meter":layout.texels_per_meter});
        self.atlas.sequence = atlas_id;
        self.atlas.layout = Some(layout);
        Ok(result)
    }

    pub(super) fn bake_atlas(&mut self, raw: &str) -> Result<Value, Failure> {
        let cmd: Bake = serde_json::from_str(raw)?;
        let layout = self.atlas.get(cmd.atlas_id)?;
        let defaults = BakeSettings::default();
        let options = BakeSettings {
            width: layout.width,
            height: layout.height,
            padding: layout.padding,
            directional: cmd.directional,
            ao_distance: cmd.ao_distance,
            per_light: cmd.per_light,
            light_groups: cmd.light_groups,
            samples: cmd.samples.unwrap_or(defaults.samples),
            seed: cmd.seed.unwrap_or(defaults.seed),
            bounces: cmd.bounces.unwrap_or(defaults.bounces),
            seconds: cmd.seconds.unwrap_or(defaults.seconds),
            output_space: cmd.output_space.unwrap_or(defaults.output_space),
            ..defaults
        };
        limits::work(
            options.width,
            options.height,
            options.samples,
            options.bounces,
            super::MAX_PIXELS,
        )?;
        options
            .validate()
            .map_err(|e| Failure::new(Code::InvalidRequest, e))?;
        let renderer = self
            .renderer
            .as_mut()
            .ok_or_else(|| Failure::new(Code::NoScene, "Missing atlas geometry"))?;
        let map = renderer
            .bake_atlas(layout, &options, |_, _| true)
            .map_err(|e| Failure::new(Code::RenderFailed, e))?
            .ok_or_else(|| Failure::new(Code::RenderFailed, "Atlas bake cancelled"))?;
        let mut result = self
            .exports
            .baked(map, renderer.working_space(), cmd.format)?;
        result["atlas_id"] = json!(cmd.atlas_id);
        Ok(result)
    }
}
