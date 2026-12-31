//! Lossless editing data in a single flat EXR. Keep ordinary compositing
//! layers readable by other applications. Archive slots are per pixel and
//! follow capture order, independent of Cryptomatte's coverage ordering.
use super::*;
use base64::prelude::{BASE64_STANDARD, Engine as _};
use exr::prelude::{
    AnyChannel, AttributeValue, FlatSamples, LayerAttributes, MetaData, ReadChannels, ReadLayers,
    Text, read,
};
use std::io::Cursor;

const PREVIOUS: &str = "pentimento/lightmap/v1";
const KEY: &str = "pentimento/lightmap/v2";
const MAX_PLANES: usize = 4096;
const MAX_SLOTS: usize = 128;
const MAX_TAG: usize = 4 * 1024 * 1024;
const MAX_PIXELS: usize = 8 * 1024 * 1024;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    working: ColorSpace,
    output: ColorSpace,
    lamps: usize,
    ids: Vec<u64>,
    objects: Vec<(String, String, String)>,
    // For each receiver slot list the non-black working-space part indices.
    active: Vec<Vec<usize>>,
}

fn budget(pixels: usize, planes: usize, slots: usize, stride: usize) -> Result<(), String> {
    if pixels == 0
        || pixels > MAX_PIXELS
        || planes > MAX_PLANES
        || slots == 0
        || slots > MAX_SLOTS
        || stride > PREFIX + SOURCE * 1026
    {
        return Err("Light map archive dimensions exceed limits".into());
    }
    let bytes = pixels as u64 * (512 + 12 * planes as u64 + 12 * stride as u64);
    painting::memory::room_for(bytes).map_err(|e| e.to_string())
}

impl FrameLightmap {
    pub(super) fn append_archive(
        &self,
        attrs: &mut LayerAttributes,
        channels: &mut Vec<AnyChannel<FlatSamples>>,
    ) -> Result<(), String> {
        let capture = &self.capture;
        let n = self.passes.len();
        let slots = 1 + capture
            .overlaps
            .values()
            .map(Vec::len)
            .max()
            .unwrap_or_default();
        let stride = capture.stride();
        budget(n, channels.len(), slots, stride)?;
        let mut used = vec![vec![false; stride]; slots];
        for i in 0..n {
            for (slot, (_, values)) in capture.receivers(i).enumerate() {
                for (flag, v) in used[slot].iter_mut().zip(values) {
                    *flag |= *v != Vec3::ZERO;
                }
            }
        }
        let active: Vec<Vec<usize>> = used
            .into_iter()
            .map(|row| {
                row.into_iter()
                    .enumerate()
                    .filter_map(|(i, v)| v.then_some(i))
                    .collect()
            })
            .collect();
        let extra: usize = active.iter().map(|parts| 2 + 3 * parts.len()).sum();
        budget(n, channels.len() + extra, slots, stride)?;
        let manifest = Manifest {
            working: self.report.working_space,
            output: self.report.output_space,
            lamps: capture.sources.len() - 2,
            ids: capture.ids.clone(),
            objects: capture.objects.clone(),
            active,
        };
        let value =
            BASE64_STANDARD.encode(serde_json::to_vec(&manifest).map_err(|e| e.to_string())?);
        if value.len() > MAX_TAG {
            return Err("Light map object metadata too large".into());
        }
        attrs.other.insert(
            Text::from(KEY),
            AttributeValue::Text(Text::from(value.as_str())),
        );
        for (slot, parts) in manifest.active.iter().enumerate() {
            let mut objects = vec![SKY; n];
            let mut samples = vec![0; n];
            let mut planes = vec![vec![0.; n]; parts.len() * 3];
            for i in 0..n {
                let Some((receiver, values)) = capture.receivers(i).nth(slot) else {
                    continue;
                };
                objects[i] = receiver.object;
                samples[i] = receiver.count;
                for (j, &part) in parts.iter().enumerate() {
                    for c in 0..3 {
                        planes[j * 3 + c][i] = values[part][c];
                    }
                }
            }
            for (label, values) in [("index", objects), ("count", samples)] {
                channels.push(AnyChannel::new(
                    format!("replay{slot}.{label}").as_str(),
                    FlatSamples::U32(values),
                ));
            }
            for (j, values) in planes.into_iter().enumerate() {
                let name = format!("replay{slot}.p{}.{}", parts[j / 3], ["R", "G", "B"][j % 3]);
                channels.push(AnyChannel::new(name.as_str(), FlatSamples::F32(values)));
            }
        }
        Ok(())
    }

    /// Restore an unmodified editable EXR created by [Self::archive_exr].
    /// The previous export's grade is present in RGBA only. All new adjustments
    /// start from the original raw capture.
    pub fn from_archive(bytes: &[u8]) -> Result<Self, String> {
        let meta =
            MetaData::read_from_buffered(Cursor::new(bytes), true).map_err(|e| e.to_string())?;
        let [header] = meta.headers.as_slice() else {
            return Err("Expected one EXR part".into());
        };
        let (w, h) = (header.layer_size.0, header.layer_size.1);
        let n = w.checked_mul(h).ok_or("Invalid image size")?;
        let meta = &header.own_attributes.other;
        let (tag, lobes) = match (meta.get(&Text::from(KEY)), meta.get(&Text::from(PREVIOUS))) {
            (Some(AttributeValue::Text(tag)), None) => (tag, LOBES),
            (None, Some(AttributeValue::Text(tag))) => (tag, 3),
            _ => return Err("Missing or ambiguous editable Pentimento light map data".into()),
        };
        if tag.as_slice().len() > MAX_TAG || header.deep {
            return Err("Invalid light map header".into());
        }
        let data = BASE64_STANDARD
            .decode(tag.as_slice())
            .map_err(|e| e.to_string())?;
        let m: Manifest = serde_json::from_slice(&data).map_err(|e| e.to_string())?;
        if m.lamps > 1024
            || m.ids.len() != m.objects.len()
            || m.working == ColorSpace::Aces2065_1
            || m.ids.iter().collect::<std::collections::HashSet<_>>().len() != m.ids.len()
        {
            return Err("Invalid light map manifest".into());
        }
        let stride = PREFIX + (m.lamps + 2) * SOURCE;
        budget(n, header.channels.list.len(), m.active.len(), stride)?;
        let stored_stride = PREFIX + (m.lamps + 2) * 2 * lobes;
        for entries in &m.active {
            if entries.iter().any(|&p| p >= stored_stride)
                || entries.windows(2).any(|pair| pair[0] >= pair[1])
            {
                return Err("Invalid contribution index".into());
            }
        }
        let file = read()
            .no_deep_data()
            .largest_resolution_level()
            .all_channels()
            .first_valid_layer()
            .all_attributes()
            .from_buffered(Cursor::new(bytes))
            .map_err(|e| e.to_string())?;
        let channels: HashMap<_, _> = file
            .layer_data
            .channel_data
            .list
            .into_iter()
            .map(|ch| (ch.name.to_string(), ch.sample_data))
            .collect();
        let planes = Planes { channels, n };
        planes.restore(m, [w as u32, h as u32], lobes)
    }
}

struct Planes {
    channels: HashMap<String, FlatSamples>,
    n: usize,
}

impl Planes {
    fn floats(&self, name: &str) -> Result<&[f32], String> {
        match self.channels.get(name) {
            Some(FlatSamples::F32(v)) if v.len() == self.n && v.iter().all(|x| x.is_finite()) => {
                Ok(v)
            }
            _ => Err(format!("Missing or invalid float channel {name}")),
        }
    }

    fn integers(&self, name: &str) -> Result<&[u32], String> {
        match self.channels.get(name) {
            Some(FlatSamples::U32(v)) if v.len() == self.n => Ok(v),
            _ => Err(format!("Missing or invalid integer channel {name}")),
        }
    }

    fn vector(
        &self,
        prefix: &str,
        labels: [&str; 3],
    ) -> Result<impl Fn(usize) -> Vec3 + '_, String> {
        let [a, b, c] = labels.map(|c| self.floats(&format!("{prefix}.{c}")));
        let (a, b, c) = (a?, b?, c?);
        Ok(move |i| Vec3::new(a[i], b[i], c[i]))
    }

    fn restore(&self, m: Manifest, size: [u32; 2], lobes: usize) -> Result<FrameLightmap, String> {
        let mut sources = vec!["environment".to_owned(), "emission".to_owned()];
        sources.extend((0..m.lamps).map(|i| format!("lamp_{i}")));
        let n = self.n;
        let stride = PREFIX + sources.len() * SOURCE;
        let mut capture = Capture {
            names: MatteNames::new(&m.objects)?,
            objects: m.objects,
            ids: m.ids,
            sources,
            primary: (0..n).map(|_| Receiver::default()).collect(),
            positions: Vec::with_capacity(n),
            parts: vec![Vec3::ZERO; n * stride],
            overlaps: HashMap::new(),
            extra_count: 0,
        };
        let mut passes = Vec::with_capacity(n);
        let mut beauty = Vec::with_capacity(n);
        let raw = self.vector("raw", ["R", "G", "B"])?;
        let alpha = self.floats("A")?;
        let samples = self.floats("samples")?;
        let distance = self.floats("Z")?;
        let coverage = self.floats("coverage")?;
        let normal = self.vector("normal", ["X", "Y", "Z"])?;
        let albedo = self.vector("albedo", ["R", "G", "B"])?;
        let position = self.vector("position", ["X", "Y", "Z"])?;
        let mut paths = 0u64;
        for i in 0..n {
            if !(1.0..=16_777_216.).contains(&samples[i])
                || samples[i].fract() != 0.
                || !(0.0..=1.0).contains(&alpha[i])
                || !(0.0..=1.0).contains(&coverage[i])
            {
                return Err("Invalid archived sample counts or coverage".into());
            }
            paths += samples[i] as u64;
            beauty.push(raw(i).extend(alpha[i]));
            capture
                .positions
                .push(position(i) * (coverage[i] * samples[i]).max(1.));
            passes.push(Passes {
                albedo: albedo(i),
                normal: normal(i),
                coverage: coverage[i],
                samples: samples[i] as u32,
                distance: distance[i],
                ..Default::default()
            });
        }
        // A sparsely stored contribution still expands into a full stride.
        let mut extras = 0usize;
        for slot in 1..m.active.len() {
            let counts = self.integers(&format!("replay{slot}.count"))?;
            let occupied = counts.iter().filter(|&&v| v != 0).count();
            extras = extras.checked_add(occupied).ok_or("Too many receivers")?;
        }
        if extras > 0 {
            reserve_receivers(extras, stride)?;
        }
        let mut remaining: Vec<u32> = passes.iter().map(|p| p.samples).collect();
        for (slot, active) in m.active.iter().enumerate() {
            let objects = self.integers(&format!("replay{slot}.index"))?;
            let counts = self.integers(&format!("replay{slot}.count"))?;
            let mut components = Vec::new();
            for &part in active {
                let prefix = format!("replay{slot}.p{part}");
                let index = restore_index(part, lobes);
                components.push((index, self.vector(&prefix, ["R", "G", "B"])?));
            }
            for i in 0..n {
                if slot > 0 && counts[i] == 0 {
                    continue;
                }
                let object = objects[i];
                if counts[i] == 0 || (object != SKY && object as usize >= capture.ids.len()) {
                    return Err("Unknown light map receiver".into());
                }
                remaining[i] = remaining[i]
                    .checked_sub(counts[i])
                    .ok_or("Excess light map samples")?;
                let receiver = Receiver {
                    object,
                    count: counts[i],
                };
                let parts = if slot == 0 {
                    capture.primary[i] = receiver;
                    &mut capture.parts[i * stride..][..stride]
                } else {
                    let extras = capture.overlaps.entry(i).or_default();
                    if extras.len() + 1 != slot
                        || capture.primary[i].object == object
                        || extras.iter().any(|e| e.receiver.object == object)
                    {
                        return Err("Repeated or missing receiver slot".into());
                    }
                    extras.push(Extra {
                        receiver,
                        parts: vec![Vec3::ZERO; stride],
                    });
                    capture.extra_count += 1;
                    &mut extras.last_mut().unwrap().parts[..]
                };
                for (index, plane) in &components {
                    parts[*index] = plane(i);
                }
            }
        }
        if remaining.iter().any(|&s| s != 0) {
            return Err("Incomplete light map samples".into());
        }
        Ok(FrameLightmap {
            report: RenderReport {
                device: "EXR".into(),
                size,
                paths,
                working_space: m.working,
                output_space: m.output,
            },
            settings: RenderSettings::default(),
            view: None,
            output: if m.working == m.output {
                Mat3::IDENTITY
            } else {
                m.working.transform_to(m.output)
            },
            capture,
            passes,
            beauty,
        })
    }
}

// Version 1 stored three scattering components per path class. Preserve
// those slot numbers and expand the missing volume component to black.
fn restore_index(part: usize, lobes: usize) -> usize {
    if part < PREFIX {
        return part;
    }
    let n = part - PREFIX;
    PREFIX + n / lobes * LOBES + n % lobes
}

#[test]
fn old_archives_expand_without_changing_source_or_lobe() {
    for part in 0..PREFIX {
        assert_eq!(restore_index(part, 3), part);
    }
    for source in 0..10 {
        for bounce in 0..2 {
            for lobe in 0..3 {
                let old = PREFIX + 6 * source + 3 * bounce + lobe;
                let new = offset(source, bounce == 1) + lobe;
                assert_eq!(restore_index(old, 3), new);
                assert_eq!(restore_index(new, LOBES), new);
            }
        }
    }
}
