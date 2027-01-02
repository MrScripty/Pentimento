//! Reusable secondary UVs for one or more receivers. Material UVs are untouched.
use super::*;
use std::collections::{HashMap, HashSet};

mod charts;
mod pack;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AtlasMode {
    /// Repack intact authored islands and regenerate missing or folded layouts.
    #[default]
    Repair,
    /// Project new charts from world-space geometry for every object.
    Generate,
    /// Keep the shape and seams of every authored island. Fail on a fold.
    Preserve,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct AtlasSettings {
    /// Empty selects every mesh. Otherwise only these objects receive light.
    pub objects: Vec<u64>,
    pub width: u32,
    pub height: u32,
    /// Reserve this many pixels on each side of every chart for dilation.
    pub padding: u32,
    /// Request an exact area-equivalent density, or maximize it automatically.
    pub texels_per_meter: Option<f32>,
    pub mode: AtlasMode,
}

impl Default for AtlasSettings {
    fn default() -> Self {
        Self {
            objects: Vec::new(),
            width: 1024,
            height: 1024,
            padding: 4,
            texels_per_meter: None,
            mode: AtlasMode::Repair,
        }
    }
}

fn dimensions(width: u32, height: u32, padding: u32, density: Option<f32>) -> Result<(), String> {
    BakeSettings {
        width,
        height,
        padding,
        ..Default::default()
    }
    .validate()?;
    if 2 * padding >= width.min(height) {
        return Err("Atlas dimensions leave no room inside the chart gutters".into());
    }
    if density.is_some_and(|d| !d.is_finite() || d <= 0.) {
        return Err("Atlas texels_per_meter must be finite and positive".into());
    }
    Ok(())
}

impl AtlasSettings {
    pub fn validate(&self) -> Result<(), String> {
        dimensions(self.width, self.height, self.padding, self.texels_per_meter)?;
        let mut unique = HashSet::new();
        if self.objects.iter().any(|&id| !unique.insert(id)) {
            return Err("Duplicate object in atlas selection".into());
        }
        Ok(())
    }
}

/// A UV pair for each index in the object's original triangle list.
/// Chart IDs are atlas-wide and occur once per triangle.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AtlasObject {
    pub object: u64,
    pub uvs: Vec<[f32; 2]>,
    pub charts: Vec<u32>,
    /// True when this object's UVs were projected from geometry.
    pub generated: bool,
}

/// A portable layout. Reuse it with the same object IDs and triangle order.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AtlasLayout {
    pub width: u32,
    pub height: u32,
    pub padding: u32,
    pub texels_per_meter: f32,
    pub objects: Vec<AtlasObject>,
}

impl AtlasLayout {
    /// Validate dimensions and array lengths before binding a layout to geometry.
    pub fn validate(&self) -> Result<(), String> {
        dimensions(
            self.width,
            self.height,
            self.padding,
            Some(self.texels_per_meter),
        )?;
        if self.objects.is_empty() {
            return Err("Empty lightmap atlas".into());
        }
        let mut ids = HashSet::new();
        for obj in &self.objects {
            if !ids.insert(obj.object) {
                return Err(format!("Duplicate atlas object {}", obj.object));
            }
            if obj.uvs.is_empty()
                || !obj.uvs.len().is_multiple_of(3)
                || obj.uvs.len() / 3 != obj.charts.len()
                || !obj.uvs.iter().flatten().all(|v| (0. ..=1.).contains(v))
            {
                return Err(format!(
                    "Invalid atlas UVs or chart count for object {}",
                    obj.object
                ));
            }
        }
        Ok(())
    }
}

pub(super) fn receivers(
    studio: &Studio,
    ids: impl Iterator<Item = u64>,
) -> Result<Vec<&Geometry>, String> {
    let mut available: HashMap<_, _> = studio.objects.iter().map(|g| (g.id, g)).collect();
    ids.map(|id| {
        available
            .remove(&id)
            .ok_or_else(|| format!("Unknown or repeated bake object {id}"))
    })
    .collect()
}

impl Renderer {
    /// Build and pack a secondary UV set using the transformed geometry.
    /// No material, texture, vertex buffer or original UV coordinates change.
    pub fn atlas(&self, settings: &AtlasSettings) -> Result<AtlasLayout, String> {
        settings.validate()?;
        let mut selected: Vec<_> = if settings.objects.is_empty() {
            self.studio
                .objects
                .iter()
                .filter(|g| !g.volume_only() && g.surface.strands().is_none())
                .collect()
        } else {
            receivers(&self.studio, settings.objects.iter().copied())?
        };
        if selected.is_empty() {
            return Err("No receivers available for a lightmap atlas".into());
        }
        selected.sort_unstable_by_key(|g| g.id);
        let count: u64 = selected.iter().map(|g| g.surface.face_count() as u64).sum();
        if count >= u32::MAX as u64 {
            return Err("Too many atlas faces".into());
        }
        // Edge sorting, chart coordinates, packing records and returned layout.
        painting::memory::room_for(count * 512).map_err(|e| e.to_string())?;
        let mut objects = Vec::with_capacity(selected.len());
        let mut charts = Vec::new();
        for g in selected {
            if g.surface.strands().is_some() {
                let id = g.id;
                return Err(format!("The strands of object {id} can't receive a bake"));
            }
            if g.volume_only() {
                return Err(format!(
                    "Volume boundary {} cannot receive a surface bake",
                    g.id
                ));
            }
            let faces = g.surface.face_count();
            let (groups, generated) = charts::make(g, objects.len(), settings.mode)?;
            charts.extend(groups);
            objects.push(AtlasObject {
                object: g.id,
                uvs: vec![[0.; 2]; faces * 3],
                charts: vec![0; faces],
                generated,
            });
        }
        let texels_per_meter = pack::pack(&mut charts, &mut objects, settings)?;
        Ok(AtlasLayout {
            width: settings.width,
            height: settings.height,
            padding: settings.padding,
            texels_per_meter,
            objects,
        })
    }

    /// Bake all receivers together. The layout determines objects, UVs,
    /// dimensions and padding. The settings control sampling, time and color.
    pub fn bake_atlas(
        &mut self,
        layout: &AtlasLayout,
        settings: &BakeSettings,
        progress: impl FnMut(usize, usize) -> bool,
    ) -> Result<Option<BakedLightmap>, String> {
        layout.validate()?;
        if settings.object != 0 || !settings.uvs.is_empty() {
            return Err("Supply objects and UVs through the shared atlas layout".into());
        }
        let request = BakeSettings {
            width: layout.width,
            height: layout.height,
            padding: layout.padding,
            ..settings.clone()
        };
        let targets: Vec<_> = layout
            .objects
            .iter()
            .map(|obj| (obj.object, obj.uvs.as_slice()))
            .collect();
        self.bake_receivers(&request, &targets, progress)
    }
}

#[cfg(test)]
mod tests;
