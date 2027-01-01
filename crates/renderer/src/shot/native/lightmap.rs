//! One optional recording per active path. Camera samples that see different
//! objects in the same pixel stay separate until the user chooses a mix.
use super::*;
use crate::cryptomatte::MatteNames;
use std::collections::HashMap;

mod archive;
mod mix;
pub use mix::{LightGroup, LightMix};

const SKY: u32 = u32::MAX;

// Visible sky and emission have no scattering event. All other contributions
// retain the camera-side event even when later surfaces use different lobes.
const PREFIX: usize = 3; // fixed, visible sky, visible emission
const LOBES: usize = 4;
const SOURCE: usize = 2 * LOBES;
const DIFFUSE: usize = 0;
const SPECULAR: usize = 1;
const TRANSMISSION: usize = 2;
const VOLUME: usize = 3;

fn offset(source: usize, indirect: bool) -> usize {
    PREFIX + source * SOURCE + usize::from(indirect) * LOBES
}

// GPU shadow batches finish before camera attenuation. Stage their radiance
// until the shared integrator applies the foreground, haze and path weight.
pub(crate) struct Recording {
    object: u32,
    position: Vec3,
    parts: Vec<Vec3>,
    pending: Vec<[Vec3; LOBES]>,
    first: usize,
}

impl Recording {
    pub(crate) fn for_bake(lamps: usize) -> Box<Self> {
        Self::new(lamps)
    }

    // Bake rays start at a diffuse receiver. Seeing the sky or an emitter
    // immediately gives direct irradiance. Any intervening scatter is indirect.
    pub(crate) fn drain_bake(&mut self, mut add: impl FnMut(usize, Vec3, Vec3)) {
        for (source, lobes) in self.parts[PREFIX..]
            .as_chunks::<SOURCE>()
            .0
            .iter()
            .enumerate()
        {
            let direct = if source < 2 {
                self.parts[source + 1]
            } else {
                Vec3::ZERO
            };
            add(source, direct, lobes.iter().copied().sum());
        }
        self.parts.fill(Vec3::ZERO);
        self.pending.fill([Vec3::ZERO; LOBES]);
        self.first = DIFFUSE;
        self.object = SKY;
        self.position = Vec3::ZERO;
    }

    fn new(lamps: usize) -> Box<Self> {
        Box::new(Recording {
            object: SKY,
            position: Vec3::ZERO,
            parts: vec![Vec3::ZERO; PREFIX + (lamps + 2) * SOURCE],
            pending: vec![[Vec3::ZERO; LOBES]; lamps],
            first: DIFFUSE,
        })
    }

    pub(crate) fn lamp(
        &mut self,
        source: usize,
        method: crate::direct::Technique,
        value: Vec3,
        diffuse: Vec3,
    ) {
        let slots = &mut self.pending[source];
        if matches!(method, crate::direct::Technique::Sheet) {
            slots[TRANSMISSION] += value;
        } else {
            slots[DIFFUSE] += diffuse;
            slots[SPECULAR] += value - diffuse;
        }
    }

    pub(crate) fn first_bounce(&mut self, body: bool, transmitted: bool) {
        self.first = if body {
            DIFFUSE
        } else if transmitted {
            TRANSMISSION
        } else {
            SPECULAR
        };
    }

    pub(crate) fn first_in_fog(&mut self) {
        self.first = VOLUME;
    }

    pub(crate) fn surface(&mut self, hit: &Hit) {
        self.object = hit.object;
        self.position = hit.position;
    }

    pub(crate) fn fixed(&mut self, value: Vec3) {
        self.parts[0] += value;
    }

    pub(crate) fn environment(&mut self, depth: u32, value: Vec3) {
        self.visible(0, depth, value);
    }
    pub(crate) fn emission(&mut self, depth: u32, value: Vec3) {
        self.visible(1, depth, value);
    }

    fn visible(&mut self, source: usize, depth: u32, value: Vec3) {
        let index = if depth == 0 {
            1 + source
        } else if depth == 1 && self.first == VOLUME {
            // Light that the first place in the fog receives.
            offset(source, false) + VOLUME
        } else {
            offset(source, true) + self.first
        };
        self.parts[index] += value;
    }

    // Free-flight scattering has its own contribution on the first
    // camera segment, and follows the first surface lobe after a bounce.
    pub(crate) fn volume(&mut self, source: usize, depth: u32, value: Vec3) {
        let lobe = if depth == 0 { VOLUME } else { self.first };
        self.parts[offset(source, depth > 0) + lobe] += value;
    }

    pub(crate) fn reflected(&mut self, source: usize, depth: u32, value: Vec3, diffuse: Vec3) {
        let start = offset(source, depth > 0);
        if depth == 0 {
            self.parts[start + DIFFUSE] += diffuse;
            self.parts[start + SPECULAR] += value - diffuse;
        } else {
            self.parts[start + self.first] += value;
        }
    }

    pub(crate) fn connect(&mut self, depth: u32, throughput: Vec3) {
        for (lamp, values) in self.pending.iter_mut().enumerate() {
            let start = offset(2 + lamp, depth > 0);
            for (lobe, value) in values.iter_mut().enumerate() {
                let slot = if depth == 0 { lobe } else { self.first };
                self.parts[start + slot] += throughput * std::mem::take(value);
            }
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
    objects: Vec<(String, String, String)>,
    primary: Vec<Receiver>,
    positions: Vec<Vec3>,
    parts: Vec<Vec3>,
    overlaps: HashMap<usize, Vec<Extra>>,
    extra_count: usize,
}

// Unlike room_for, check even small increments. Otherwise a long series
// of sparse, individually small receiver allocations has no effective guard.
fn reserve_receivers(count: usize, stride: usize) -> Result<(), String> {
    let bytes = (count as u64).saturating_mul(128 + (stride * size_of::<Vec3>()) as u64);
    painting::memory::Workspace {
        retained: bytes,
        temporary: 0,
    }
    .check()
    .map_err(|e| e.to_string())
}

impl Capture {
    fn new(studio: &Studio, pixels: usize) -> Result<Self, String> {
        let lamps = studio.lights.light_count();
        // Include geometry guides, coverage, full float matte layers, wave
        // staging, and space for the encoded file as well as the live film.
        let bytes = lamps
            .checked_mul(320)
            .and_then(|n| n.checked_add(2048))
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
            objects,
            primary: (0..pixels).map(|_| Receiver::default()).collect(),
            positions: vec![Vec3::ZERO; pixels],
            parts: vec![Vec3::ZERO; pixels * (PREFIX + sources.len() * SOURCE)],
            overlaps: HashMap::new(),
            extra_count: 0,
            sources,
        })
    }

    pub(super) fn start(&self) -> Box<Recording> {
        Recording::new(self.sources.len() - 2)
    }

    fn stride(&self) -> usize {
        PREFIX + SOURCE * self.sources.len()
    }

    /// What another object than the first one in a pixel gets.
    fn extra(&mut self, i: usize, object: u32) -> Result<&mut Extra, String> {
        let stride = self.stride();
        let row = self.overlaps.entry(i).or_default();
        if let Some(index) = row.iter().position(|e| e.receiver.object == object) {
            return Ok(&mut row[index]);
        }
        if self.extra_count.is_multiple_of(4096) {
            reserve_receivers(4096, stride)?;
        }
        self.extra_count += 1;
        row.push(Extra {
            receiver: Receiver { object, count: 0 },
            parts: vec![Vec3::ZERO; stride],
        });
        row.last_mut().ok_or_else(|| "A receiver is missing".into())
    }

    /// The light that the GPU recorded.
    #[cfg(feature = "gpu")]
    fn take(&mut self, records: crate::gpu::path::Records) -> Result<(), String> {
        use crate::gpu::path::{HEAD, Records};
        const OVERFLOW: &str = "Light contribution overflow";
        let stride = self.stride();
        let size = HEAD + 3 * stride;
        let vector = |v: &[u32]| Vec3::from_array([v[0], v[1], v[2]].map(f32::from_bits));
        match records {
            Records::Rows(first, values) => {
                let count = values.len() / size;
                let pixels = first..first + count;
                let valid = values
                    .par_chunks_exact(size)
                    .zip(&mut self.primary[pixels.clone()])
                    .zip(&mut self.positions[pixels])
                    .zip(
                        self.parts[first * stride..][..count * stride].par_chunks_exact_mut(stride),
                    )
                    .map(|(((record, receiver), position), parts)| {
                        *position = vector(record);
                        (receiver.object, receiver.count) = (record[3], record[4]);
                        for (part, value) in parts.iter_mut().zip(record[HEAD..].as_chunks::<3>().0)
                        {
                            *part = vector(value);
                        }
                        parts.iter().all(|p| p.is_finite())
                    })
                    .reduce(|| true, |a, b| a && b);
                valid.then_some(()).ok_or_else(|| OVERFLOW.into())
            }
            Records::Others(first, values) => {
                for record in values.chunks_exact(size) {
                    let extra = self.extra(first + record[0] as usize, record[3])?;
                    extra.receiver.count += record[4];
                    for (part, value) in extra
                        .parts
                        .iter_mut()
                        .zip(record[HEAD..].as_chunks::<3>().0)
                    {
                        *part += vector(value);
                        if !part.is_finite() {
                            return Err(OVERFLOW.into());
                        }
                    }
                }
                Ok(())
            }
        }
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
            let slot = self.extra(i, sample.object)?;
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
    settings: RenderSettings,
    /// None for an archive, which does not know the camera.
    view: Option<View>,
}

impl Renderer {
    /// Capture a single camera-resolution light map. Both optional beauty
    /// filters are disabled so all stored contributions remain additive.
    pub fn lightmap(
        &mut self,
        options: &Job,
        mut progress: impl FnMut(usize, usize) -> bool,
    ) -> Result<Option<FrameLightmap>, String> {
        let mut raw = options.clone();
        raw.settings.denoise = false;
        raw.denoise = false;
        raw.passes = true;
        let (count, _) = raw.settings.film_spec(&raw.view)?;
        let mut capture = Capture::new(&self.studio, count)?;
        #[cfg(feature = "gpu")]
        let frame = match raw.device {
            RenderDevice::Gpu => self
                .gpu_recorded(&raw, capture.stride())?
                .record(|records| capture.take(records), &mut progress)?,
            RenderDevice::Cpu => self.render_recorded(&raw, progress, Some(&mut capture))?,
        };
        #[cfg(not(feature = "gpu"))]
        let frame = self.render_recorded(&raw, &mut progress, Some(&mut capture))?;
        let Some(frame) = frame else {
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
            settings: raw.settings,
            view: Some(raw.view),
        }))
    }
}

impl FrameLightmap {
    pub fn sources(&self) -> &[String] {
        &self.capture.sources
    }

    /// Mesh IDs and matching Cryptomatte object labels, including off-camera geometry.
    pub fn receivers(&self) -> impl ExactSizeIterator<Item = (u64, &str)> {
        self.capture
            .ids
            .iter()
            .copied()
            .zip(self.capture.objects.iter().map(|o| o.0.as_str()))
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
    /// The mixed picture for the screen, with the exposure, glow and curve of the camera
    /// that it was captured with. `clean` takes out noise, which needs some more time.
    pub fn rgba8(&self, mix: &LightMix, clean: bool) -> Result<Vec<u8>, String> {
        let view = self.view.ok_or("The light map has no camera")?;
        if self.report.output_space != ColorSpace::Rec709 {
            return Err("The screen requires Rec.709 output".into());
        }
        let mut film = Film::new(self.settings.clone(), view, self.report.output_space)?;
        let samples = self.settings.samples as f32;
        for (sum, pixel) in film.pixels.iter_mut().zip(self.pixels(mix)?) {
            *sum = Vec4::from(pixel) * samples;
        }
        film.first = film.pixels.len();
        if clean {
            denoise::filter(&mut film, &self.passes, &mut |_, _| true)?;
        }
        film.rgba()
    }

    /// Mixed RGBA plus the original source layers, guides and Cryptomatte.
    /// Repeated exports always start from the unmodified capture.
    pub fn exr(&self, mix: &LightMix) -> Result<Vec<u8>, String> {
        self.encode_map(mix, false)
    }

    /// Add lossless per-receiver working-space samples to the compositing EXR.
    /// Use [Self::from_archive] to resume editing without loading the scene.
    pub fn archive_exr(&self, mix: &LightMix) -> Result<Vec<u8>, String> {
        self.encode_map(mix, true)
    }

    fn encode_map(&self, mix: &LightMix, editable: bool) -> Result<Vec<u8>, String> {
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
        // Keep existing per-source RGB channels stable. A second partition
        // separates scattering lobes, independent of the selected mix.
        let mut layers = vec![
            ("fixed".to_string(), vec![0]),
            ("visible".to_string(), vec![1, 2]),
        ];
        for (indirect, kind) in [(false, "direct"), (true, "indirect")] {
            for (index, name) in self.sources().iter().enumerate() {
                let start = offset(index, indirect);
                let mut indices: Vec<_> = (start..start + LOBES).collect();
                if index < 2 && !indirect {
                    indices.push(index + 1);
                }
                layers.push((format!("{name}.{kind}"), indices));
            }
            for (lobe, name) in ["diffuse", "specular", "transmission", "volume"]
                .into_iter()
                .enumerate()
            {
                let indices = (0..self.sources().len())
                    .map(|source| offset(source, indirect) + lobe)
                    .collect();
                layers.push((format!("{name}.{kind}"), indices));
            }
        }
        for (prefix, indices) in layers {
            let mut rgb = [const { Vec::new() }; 3];
            for plane in &mut rgb {
                plane.reserve_exact(count);
            }
            for (i, p) in self.passes.iter().enumerate() {
                let sum = capture
                    .receivers(i)
                    .map(|(_, values)| indices.iter().map(|&i| values[i]).sum::<Vec3>())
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
        if editable {
            self.append_archive(&mut attributes, &mut channels)?;
        }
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
