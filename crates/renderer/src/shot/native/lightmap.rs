//! One optional recording per active path. Camera samples that see different
//! objects in the same pixel stay separate until the user chooses a mix.
use super::*;
use crate::cryptomatte::MatteNames;
use std::collections::HashMap;

const SKY: u32 = u32::MAX;

/// Linear gains in the capture's working primaries. Missing gains are one.
/// Object-specific gains multiply global gains at the first visible mesh.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct LightMix {
    pub sources: BTreeMap<String, [f32; 3]>,
    pub objects: BTreeMap<u64, BTreeMap<String, [f32; 3]>>,
    pub direct: f32,
    pub indirect: f32,
    pub exposure_stops: f32,
}

impl Default for LightMix {
    fn default() -> Self {
        Self {
            sources: BTreeMap::new(),
            objects: BTreeMap::new(),
            direct: 1.,
            indirect: 1.,
            exposure_stops: 0.,
        }
    }
}

// GPU shadow batches finish before camera attenuation. Stage their radiance
// until the shared integrator applies the foreground, haze and path weight.
pub(crate) struct Recording {
    object: u32,
    position: Vec3,
    parts: Vec<Vec3>,
    pending: Vec<Vec3>,
}

impl Recording {
    pub(crate) fn lamp(&mut self, source: usize, value: Vec3) {
        self.pending[source] += value;
    }

    pub(crate) fn surface(&mut self, hit: &Hit) {
        self.object = hit.object;
        self.position = hit.position;
    }

    pub(crate) fn fixed(&mut self, value: Vec3) {
        self.parts[0] += value;
    }

    pub(crate) fn environment(&mut self, depth: u32, value: Vec3) {
        self.parts[1 + usize::from(depth > 0)] += value;
    }

    pub(crate) fn emission(&mut self, depth: u32, value: Vec3) {
        self.parts[3 + usize::from(depth > 0)] += value;
    }

    pub(crate) fn connect(&mut self, depth: u32, throughput: Vec3) {
        for (source, value) in self.pending.iter_mut().enumerate() {
            self.parts[5 + source * 2 + usize::from(depth > 0)] += throughput * *value;
            *value = Vec3::ZERO;
        }
    }
}

#[derive(Default)]
struct Receiver {
    object: u32,
    count: u32,
}

struct Extra {
    receiver: Receiver,
    parts: Vec<Vec3>,
}

pub(super) struct Capture {
    sources: Vec<String>,
    ids: Vec<u64>,
    names: MatteNames,
    primary: Vec<Receiver>,
    positions: Vec<Vec3>,
    parts: Vec<Vec3>,
    overlaps: HashMap<usize, Vec<Extra>>,
    extra_count: usize,
}

impl Capture {
    fn new(studio: &Studio, pixels: usize) -> Result<Self, String> {
        let lamps = studio.lights.light_count();
        // Include geometry guides, coverage, full float matte layers, wave
        // staging, and space for the encoded file as well as the live film.
        let bytes = lamps
            .checked_mul(128)
            .and_then(|n| n.checked_add(1280))
            .and_then(|n| n.checked_mul(pixels))
            .ok_or("Light map size overflow")?;
        if lamps > 1024 {
            return Err("Light maps support up to 1024 analytic sources".into());
        }
        painting::memory::room_for(bytes as u64).map_err(|e| e.to_string())?;
        let mut sources = vec!["environment".into(), "emission".into()];
        sources.extend((0..lamps).map(|i| format!("lamp_{i}")));
        let objects: Vec<_> = studio
            .objects
            .iter()
            .map(|o| {
                let name = format!("{}#{}", o.name, o.id);
                let material = if o.materialx.is_some() {
                    format!("override_{}", o.id)
                } else {
                    format!("material_{}", o.material)
                };
                (name.clone(), material, name)
            })
            .collect();
        Ok(Self {
            ids: studio.objects.iter().map(|o| o.id).collect(),
            names: MatteNames::new(&objects)?,
            primary: (0..pixels).map(|_| Receiver::default()).collect(),
            positions: vec![Vec3::ZERO; pixels],
            parts: vec![Vec3::ZERO; pixels * (1 + sources.len() * 2)],
            overlaps: HashMap::new(),
            extra_count: 0,
            sources,
        })
    }

    pub(super) fn start(&self) -> Box<Recording> {
        Box::new(Recording {
            object: SKY,
            position: Vec3::ZERO,
            parts: vec![Vec3::ZERO; self.stride()],
            pending: vec![Vec3::ZERO; self.sources.len() - 2],
        })
    }

    fn stride(&self) -> usize {
        1 + 2 * self.sources.len()
    }

    pub(super) fn add(&mut self, i: usize, sample: &Recording) -> Result<(), String> {
        let stride = self.stride();
        self.positions[i] += sample.position;
        let first = &mut self.primary[i];
        let parts = if first.count == 0 || first.object == sample.object {
            first.object = sample.object;
            first.count += 1;
            &mut self.parts[i * stride..][..stride]
        } else {
            let row = self.overlaps.entry(i).or_default();
            let slot = if let Some(index) =
                row.iter().position(|e| e.receiver.object == sample.object)
            {
                &mut row[index]
            } else {
                if self.extra_count.is_multiple_of(4096) {
                    painting::memory::room_for((4096 * (128 + stride * size_of::<Vec3>())) as u64)
                        .map_err(|e| e.to_string())?;
                }
                self.extra_count += 1;
                row.push(Extra {
                    receiver: Receiver {
                        object: sample.object,
                        count: 0,
                    },
                    parts: vec![Vec3::ZERO; stride],
                });
                row.last_mut().unwrap()
            };
            slot.receiver.count += 1;
            &mut slot.parts[..]
        };
        for (dst, src) in parts.iter_mut().zip(&sample.parts) {
            *dst += *src;
            if !dst.is_finite() {
                return Err("Light contribution overflow".into());
            }
        }
        Ok(())
    }

    fn receivers(&self, i: usize) -> impl Iterator<Item = (&Receiver, &[Vec3])> {
        let stride = self.stride();
        std::iter::once((&self.primary[i], &self.parts[i * stride..][..stride])).chain(
            self.overlaps
                .get(&i)
                .into_iter()
                .flatten()
                .map(|e| (&e.receiver, e.parts.as_slice())),
        )
    }
}

/// Reusable, unfiltered camera capture. No scene or device is retained.
pub struct FrameLightmap {
    pub report: RenderReport,
    capture: Capture,
    passes: Vec<Passes>,
    beauty: Vec<Vec4>,
    output: Mat3,
}

impl Renderer {
    /// Capture a single camera-resolution light map. Both optional beauty
    /// filters are disabled so all stored contributions remain additive.
    pub fn lightmap(
        &mut self,
        options: &Job,
        progress: impl FnMut(usize, usize) -> bool,
    ) -> Result<Option<FrameLightmap>, String> {
        let mut raw = options.clone();
        raw.settings.denoise = false;
        raw.denoise = false;
        raw.passes = true;
        let (count, _) = raw.settings.film_spec(&raw.view)?;
        let mut capture = Capture::new(&self.studio, count)?;
        let Some(frame) = self.render_recorded(&raw, progress, Some(&mut capture))? else {
            return Ok(None);
        };
        let mut beauty = frame.film.pixels;
        for pixel in &mut beauty {
            *pixel /= raw.settings.samples as f32;
        }
        let output = if self.working_space() == raw.output_space {
            Mat3::IDENTITY
        } else {
            self.working_space().transform_to(raw.output_space)
        };
        Ok(Some(FrameLightmap {
            report: frame.report,
            capture,
            passes: frame.passes.ok_or("Missing light map passes")?,
            beauty,
            output,
        }))
    }
}

struct Gains {
    global: Vec<Vec3>,
    local: HashMap<u32, Vec<Vec3>>,
}

impl FrameLightmap {
    pub fn sources(&self) -> &[String] {
        &self.capture.sources
    }

    fn gains(&self, mix: &LightMix) -> Result<Gains, String> {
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

    /// Premultiplied scene-linear RGBA in the requested output space.
    pub fn pixels(&self, mix: &LightMix) -> Result<Vec<[f32; 4]>, String> {
        let gains = self.gains(mix)?;
        let neutral = gains.local.is_empty() && gains.global.iter().all(|&g| g == Vec3::ONE);
        self.beauty
            .par_iter()
            .with_min_len(4096)
            .enumerate()
            .map(|(i, original)| {
                if neutral {
                    return Ok(original.to_array());
                }
                let mut sum = Vec3::ZERO;
                for (receiver, parts) in self.capture.receivers(i) {
                    let weights = gains.local.get(&receiver.object).unwrap_or(&gains.global);
                    for (part, gain) in parts.iter().zip(weights) {
                        sum += *part * *gain;
                    }
                }
                let rgb = self.output * (sum / self.passes[i].samples as f32);
                if !rgb.is_finite() {
                    return Err("Relighting overflow".into());
                }
                Ok(rgb.extend(original.w).to_array())
            })
            .collect()
    }
}

impl FrameLightmap {
    /// Mixed RGBA plus the original source layers, guides and Cryptomatte.
    /// Repeated exports always start from the unmodified capture.
    pub fn exr(&self, mix: &LightMix) -> Result<Vec<u8>, String> {
        use exr::prelude::{
            AnyChannel, AnyChannels, Encoding, FlatSamples, Image, Layer, LayerAttributes,
            WritableImage,
        };
        let count = self.passes.len();
        let capture = &self.capture;
        painting::memory::room_for((count * (800 + capture.stride() * 36)) as u64)
            .map_err(|e| e.to_string())?;
        let pixels = self.pixels(mix)?;
        let mut channels = Vec::new();
        let mut add = |name: &str, data: Vec<f32>| -> Result<(), String> {
            if data.iter().any(|v| !v.is_finite()) {
                return Err(format!("Non-finite light map channel {name}"));
            }
            channels.push(AnyChannel::new(name, FlatSamples::F32(data)));
            Ok(())
        };
        for (c, name) in ["R", "G", "B", "A"].iter().enumerate() {
            add(name, pixels.iter().map(|p| p[c]).collect())?;
        }
        drop(pixels);
        for (c, name) in ["R", "G", "B"].iter().enumerate() {
            add(
                &format!("raw.{name}"),
                self.beauty.iter().map(|p| p[c]).collect(),
            )?;
            add(
                &format!("albedo.{name}"),
                self.passes.iter().map(|p| p.albedo[c]).collect(),
            )?;
        }
        for (c, name) in ["X", "Y", "Z"].iter().enumerate() {
            add(
                &format!("normal.{name}"),
                self.passes.iter().map(|p| p.normal[c]).collect(),
            )?;
            add(
                &format!("position.{name}"),
                self.passes
                    .iter()
                    .enumerate()
                    .map(|(i, p)| capture.positions[i][c] / (p.coverage * p.samples as f32).max(1.))
                    .collect(),
            )?;
        }
        add("Z", self.passes.iter().map(|p| p.distance).collect())?;
        add("coverage", self.passes.iter().map(|p| p.coverage).collect())?;
        add(
            "samples",
            self.passes.iter().map(|p| p.samples as f32).collect(),
        )?;
        for part in 0..capture.stride() {
            let prefix = if part == 0 {
                "fixed".into()
            } else {
                let name = &self.sources()[(part - 1) / 2];
                let path = if part % 2 == 1 { "direct" } else { "indirect" };
                format!("{name}.{path}")
            };
            let mut rgb = [const { Vec::new() }; 3];
            for plane in &mut rgb {
                plane.reserve_exact(count);
            }
            for (i, p) in self.passes.iter().enumerate() {
                let sum = capture
                    .receivers(i)
                    .map(|(_, values)| values[part])
                    .sum::<Vec3>();
                let color = self.output * (sum / p.samples as f32);
                for (plane, value) in rgb.iter_mut().zip(color.to_array()) {
                    plane.push(value);
                }
            }
            for (c, plane) in ["R", "G", "B"].into_iter().zip(rgb) {
                add(&format!("{prefix}.{c}"), plane)?;
            }
        }
        // Read each pixel directly from the capture. A second full-frame
        // collection would require one allocation per covered pixel.
        let mut attributes = LayerAttributes::default();
        capture.names.append(
            count,
            |i| {
                let samples = self.passes[i].samples as f32;
                capture
                    .receivers(i)
                    .filter(|(r, _)| r.object != SKY)
                    .map(move |(r, _)| (r.object, r.count as f32 / samples))
            },
            &mut channels,
            &mut attributes,
        )?;
        let [w, h] = self.report.size;
        if (w as usize).checked_mul(h as usize) != Some(count) {
            return Err("Frame dimensions changed".into());
        }
        let layer = Layer::new(
            (w as usize, h as usize),
            attributes,
            Encoding::SMALL_LOSSLESS,
            AnyChannels::sort(channels.into()),
        );
        let mut image = Image::from_layer(layer);
        image.attributes.chromaticities = Some(self.report.output_space.chromaticities());
        let mut bytes = std::io::Cursor::new(Vec::new());
        image
            .write()
            .to_buffered(&mut bytes)
            .map_err(|e| format!("Cannot write EXR light map: {e}"))?;
        Ok(bytes.into_inner())
    }
}
