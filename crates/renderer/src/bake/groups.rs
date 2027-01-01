//! Assign each physical source once, then accumulate its receiver-direct
//! and bounced parts into the selected output during the existing bake.
use super::*;
use crate::shot::native::lightmap::Recording;
use std::collections::{BTreeMap, HashSet};

const MAX_GROUPS: usize = 32;
const MAX_LAMPS: usize = 1024;
const MAX_GROUP_TEXELS: usize = 16_777_216;

/// One additive light contribution in the same order, primaries and units
/// as the RGB bake. Both layers include the chart gutters.
#[derive(Debug)]
pub struct BakedLightGroup {
    pub name: String,
    /// Physical sources assigned to this group, in scene order.
    pub sources: Vec<String>,
    /// Analytic lights, sky and emitters seen directly by the receiver.
    pub direct: Vec<[f32; 3]>,
    /// Contributions that first interact with another surface.
    pub indirect: Vec<[f32; 3]>,
}

impl BakedLightmap {
    /// A disjoint source partition. When enabled, summing all direct and
    /// indirect arrays recovers [Self::pixels] within floating-point error.
    pub fn light_groups(&self) -> &[BakedLightGroup] {
        &self.light_groups
    }
}

pub(super) fn validate(groups: &BTreeMap<String, Vec<String>>) -> Result<(), String> {
    if groups.len() > MAX_GROUPS {
        return Err("Bake supports up to 32 light groups".into());
    }
    let mut used = HashSet::new();
    for (name, sources) in groups {
        if name.is_empty()
            || name.len() > 48
            || !name
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
            || matches!(name.as_str(), "other" | "environment" | "emission")
            || name
                .strip_prefix("lamp_")
                .is_some_and(|v| v.bytes().all(|c| c.is_ascii_digit()))
        {
            return Err(format!("Invalid or reserved bake light group name {name}"));
        }
        if sources.is_empty() {
            return Err(format!("Empty bake light group {name}"));
        }
        for source in sources {
            if used.len() >= MAX_LAMPS + 2 || source.len() > 16 {
                return Err("Invalid bake light source or too many sources".into());
            }
            if !used.insert(source) {
                return Err(format!("Repeated bake source {source}"));
            }
        }
    }
    Ok(())
}

#[derive(Default)]
pub(super) struct Selection {
    slots: Vec<usize>,
    groups: Vec<(String, Vec<String>)>,
    indirect: bool,
}

impl Selection {
    pub(super) fn new(job: &BakeSettings, lamps: usize) -> Result<Self, String> {
        if !job.per_light && job.light_groups.is_empty() {
            return Ok(Self::default());
        }
        if lamps > MAX_LAMPS {
            return Err("Light group baking supports up to 1024 lamps".into());
        }
        let mut assigned = BTreeMap::new();
        for (group, sources) in &job.light_groups {
            for source in sources {
                assigned.insert(source.as_str(), group.as_str());
            }
        }
        let mut selected = Self {
            indirect: job.bounces > 0,
            ..Self::default()
        };
        let sources = ["environment".to_string(), "emission".to_string()]
            .into_iter()
            .chain((0..lamps).map(|i| format!("lamp_{i}")));
        for source in sources {
            let label = assigned
                .remove(source.as_str())
                .unwrap_or(if job.per_light { &source } else { "other" });
            let slot = selected
                .groups
                .iter()
                .position(|(name, _)| name == label)
                .unwrap_or_else(|| {
                    selected.groups.push((label.to_string(), Vec::new()));
                    selected.groups.len() - 1
                });
            if selected.groups.len() > MAX_GROUPS {
                return Err(
                    "More than 32 baked light groups. Combine sources or disable per_light".into(),
                );
            }
            selected.groups[slot].1.push(source);
            selected.slots.push(slot);
        }
        if let Some((name, _)) = assigned.first_key_value() {
            return Err(format!("Unknown bake source {name}"));
        }
        if selected.groups.len() * job.width as usize * job.height as usize > MAX_GROUP_TEXELS {
            return Err("Light group count times bake area exceeds 16777216 texels".into());
        }
        Ok(selected)
    }

    pub(super) fn bytes(&self, width: usize, texels: usize) -> u64 {
        let scratch = if self.indirect {
            width.min(rayon::current_num_threads()) as u64 * (self.slots.len() + 1) as u64 * 128
        } else {
            0
        };
        scratch + self.groups.len() as u64 * (width as u64 * 48 + texels as u64 * 24)
    }

    pub(super) fn layers(&self, texels: usize) -> Vec<BakedLightGroup> {
        self.groups
            .iter()
            .map(|(name, sources)| BakedLightGroup {
                name: name.clone(),
                sources: sources.clone(),
                direct: vec![[0.; 3]; texels],
                indirect: vec![[0.; 3]; texels],
            })
            .collect()
    }

    pub(super) fn start(&self) -> Option<Box<Recording>> {
        self.indirect
            .then(|| Recording::for_bake(self.slots.len() - 2))
    }

    pub(super) fn direct(&self, parts: &mut [[DVec3; 2]], source: usize, value: Vec3) {
        if !self.slots.is_empty() {
            parts[self.slots[source]][0] += value.as_dvec3();
        }
    }

    pub(super) fn finish(&self, parts: &mut [[DVec3; 2]], recording: &mut Recording, weight: f32) {
        recording.drain_bake(|source, direct, indirect| {
            let slot = &mut parts[self.slots[source]];
            slot[0] += (direct * weight).as_dvec3();
            slot[1] += (indirect * weight).as_dvec3();
        });
    }
}

#[cfg(test)]
mod tests;
