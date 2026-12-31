//! Group and receiver controls are compiled once per mix into linear gains.
use super::*;

/// One named set of emitters. Each source may belong to at most one group.
/// Temperature is a tint, applied relative to the recorded light.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct LightGroup {
    pub sources: Vec<String>,
    pub enabled: bool,
    pub intensity: f32,
    pub color: [f32; 3],
    pub temperature_kelvin: Option<f32>,
    pub direct: f32,
    pub indirect: f32,
}
impl Default for LightGroup {
    fn default() -> Self {
        Self {
            sources: Vec::new(),
            enabled: true,
            intensity: 1.,
            color: [1.; 3],
            temperature_kelvin: None,
            direct: 1.,
            indirect: 1.,
        }
    }
}

impl LightGroup {
    fn gain(&self, name: &str, working: ColorSpace) -> Result<Vec3, String> {
        if name.trim().is_empty() || self.sources.is_empty() {
            return Err("A light group requires a name and at least one source".into());
        }
        if self
            .color
            .into_iter()
            .chain([self.direct, self.indirect, self.intensity])
            .any(|v| !v.is_finite() || v < 0.)
        {
            return Err(format!("Invalid light group multiplier for {name}"));
        }
        let tint = match self.temperature_kelvin {
            None => Vec3::ONE,
            Some(k) if (1000. ..=20000.).contains(&k) => {
                working.from_rec709() * color::temperature_rec709(k)
            }
            Some(_) => return Err(format!("Expected 1000 to 20000 kelvin for {name}")),
        };
        Ok(if self.enabled {
            Vec3::from(self.color) * tint * self.intensity
        } else {
            Vec3::ZERO
        })
    }
}

/// Linear gains in the capture's working primaries. Missing gains are one.
/// Object-specific gains multiply global gains at the first visible mesh.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct LightMix {
    pub groups: BTreeMap<String, LightGroup>,
    pub sources: BTreeMap<String, [f32; 3]>,
    pub objects: BTreeMap<u64, BTreeMap<String, [f32; 3]>>,
    pub direct: f32,
    pub indirect: f32,
    pub exposure_stops: f32,
}

impl Default for LightMix {
    fn default() -> Self {
        Self {
            groups: BTreeMap::new(),
            sources: BTreeMap::new(),
            objects: BTreeMap::new(),
            direct: 1.,
            indirect: 1.,
            exposure_stops: 0.,
        }
    }
}

pub(super) struct Gains {
    pub(super) global: Vec<Vec3>,
    pub(super) local: HashMap<u32, Vec<Vec3>>,
}

impl FrameLightmap {
    pub(super) fn gains(&self, mix: &LightMix) -> Result<Gains, String> {
        let exposure = mix.exposure_stops.exp2();
        if !mix.exposure_stops.is_finite()
            || [mix.direct, mix.indirect, exposure]
                .iter()
                .any(|&v| !v.is_finite() || v < 0.)
        {
            return Err(
                "Expected finite exposure and nonnegative direct and indirect gains".into(),
            );
        }
        let apply = |gains: &mut [Vec3], map: &BTreeMap<String, [f32; 3]>| {
            for (name, &rgb) in map {
                let source = self
                    .sources()
                    .iter()
                    .position(|s| s == name)
                    .ok_or_else(|| format!("Unknown light source {name}"))?;
                let gain = Vec3::from(rgb);
                if !gain.is_finite() || gain.min_element() < 0. {
                    return Err(format!("Invalid light gain for {name}"));
                }
                gains[2 * source + 1] *= gain;
                gains[2 * source + 2] *= gain;
            }
            if gains.iter().any(|g| !g.is_finite()) {
                return Err("Light gain overflow".to_string());
            }
            Ok(())
        };
        let mut global = vec![Vec3::splat(exposure); self.capture.stride()];
        for pair in global[1..].as_chunks_mut::<2>().0 {
            pair[0] *= mix.direct;
            pair[1] *= mix.indirect;
        }
        apply(&mut global, &mix.sources)?;
        let mut grouped = std::collections::HashSet::new();
        for (name, group) in &mix.groups {
            let weight = group.gain(name, self.report.working_space)?;
            for source in &group.sources {
                if !grouped.insert(source) {
                    return Err(format!("Repeated source in light groups: {source}"));
                }
                let index = self
                    .sources()
                    .iter()
                    .position(|s| s == source)
                    .ok_or_else(|| format!("Unknown light source {source}"))?;
                for (i, amount) in [group.direct, group.indirect].into_iter().enumerate() {
                    let gain = &mut global[1 + 2 * index + i];
                    *gain *= weight * amount;
                    if !gain.is_finite() {
                        return Err("Light group gain overflow".into());
                    }
                }
            }
        }
        let mut local = HashMap::new();
        for (id, map) in &mix.objects {
            let object = self
                .capture
                .ids
                .iter()
                .position(|v| v == id)
                .ok_or_else(|| format!("Unknown receiver object {id}"))?;
            let mut gains = global.clone();
            apply(&mut gains, map)?;
            local.insert(object as u32, gains);
        }
        Ok(Gains { global, local })
    }
}
