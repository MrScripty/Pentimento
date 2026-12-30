//! A render owns a snapshot. Native callers can prepare it on a worker.
//! Browser callers can budget paths per frame and drop unfinished work.
use super::*;
use crate::look::{SceneLook, illumination::Setup};
use bevy::camera::Exposure;
use exr::prelude::f16;
use pentimento_ipc::{ToneMapping, ViewSettings};
#[cfg(not(target_arch = "wasm32"))]
use std::io::Write;

struct Lens {
    eye: Vec3,
    forward: Vec3,
    right: Vec3,
    up: Vec3,
    scale: f32,
    aperture: f32,
    focus: f32,
}

impl Lens {
    fn new(s: &RenderSettings, view: Option<&ViewSettings>) -> Result<Self, String> {
        let eye = Vec3::from_array(s.eye);
        let aim = Vec3::from_array(s.target) - eye;
        let forward = aim.try_normalize().ok_or("Invalid camera direction")?;
        let right = forward
            .cross(Vec3::Y)
            .try_normalize()
            .ok_or("Camera direction parallel to up")?;
        let up = right.cross(forward);
        let tangent = (0.5 * s.vertical_fov.to_radians()).tan();
        let scale = 2. * tangent / s.height as f32;
        // 24 mm sensor height. The aperture radius is half the focal length
        // divided by the f-number. Rays converge on a plane, not a sphere.
        let aperture = view
            .filter(|v| v.depth_of_field)
            .map_or(0., |v| 0.006 / (tangent * v.aperture));
        let focus = view.and_then(|v| v.focus).unwrap_or_else(|| aim.length());
        Ok(Self {
            eye,
            forward,
            right,
            up,
            scale,
            aperture,
            focus,
        })
    }

    fn ray(&self, pixel: Vec2, random: &mut Random) -> (Vec3, Vec3) {
        let p = (pixel + random.pair()) * self.scale;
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

pub(crate) struct Snapshot {
    scene: Scene,
    canvases: Vec<canvases::Canvas>,
    lights: Setup,
    settings: RenderSettings,
    view: Option<ViewSettings>,
    lens: Lens,
    count: usize,
}

impl Snapshot {
    pub(crate) fn project(world: &mut World) -> Result<Self, String> {
        let profile = world
            .get_resource::<SceneLook>()
            .ok_or("There are no render settings")?
            .render;
        Self::with_profile(world, profile)
    }

    pub(crate) fn with_profile(
        world: &mut World,
        profile: pentimento_ipc::RenderProfile,
    ) -> Result<Self, String> {
        Self::with_profile_at(world, profile, 0.)
    }

    pub(crate) fn with_profile_at(
        world: &mut World,
        profile: pentimento_ipc::RenderProfile,
        seconds: f32,
    ) -> Result<Self, String> {
        let camera = world
            .query_filtered::<&crate::OrbitCamera, With<crate::MainCamera>>()
            .iter(world)
            .next()
            .ok_or("There is no camera")?;
        let look = world
            .get_resource::<SceneLook>()
            .ok_or("There are no render settings")?;
        let view = look.view.clone();
        let settings = RenderSettings {
            width: profile.width,
            height: profile.height,
            transparent: profile.transparent,
            denoise: profile.denoise,
            samples: profile.samples,
            bounces: profile.bounces,
            seed: profile.seed,
            eye: camera.calculate_position().to_array(),
            target: camera.target.to_array(),
            vertical_fov: view.field_of_view,
            exposure: Exposure {
                ev100: view.exposure,
            }
            .exposure(),
            seconds,
        };
        Self::capture(world, settings, Some(view))
    }

    fn capture(
        world: &mut World,
        settings: RenderSettings,
        view: Option<ViewSettings>,
    ) -> Result<Self, String> {
        let s = &settings;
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
        let count = (s.width as usize)
            .checked_mul(s.height as usize)
            .ok_or("Image size overflow")?;
        let each = 36 + if s.denoise { grain::Cleaner::BYTES } else { 0 };
        let bytes = count.checked_mul(each).ok_or("Image size overflow")?;
        painting::memory::room_for(bytes as u64).map_err(|e| e.to_string())?;
        let lens = Lens::new(s, view.as_ref())?;
        let choice = Choice {
            selected_only: false,
            own_geometry: false,
            appearance: true,
        };
        let mut objects = exported(world, false);
        if settings.transparent {
            objects.retain(|entity| world.get::<crate::Ground>(*entity).is_none());
        }
        let scene = if objects.is_empty() {
            Scene::default()
        } else {
            copy_entities(world, choice, objects)?
        };
        let canvases = canvases::capture(world)?;
        let lights = Setup::capture(world);
        Ok(Self {
            scene,
            canvases,
            lights,
            settings,
            view,
            lens,
            count,
        })
    }

    pub(crate) fn start(self) -> Result<OfflineRender, String> {
        let lights = self
            .lights
            .prepare(self.settings.seconds, self.view.is_some());
        let studio = Studio {
            canvases: self.canvases,
            unit: 1. / self.settings.exposure,
            ..Studio::new(self.scene, lights)?
        };
        let mut pixels = Vec::new();
        pixels
            .try_reserve_exact(self.count)
            .map_err(|e| format!("Insufficient memory for the render: {e}"))?;
        pixels.resize(self.count, Vec4::ZERO);
        let cleaner = if self.settings.denoise {
            let width = self.settings.width as usize;
            let cleaner = grain::Cleaner::new(self.count, width, self.lens.scale, self.lens.eye)?;
            Some(Box::new(cleaner))
        } else {
            None
        };
        Ok(OfflineRender {
            studio,
            settings: self.settings,
            lens: self.lens,
            tone: self.view.as_ref().map(|v| v.tone),
            bloom: self.view.map_or(0., |v| v.bloom),
            pixels,
            cleaner,
            first: 0,
            partial: 0,
        })
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn is_exr(path: &Path) -> Result<bool, String> {
        let exr = path
            .extension()
            .is_some_and(|v| v.eq_ignore_ascii_case("exr"));
        if !path.is_absolute()
            || (!exr
                && !path
                    .extension()
                    .is_some_and(|v| v.eq_ignore_ascii_case("png")))
        {
            return Err("Supply an absolute .png or .exr path".into());
        }
        Ok(exr)
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn save(
        self,
        path: &Path,
        replace: bool,
        mut progress: impl FnMut(usize, usize) -> bool,
    ) -> Result<bool, String> {
        let exr = Self::is_exr(path)?;
        let total = self.settings.height as usize;
        if !progress(0, total) {
            return Ok(false);
        }
        // Establish the complete destination contract before doing expensive work.
        let publication = publication::Batch::prepare(path, [], replace, None)?;
        let Some(bytes) = self.encode(exr, progress)? else {
            return Ok(false);
        };
        publication.write(0, |file| file.write_all(&bytes))?;
        publication.publish()?;
        Ok(true)
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn encode(
        self,
        exr: bool,
        mut progress: impl FnMut(usize, usize) -> bool,
    ) -> Result<Option<Vec<u8>>, String> {
        let total = self.settings.height as usize;
        let mut job = self.start()?;
        let work = (job.settings.width as usize)
            .saturating_mul(16)
            .saturating_mul(job.settings.samples as usize)
            .clamp(4096, 65536);
        loop {
            // Noise is taken out of the whole picture at a time.
            let traced = job.first == job.pixels.len();
            let complete = job.advance(if traced { work.max(job.first) } else { work });
            if !progress(job.rows(), total) {
                return Ok(None);
            }
            if complete {
                break;
            }
        }
        Ok(Some(if exr { job.exr()? } else { job.png()? }))
    }
}

/// A deterministic, incremental CPU path tracer for the project's active camera.
pub struct OfflineRender {
    studio: Studio,
    lens: Lens,
    settings: RenderSettings,
    tone: Option<ToneMapping>,
    bloom: f32,
    pixels: Vec<Vec4>,
    /// Takes out the grain once all paths are traced, and is gone after that.
    cleaner: Option<Box<grain::Cleaner>>,
    first: usize,
    partial: u32,
}

impl OfflineRender {
    /// Capture the current project. Edits after capture cannot alter the result.
    pub fn project(world: &mut World) -> Result<Self, String> {
        Snapshot::project(world)?.start()
    }

    /// Use the active camera with a new output size and alpha setting.
    /// The dimensions become editable project settings in the same undo step.
    pub fn with_output(
        world: &mut World,
        width: u32,
        height: u32,
        transparent: bool,
    ) -> Result<Self, String> {
        let profile = world
            .get_resource::<SceneLook>()
            .ok_or("There are no render settings")?
            .render;
        let next = pentimento_ipc::RenderProfile {
            width,
            height,
            transparent,
            ..profile
        };
        let job = Snapshot::with_profile(world, next)?.start()?;
        crate::look::set_render(world, next)?;
        Ok(job)
    }

    /// Finished lines. The last one is not while noise is still taken out.
    pub fn rows(&self) -> usize {
        let traced = self.first / self.settings.width as usize;
        if self.is_ready() {
            traced
        } else {
            traced.min(self.height() - 1)
        }
    }
    pub fn height(&self) -> usize {
        self.settings.height as usize
    }

    /// Do as much work as this many paths are. The result is true once all pixels are
    /// ready.
    /// Each path has its own random stream, independent of chunking and thread count.
    pub fn advance(&mut self, paths: usize) -> bool {
        if paths == 0 {
            return self.is_ready();
        }
        if self.first == self.pixels.len() {
            return self.clean(paths);
        }
        let s = &self.settings;
        let width = s.width as usize;
        let budget = (paths as u64).saturating_add(self.partial as u64);
        let samples = s.samples as u64;
        let complete = (budget / samples).min((self.pixels.len() - self.first) as u64) as usize;
        let remainder = (budget % samples) as u32;
        let end = (self.first + complete + usize::from(remainder != 0)).min(self.pixels.len());
        let trace = |offset: usize, output: &mut Vec4, mut guide: Option<&mut grain::Guide>| {
            let i = self.first + offset;
            let pixel = Vec2::new(
                (i % width) as f32 - s.width as f32 * 0.5,
                (i / width) as f32 - s.height as f32 * 0.5,
            );
            let start = if offset == 0 { self.partial } else { 0 };
            let stop = if offset == complete {
                remainder
            } else {
                s.samples
            };
            let stream = (i as u64).wrapping_mul(0x9e3779b97f4a7c15) ^ ((s.seed as u64) << 32);
            for n in start..stop {
                let mut random = Random(stream ^ (n as u64).wrapping_mul(0xd1b54a32d192ed03));
                let (eye, dir) = self.lens.ray(pixel, &mut random);
                let guide = guide.as_deref_mut();
                *output +=
                    self.studio
                        .trace(eye, dir, s.bounces, s.transparent, &mut random, guide);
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

    /// Take out noise, which costs about one path for each pixel that it goes through.
    fn clean(&mut self, budget: usize) -> bool {
        if let Some(cleaner) = &mut self.cleaner
            && cleaner.advance(&mut self.pixels, budget)
        {
            self.cleaner = None;
        }
        self.is_ready()
    }

    fn is_ready(&self) -> bool {
        self.first == self.pixels.len() && self.cleaner.is_none()
    }

    fn check(&self) -> Result<(), String> {
        if self.is_ready() {
            Ok(())
        } else {
            Err("The picture is still being made".into())
        }
    }

    /// Straight-alpha sRGB picture, after the camera's exposure and tone curve.
    pub fn png(&self) -> Result<Vec<u8>, String> {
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
        crate::look::png_file(&bytes, s.width, s.height)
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
                    .map(|v| f16::from_f32(v.clamp(0., 65504.)))
            })
            .collect::<Vec<_>>();
        crate::look::exr_file(&pixels, s.width, s.height)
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

#[cfg(feature = "agent")]
impl Snapshot {
    pub(crate) fn preview(world: &mut World, settings: RenderSettings) -> Result<Self, String> {
        Self::capture(world, settings, None)
    }

    pub(crate) fn height(&self) -> usize {
        self.settings.height as usize
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sky() -> World {
        let mut world = World::new();
        let mut look = SceneLook::default();
        look.render.width = 21;
        look.render.height = 19;
        look.render.samples = 3;
        look.view.bloom = 0.25;
        world.insert_resource(look);
        world.spawn((crate::MainCamera, crate::OrbitCamera::default()));
        world
    }

    #[test]
    fn frame_budget_and_edits_after_capture_do_not_change_a_picture() {
        let mut world = sky();
        let mut one = OfflineRender::project(&mut world).unwrap();
        let mut sliced = OfflineRender::project(&mut world).unwrap();
        world.resource_mut::<SceneLook>().render.transparent = true;
        assert!(!sliced.advance(0));
        assert!(sliced.png().is_err());
        assert!(one.advance(usize::MAX));
        while !sliced.advance(53) {}
        assert_eq!(sliced.rows(), sliced.height());
        assert_eq!(sliced.png().unwrap(), one.png().unwrap());
        let mut clear = OfflineRender::project(&mut world).unwrap();
        assert!(clear.advance(usize::MAX));
        assert!(clear.pixels.iter().all(|p| *p == Vec4::ZERO));
        assert_ne!(sliced.png().unwrap(), clear.png().unwrap());
        assert!(one.exr().unwrap().starts_with(&[0x76, 0x2f, 0x31, 0x01]));
    }

    /// Smoothing follows the last path in steps, whatever the steps before it were.
    #[test]
    fn a_smoothed_picture_does_not_depend_on_its_steps() {
        let mut world = sky();
        assert!(
            world.resource::<SceneLook>().render.denoise,
            "on by default"
        );
        let mut one = OfflineRender::project(&mut world).unwrap();
        let mut sliced = OfflineRender::project(&mut world).unwrap();
        assert!(one.advance(usize::MAX));
        while sliced.first < sliced.pixels.len() {
            sliced.advance(53);
        }
        assert_eq!(sliced.rows(), sliced.height() - 1, "noise is still there");
        assert!(sliced.png().is_err());
        while !sliced.advance(53) {}
        assert_eq!(one.png().unwrap(), sliced.png().unwrap());
        // Nothing but sky, which has no grain.
        world.resource_mut::<SceneLook>().render.denoise = false;
        let mut plain = OfflineRender::project(&mut world).unwrap();
        assert!(plain.advance(usize::MAX));
        assert_eq!(one.png().unwrap(), plain.png().unwrap());
    }

    /// A canvas shows its paint before the scene, and is hidden by what stands before it.
    #[test]
    fn canvases_show_their_paint_as_it_is() {
        use crate::CanvasPlane;
        let mut world = sky();
        world.init_resource::<Assets<Mesh>>();
        world.init_resource::<Assets<StandardMaterial>>();
        world.init_resource::<Assets<Image>>();
        let mut look = world.resource_mut::<SceneLook>();
        (look.render.transparent, look.render.samples) = (true, 1);
        // Red paint, half as much of it on the right side.
        let paint = Image::new(
            bevy::render::render_resource::Extent3d {
                width: 2,
                height: 1,
                depth_or_array_layers: 1,
            },
            bevy::render::render_resource::TextureDimension::D2,
            vec![255, 0, 0, 255, 188, 0, 0, 128],
            bevy::render::render_resource::TextureFormat::Rgba8UnormSrgb,
            default(),
        );
        let paint = world.resource_mut::<Assets<Image>>().add(paint);
        let mesh = world
            .resource_mut::<Assets<Mesh>>()
            .add(Rectangle::new(1., 1.));
        let material = world
            .resource_mut::<Assets<StandardMaterial>>()
            .add(StandardMaterial {
                base_color_texture: Some(paint),
                alpha_mode: AlphaMode::Premultiplied,
                unlit: true,
                ..default()
            });
        let canvas = world
            .spawn((
                CanvasPlane::new(1, 2, 1, 1., 1.),
                Mesh3d(mesh),
                MeshMaterial3d(material),
                Transform::default(),
            ))
            .id();
        let canvases = canvases::capture(&mut world).unwrap();
        let at = |x: f32, distance| {
            let ray = (Vec3::new(x, 0., 2.), Vec3::NEG_Z);
            canvases::over(&canvases, ray, distance, 10., Vec4::new(0., 4., 0., 1.))
        };
        assert!(at(-0.4, 5.).abs_diff_eq(Vec4::new(10., 0., 0., 1.), 1e-3));
        assert!(at(0.4, 5.).abs_diff_eq(Vec4::new(5.03, 1.99, 0., 1.), 0.05));
        assert_eq!(at(0.4, 1.), Vec4::new(0., 4., 0., 1.), "behind an object");
        assert_eq!(at(0.6, 5.), Vec4::new(0., 4., 0., 1.), "beside it");
        // The whole way, with alpha from the canvas alone.
        let mut picture = OfflineRender::project(&mut world).unwrap();
        assert!(picture.advance(usize::MAX));
        assert!(picture.pixels.iter().any(|p| p.w == 0.));
        assert!(
            picture
                .pixels
                .iter()
                .any(|p| p.w > 0.4 && p.x > 0. && p.y == 0.)
        );
        world.entity_mut(canvas).insert(Visibility::Hidden);
        assert!(canvases::capture(&mut world).unwrap().is_empty());
    }
}
