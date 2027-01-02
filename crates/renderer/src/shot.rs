//! Incremental CPU rendering and common camera, film and encoding.
use super::*;
use exr::prelude::f16;
use rayon::prelude::*;
use std::borrow::Cow;

mod grain;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) mod native;

/// The picture is a part of a larger frame, as when only a region is rendered.
/// On the CPU it holds exactly the pixels that the whole frame would have there.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Crop {
    /// Width and height of the whole frame, which the field of view refers to.
    pub frame: [u32; 2],
    /// Left and top edge of the picture in the frame.
    pub at: [u32; 2],
}

/// Where the camera is when the shutter closes. It goes straight there and turns at the
/// same time.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Stance {
    pub eye: [f32; 3],
    pub target: [f32; 3],
    /// Vertical field of view in degrees. That of the settings if absent.
    #[serde(default)]
    pub vertical_fov: Option<f32>,
    /// That of the view if absent, or the new distance of the target.
    #[serde(default)]
    pub focus: Option<f32>,
}

/// Display and lens settings. An absent aperture selects a pinhole.
/// Tone None selects the legacy preview curve. ToneMapping::None clips.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct View {
    pub tone: Option<ToneMapping>,
    #[serde(skip_serializing_if = "Sampler::is_independent")]
    pub sampler: Sampler,
    pub bloom: f32,
    /// Lens f-number.
    pub aperture: Option<f32>,
    /// Distance to the plane of focus, in metres. Defaults to the target.
    pub focus: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub crop: Option<Crop>,
    /// Movement of the camera while the shutter is open.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub end: Option<Stance>,
}

/// Where the camera stands, and the lens that it has there.
#[derive(Clone, Copy, Default)]
pub(crate) struct Stand {
    pub eye: Vec3,
    pub target: Vec3,
    pub scale: f32,
    pub aperture: f32,
    pub focus: f32,
}

#[derive(Clone)]
struct Lens {
    crop: Crop,
    sampler: Sampler,
    eye: Vec3,
    forward: Vec3,
    right: Vec3,
    up: Vec3,
    scale: f32,
    aperture: f32,
    focus: f32,
    /// The first and the last place of a camera that moves.
    way: Option<[Stand; 2]>,
}

impl Stand {
    fn lerp(self, end: Self, part: f32) -> Self {
        let of = |a: f32, b: f32| a + (b - a) * part;
        Self {
            eye: self.eye + (end.eye - self.eye) * part,
            target: self.target + (end.target - self.target) * part,
            scale: of(self.scale, end.scale),
            aperture: of(self.aperture, end.aperture),
            focus: of(self.focus, end.focus),
        }
    }

    /// Forward, right and up.
    fn axes(&self) -> Result<[Vec3; 3], &'static str> {
        let aim = self.target - self.eye;
        let forward = aim.try_normalize().ok_or("Invalid camera direction")?;
        let right = forward
            .cross(Vec3::Y)
            .try_normalize()
            .ok_or("Camera direction parallel to up")?;
        Ok([forward, right, right.cross(forward)])
    }
}

impl Lens {
    /// `moving` tells whether anything in the scene moves.
    fn path(&self, settings: &RenderSettings, i: usize, n: u32, moving: bool) -> LightPath {
        let width = settings.width as usize;
        let Crop { frame, at } = self.crop;
        let x = i % width + at[0] as usize;
        let y = i / width + at[1] as usize;
        let pixel = Vec2::new(
            x as f32 - frame[0] as f32 * 0.5,
            y as f32 - frame[1] as f32 * 0.5,
        );
        let i = y * frame[0] as usize + x;
        let mut random = Random::camera(i, settings.seed, n, self.sampler);
        let place = pixel + random.pair();
        // Pictures at rest need no number for the time.
        let moment = if moving || self.way.is_some() {
            random.next()
        } else {
            0.
        };
        let (origin, dir) = self.at(moment).ray(place, &mut random);
        LightPath {
            moment,
            ..LightPath::new(origin, dir, random)
        }
    }

    fn new(s: &RenderSettings, view: Option<&View>) -> Result<Self, String> {
        let eye = Vec3::from_array(s.eye);
        let target = Vec3::from_array(s.target);
        let crop = view.and_then(|v| v.crop).unwrap_or(Crop {
            frame: [s.width, s.height],
            at: [0; 2],
        });
        let stand = |eye: Vec3, target: Vec3, fov: f32, focus: Option<f32>| {
            let tangent = (0.5 * fov.to_radians()).tan();
            Stand {
                eye,
                target,
                scale: 2. * tangent / crop.frame[1] as f32,
                // 24 mm sensor height. The aperture radius is half the focal length
                // divided by the f-number. Rays converge on a plane, not a sphere.
                aperture: view
                    .and_then(|v| v.aperture)
                    .map_or(0., |v| 0.006 / (tangent * v)),
                focus: focus
                    .or(view.and_then(|v| v.focus))
                    .unwrap_or_else(|| (target - eye).length()),
            }
        };
        let start = stand(eye, target, s.vertical_fov, None);
        let [forward, right, up] = start.axes()?;
        let way = match view.and_then(|v| v.end) {
            Some(end) => {
                let fov = end.vertical_fov.unwrap_or(s.vertical_fov);
                let last = stand(end.eye.into(), end.target.into(), fov, end.focus);
                let fits = (1.0..179.0).contains(&fov) && last.focus > 0.;
                let steps = (0..=16).map(|i| start.lerp(last, i as f32 / 16.));
                if !fits || !steps.into_iter().all(|stand| stand.axes().is_ok()) {
                    return Err("Invalid movement of the camera".into());
                }
                Some([start, last])
            }
            None => None,
        };
        let Stand {
            scale,
            aperture,
            focus,
            ..
        } = start;
        Ok(Self {
            crop,
            sampler: view.map_or(Sampler::Independent, |v| v.sampler),
            eye,
            forward,
            right,
            up,
            scale,
            aperture,
            focus,
            way,
        })
    }

    /// The same at a moment while the shutter is open, standing still.
    fn at(&self, moment: f32) -> Cow<'_, Self> {
        let Some([start, end]) = self.way else {
            return Cow::Borrowed(self);
        };
        let now = start.lerp(end, moment);
        // `new` looked at the way, so this is only to be sure.
        let [forward, right, up] = now.axes().unwrap_or([self.forward, self.right, self.up]);
        Cow::Owned(Self {
            eye: now.eye,
            forward,
            right,
            up,
            scale: now.scale,
            aperture: now.aperture,
            focus: now.focus,
            way: None,
            ..*self
        })
    }

    /// Through a place on the picture, in pixels from its middle.
    fn ray(&self, place: Vec2, random: &mut Random) -> (Vec3, Vec3) {
        let p = place * self.scale;
        let toward = self.forward + self.right * p.x - self.up * p.y;
        if self.aperture == 0. {
            return (self.eye, toward.normalize());
        }
        let (sn, cs) = (random.next() * TAU).sin_cos();
        let offset = (self.right * cs + self.up * sn) * self.aperture * random.next().sqrt();
        (
            self.eye + offset,
            (toward * self.focus - offset).normalize(),
        )
    }
}

impl RenderSettings {
    pub fn validate(&self, view: &View) -> Result<(), String> {
        self.film_spec(view).map(|_| ())
    }

    fn film_spec(&self, view: &View) -> Result<(usize, Lens), String> {
        let s = self;
        // The film adds one f32 alpha per covered sample. Beyond 2^24
        // the increment rounds away and fully covered pixels fade.
        if s.samples > 1 << f32::MANTISSA_DIGITS {
            return Err("The film supports up to 16777216 samples per pixel".into());
        }
        if s.width == 0
            || s.height == 0
            || s.samples == 0
            || !(1.0..179.0).contains(&s.vertical_fov)
            || !s.exposure.is_finite()
            || s.exposure <= 0.
            || !s.seconds.is_finite()
        {
            return Err("Invalid dimensions, sample count, field of view, time or exposure".into());
        }
        if let Some(Crop { frame, at }) = view.crop
            && ![s.width, s.height]
                .iter()
                .zip(at)
                .zip(frame)
                .all(|((size, at), frame)| at.checked_add(*size).is_some_and(|end| end <= frame))
        {
            return Err("The region reaches beyond the frame".into());
        }
        let count = (s.width as usize)
            .checked_mul(s.height as usize)
            .ok_or("Image size overflow")?;
        let per_pixel = 36 + if s.denoise { grain::Cleaner::BYTES } else { 0 };
        let bytes = count.checked_mul(per_pixel).ok_or("Image size overflow")?;
        painting::memory::room_for(bytes as u64).map_err(|e| e.to_string())?;

        if !view.bloom.is_finite()
            || view.bloom < 0.
            || [view.aperture, view.focus]
                .into_iter()
                .flatten()
                .any(|v| !v.is_finite() || v <= 0.)
        {
            return Err("Invalid aperture, focus or bloom".into());
        }
        let lens = Lens::new(s, Some(view))?;
        if !lens.forward.is_finite()
            || !lens.focus.is_finite()
            || !lens.aperture.is_finite()
            || !lens.scale.is_finite()
        {
            return Err("Camera parameters exceed the supported range".into());
        }
        Ok((count, lens))
    }
}

/// A single CPU render with an explicit path budget per advance.
pub struct OfflineRender {
    studio: Studio,
    film: Film,
}

impl OfflineRender {
    pub fn new(
        scene: Scene,
        lights: impl Lighting + 'static,
        settings: RenderSettings,
        view: View,
    ) -> Result<Self, String> {
        Self::with_space(scene, lights, settings, view, ColorSpace::Rec709)
    }
    /// Trace in the requested gamut and deliver linear Rec.709 for the editor.
    pub fn with_space(
        scene: Scene,
        lights: impl Lighting + 'static,
        settings: RenderSettings,
        view: View,
        working_space: ColorSpace,
    ) -> Result<Self, String> {
        settings.film_spec(&view)?;
        let mut studio = Studio::prepare(scene, lights, working_space)?;
        studio.prepare_lights()?;
        Self::of(studio, settings, view)
    }

    fn of(studio: Studio, settings: RenderSettings, view: View) -> Result<Self, String> {
        let mut film = Film::new(settings, view, ColorSpace::Rec709)?;
        if studio.working_space != film.space
            && let Some(cleaner) = &mut film.cleaner
        {
            cleaner.output = Some(studio.working_space.transform_to(film.space));
        }
        Ok(Self { studio, film })
    }
    pub fn rows(&self) -> usize {
        self.film.rows()
    }
    pub fn height(&self) -> usize {
        self.film.height()
    }
    /// Every path is traced. Only filtering can remain, so callers may then
    /// raise the work per step to cover whole passes.
    pub fn traced(&self) -> bool {
        self.film.first == self.film.pixels.len()
    }
    /// Trace at most this many paths, then spend each remaining unit on a
    /// pixel of one filtering pass. Return true once encoding can begin.
    pub fn advance(&mut self, paths: usize) -> bool {
        self.film.advance(&self.studio, paths)
    }
    pub fn png(&self) -> Result<Vec<u8>, String> {
        self.film.png()
    }
    pub fn exr(&self) -> Result<Vec<u8>, String> {
        self.film.exr()
    }
    pub fn sums(&self) -> &[Vec4] {
        &self.film.pixels
    }
}

struct Film {
    lens: Lens,
    settings: RenderSettings,
    tone: Option<ToneMapping>,
    bloom: f32,
    space: ColorSpace,
    pixels: Vec<Vec4>,
    cleaner: Option<Box<grain::Cleaner>>,
    first: usize,
    partial: u32,
}

impl Film {
    fn new(settings: RenderSettings, view: View, space: ColorSpace) -> Result<Self, String> {
        let (count, lens) = settings.film_spec(&view)?;
        let mut pixels = Vec::new();
        pixels
            .try_reserve_exact(count)
            .map_err(|e| format!("Insufficient memory for the render: {e}"))?;
        pixels.resize(count, Vec4::ZERO);
        let cleaner = if settings.denoise {
            Some(Box::new(grain::Cleaner::new(
                count,
                settings.width as usize,
                lens.scale,
                lens.eye,
            )?))
        } else {
            None
        };
        Ok(Self {
            cleaner,
            settings,
            lens,
            pixels,
            tone: view.tone,
            bloom: view.bloom,
            space,
            first: 0,
            partial: 0,
        })
    }
    pub fn rows(&self) -> usize {
        let rows = self.first / self.settings.width as usize;
        if self.cleaner.is_some() {
            rows.min(self.height() - 1)
        } else {
            rows
        }
    }
    pub fn height(&self) -> usize {
        self.settings.height as usize
    }

    /// Trace at most this many paths. The result is true once all pixels are ready.
    /// Each path has its own random stream, independent of chunking and thread count.
    fn advance(&mut self, studio: &Studio, paths: usize) -> bool {
        if paths == 0 {
            return self.ready();
        }
        if self.first == self.pixels.len() {
            return self.clean(paths);
        }
        let s = &self.settings;
        let budget = (paths as u64).saturating_add(self.partial as u64);
        let samples = s.samples as u64;
        let complete = (budget / samples).min((self.pixels.len() - self.first) as u64) as usize;
        let remainder = (budget % samples) as u32;
        let matrix = studio.working_space.transform_to(self.space);
        let end = (self.first + complete + usize::from(remainder != 0)).min(self.pixels.len());
        let moving = studio.moves();
        let trace = |offset: usize, output: &mut Vec4, mut guide: Option<&mut grain::Guide>| {
            let i = self.first + offset;
            let start = if offset == 0 { self.partial } else { 0 };
            let stop = if offset == complete {
                remainder
            } else {
                s.samples
            };
            for n in start..stop {
                let mut path = self.lens.path(s, i, n, moving);
                let mut surface = None;
                loop {
                    let hit = studio.visible(path.origin, path.dir, path.moment, &mut path.random);
                    if path.depth == 0 && guide.is_some() {
                        surface = hit.as_ref().and_then(|h| grain::Surface::of(h, -path.dir));
                    }
                    if !path.bounce(studio, s, hit.as_ref()) {
                        break;
                    }
                }
                if let Some(g) = guide.as_deref_mut() {
                    g.path(surface, &path);
                }
                *output += path.result();
            }
            // When enabled, the cleaner converts the film after filtering.
            if guide.is_none() && stop == s.samples && studio.working_space != self.space {
                *output = (matrix * output.truncate()).extend(output.w);
            }
        };
        let part = self.first..end;
        let pixels = self.pixels[part.clone()].par_iter_mut().enumerate();
        match &mut self.cleaner {
            Some(cleaner) => pixels
                .zip(&mut cleaner.guides()[part])
                .for_each(|((i, pixel), guide)| trace(i, pixel, Some(guide))),
            None => pixels.for_each(|(i, pixel)| trace(i, pixel, None)),
        }
        self.first += complete;
        self.partial = remainder;
        if self.first < self.pixels.len() {
            return false;
        }
        self.clean((budget - complete as u64 * samples) as usize)
    }

    fn clean(&mut self, budget: usize) -> bool {
        if let Some(cleaner) = &mut self.cleaner
            && cleaner.advance(&mut self.pixels, budget)
        {
            self.cleaner = None;
        }
        self.ready()
    }

    fn ready(&self) -> bool {
        self.first == self.pixels.len() && self.cleaner.is_none()
    }

    fn check(&self) -> Result<(), String> {
        if self.ready() {
            Ok(())
        } else {
            Err("The picture is still being made".into())
        }
    }

    /// Straight-alpha sRGB picture, after the camera's exposure and tone curve.
    pub fn png(&self) -> Result<Vec<u8>, String> {
        encoding::png_file(&self.rgba()?, self.settings.width, self.settings.height)
    }

    fn rgba(&self) -> Result<Vec<u8>, String> {
        self.check()?;
        let s = &self.settings;
        let bloom = (self.bloom > 0.).then(|| Bloom::new(&self.pixels, s));
        let mut bytes = vec![0u8; 4 * self.pixels.len()];
        bytes
            .par_chunks_exact_mut(4)
            .enumerate()
            .for_each(|(i, pixel)| {
                let sum = self.pixels[i];
                if sum.w <= 0. {
                    return;
                }
                let mut rgb = sum.truncate() * (s.exposure / sum.w);
                if let Some(halo) = &bloom {
                    rgb += self.bloom * halo.at(i, s.width as usize);
                }
                let mapped = tone::display(rgb, self.tone);
                pixel[..3].copy_from_slice(&mapped.to_array().map(painting::srgb::linear_to_srgb));
                pixel[3] = (sum.w * 255. / s.samples as f32).round() as u8;
            });
        Ok(bytes)
    }

    /// Scene-linear, premultiplied RGBA half floats, for compositing.
    pub fn exr(&self) -> Result<Vec<u8>, String> {
        self.check()?;
        let s = &self.settings;
        let pixels = self
            .pixels
            .par_iter()
            .map(|sum| {
                (*sum / s.samples as f32)
                    .to_array()
                    .map(|v| f16::from_f32(v.clamp(-65504., 65504.)))
            })
            .collect::<Vec<_>>();
        encoding::exr_file(self.space, &pixels, s.width, s.height)
    }
}

/// Filter highlights at an eighth of the picture resolution.
struct Bloom {
    light: Vec<Vec3>,
    width: usize,
    height: usize,
}
impl Bloom {
    fn new(pixels: &[Vec4], s: &RenderSettings) -> Self {
        let side = s.width as usize;
        let width = side.div_ceil(8);
        let height = (s.height as usize).div_ceil(8);
        let mut light = vec![Vec3::ZERO; width * height];
        for (i, pixel) in pixels.iter().enumerate() {
            let color = pixel.truncate() * (s.exposure / s.samples as f32);
            let strength = (1. - 1. / color.max_element().max(1.)) / 64.;
            light[i / side / 8 * width + i % side / 8] += color * strength;
        }
        for stride in [1, width] {
            let old = light.clone();
            for (i, p) in light.iter_mut().enumerate() {
                let along = if stride == 1 { i % width } else { i / width };
                let limit = if stride == 1 { width } else { height };
                *p = old[i] * 0.375;
                for (r, w) in [(1, 0.25), (2, 0.0625)] {
                    *p += w
                        * (old[i - r.min(along) * stride]
                            + old[i + r.min(limit - 1 - along) * stride]);
                }
            }
        }
        Self {
            light,
            width,
            height,
        }
    }

    fn at(&self, i: usize, width: usize) -> Vec3 {
        let xy = Vec2::new((i % width) as f32, (i / width) as f32) / 8. - 0.4375;
        let weight = xy - xy.floor();
        let pos = xy.floor().as_ivec2();
        let index = |v: i32, n: usize| (v.max(0) as usize).min(n - 1);
        let row = |y| {
            let base = index(y, self.height) * self.width;
            self.light[base + index(pos.x, self.width)]
                .lerp(self.light[base + index(pos.x + 1, self.width)], weight.x)
        };
        row(pos.y).lerp(row(pos.y + 1), weight.y)
    }
}
