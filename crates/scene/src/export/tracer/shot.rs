//! A render owns a snapshot. Native callers can prepare it on a worker.
//! Browser callers can budget paths per frame and drop unfinished work.
use super::*;
use crate::look::{SceneLook, illumination::Setup};
use bevy::camera::Exposure;
use pentimento_ipc::{ToneMapping, ViewSettings};
use pentimento_renderer as render;
#[cfg(not(target_arch = "wasm32"))]
use std::{collections::BTreeMap, io::Write};

fn lens(view: Option<&ViewSettings>) -> render::View {
    let Some(view) = view else {
        return render::View::default();
    };
    use render::ToneMapping as Curve;
    render::View {
        tone: Some(match view.tone {
            ToneMapping::Neutral => Curve::Neutral,
            ToneMapping::None => Curve::None,
            ToneMapping::AgX => Curve::AgX,
            ToneMapping::Aces => Curve::Aces,
            ToneMapping::Reinhard => Curve::Reinhard,
            ToneMapping::Filmic => Curve::Filmic,
        }),
        aperture: view.depth_of_field.then_some(view.aperture),
        focus: view.focus,
        bloom: view.bloom,
        sampler: render::Sampler::Independent,
        crop: None,
        end: None,
    }
}

/// What the active camera of the project sees with these picture settings.
fn camera(
    world: &mut World,
    profile: pentimento_ipc::RenderProfile,
    seconds: f32,
) -> Result<(RenderSettings, ViewSettings), String> {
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
    Ok((settings, view))
}

/// Camera and lens for the traced view of the Render page.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn live_camera(
    world: &mut World,
    profile: pentimento_ipc::RenderProfile,
) -> Result<(RenderSettings, render::View), String> {
    camera(world, profile, 0.).map(|(settings, view)| (settings, lens(Some(&view))))
}

/// All light in the scene, with the drawings that only the camera sees.
pub(crate) struct Lighting {
    lights: Setup,
    canvases: Vec<canvases::Canvas>,
}

impl Lighting {
    pub(crate) fn capture(world: &mut World) -> Result<Self, String> {
        Ok(Self {
            lights: Setup::capture(world),
            canvases: canvases::capture(world)?,
        })
    }

    pub(crate) fn lights(&self) -> impl Iterator<Item = &crate::look::SceneLight> {
        self.lights.lights()
    }

    /// Leave out all lights but some. Objects that glow stay.
    pub(crate) fn only(&mut self, solo: &pentimento_ipc::Solo) {
        self.lights.only(solo);
    }

    /// Unlit drawings and weighted glow follow the exposure of the camera.
    pub(crate) fn prepare(
        self,
        settings: &RenderSettings,
        photometric: bool,
    ) -> crate::look::illumination::Illumination {
        let mut lights = self.lights.prepare(settings.seconds, photometric);
        lights.canvases = self.canvases;
        lights.exposure_unit = settings.exposure.recip();
        lights
    }
}

pub(crate) struct Snapshot {
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) saving: crate::render_page::Saving,
    #[cfg(not(target_arch = "wasm32"))]
    entities: Vec<Entity>,
    object_ids: Vec<Option<u64>>,
    scene: Scene,
    light: Lighting,
    settings: RenderSettings,
    view: Option<ViewSettings>,
    /// Where the camera is when the shutter closes, if it moves.
    pub(crate) end: Option<render::Stance>,
}

impl Snapshot {
    fn lens(&self) -> render::View {
        render::View {
            end: self.end,
            ..lens(self.view.as_ref())
        }
    }

    #[cfg(all(test, not(target_arch = "wasm32")))]
    pub(crate) fn job_view(&self) -> ([f32; 3], [f32; 3]) {
        (self.settings.eye, self.settings.target)
    }

    /// Without the blur of what moves.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn still(&mut self) {
        self.scene.shutter = 0.;
        self.end = None;
    }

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
        let (settings, view) = camera(world, profile, seconds)?;
        Self::capture(world, settings, Some(view))
    }

    fn capture(
        world: &mut World,
        settings: RenderSettings,
        view: Option<ViewSettings>,
    ) -> Result<Self, String> {
        settings.validate(&lens(view.as_ref()))?;
        let choice = Choice {
            selected_only: false,
            own_geometry: false,
            appearance: true,
        };
        let mut objects = shown(world);
        if settings.transparent {
            objects.retain(|entity| world.get::<crate::Ground>(*entity).is_none());
        }
        #[cfg(target_arch = "wasm32")]
        let object_ids = Vec::new();
        #[cfg(not(target_arch = "wasm32"))]
        let object_ids = objects
            .iter()
            .map(|&entity| {
                world
                    .get::<crate::project::ProjectObjectId>(entity)
                    .map(|id| id.0)
            })
            .collect();
        #[cfg(not(target_arch = "wasm32"))]
        let entities = objects.clone();
        let since = web_time::Instant::now();
        let mut scene = input::capture(world, choice, objects)?;
        scene.shutter = view.as_ref().map_or(0., |view| view.shutter);
        debug!("Copied the scene in {:?}", since.elapsed());
        Ok(Self {
            #[cfg(not(target_arch = "wasm32"))]
            saving: crate::render_page::saving(world),
            #[cfg(not(target_arch = "wasm32"))]
            entities,
            object_ids,
            scene,
            light: Lighting::capture(world)?,
            settings,
            view,
            end: None,
        })
    }

    pub(crate) fn start(self) -> Result<OfflineRender, String> {
        let view = self.lens();
        let lights = self.light.prepare(&self.settings, self.view.is_some());
        let scene = input::convert(self.scene, self.object_ids)?;
        render::OfflineRender::with_space(
            scene,
            lights,
            self.settings,
            view,
            render::ColorSpace::AcesCg,
        )
        .map(OfflineRender)
    }

    /// See [`Lighting::only`].
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn only(&mut self, solo: &pentimento_ipc::Solo) {
        self.light.only(solo);
    }

    /// The numbers that chosen objects have for the tracer. New ones get numbers here.
    /// Objects that are not in the picture are left out.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn receivers(&mut self, chosen: &[Entity]) -> Vec<(Entity, u64)> {
        let mut next = self
            .object_ids
            .iter()
            .flatten()
            .max()
            .map_or(1, |id| id + 1);
        let objects = self.entities.iter().zip(&mut self.object_ids);
        objects
            .filter(|(entity, _)| chosen.contains(entity))
            .map(|(entity, id)| {
                let id = *id.get_or_insert_with(|| {
                    next += 1;
                    next - 1
                });
                (*entity, id)
            })
            .collect()
    }

    /// Prepare the scene once for many pictures of it.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn renderer(self) -> Result<render::Renderer, String> {
        let lights = self.light.prepare(&self.settings, self.view.is_some());
        let scene = input::convert(self.scene, self.object_ids)?;
        render::Renderer::with_space(scene, lights, render::ColorSpace::AcesCg)
    }

    /// The same with a material for each object, so that [`Looks`] can change any of them.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn live(self) -> Result<render::Renderer, String> {
        let lights = self.light.prepare(&self.settings, self.view.is_some());
        let mut scene = input::convert(self.scene, self.object_ids)?;
        let own = |mesh: &render::Mesh| scene.materials[mesh.material].clone();
        let materials = scene.meshes.iter().map(own).collect();
        scene.materials = materials;
        for (i, mesh) in scene.meshes.iter_mut().enumerate() {
            mesh.material = i;
        }
        render::Renderer::with_space(scene, lights, render::ColorSpace::AcesCg)
    }

    /// The objects in the order of their materials.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn objects(&self, world: &World) -> Vec<input::Copied> {
        let object = |&entity: &Entity| input::Copied::new(world, entity);
        self.entities.iter().map(object).collect()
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
        let work = (self.settings.width as usize)
            .saturating_mul(16)
            .saturating_mul(self.settings.samples as usize)
            .clamp(4096, 65536);
        let pixels = (self.settings.width as usize).saturating_mul(total);
        let mut job = if self.saving.device == RenderDevice::Gpu {
            let (job, fixed) = (self.job(RenderDevice::Gpu), self.saving.fixed);
            let mut renderer = self.renderer()?;
            match renderer.gpu_progressive(&job) {
                Ok(picture) => return encode_on_gpu(picture, exr, &job.settings, progress),
                Err(message) if fixed => return Err(message),
                Err(message) => info!("The processor traces this picture. {message}"),
            }
            OfflineRender(renderer.offline(job.settings, job.view)?)
        } else {
            self.start()?
        };
        loop {
            // Noise is taken out of the whole picture at a time.
            let complete = job.advance(if job.traced() { work.max(pixels) } else { work });
            if !progress(job.rows(), total) {
                return Ok(None);
            }
            if complete {
                break;
            }
        }
        Ok(Some(if exr { job.exr()? } else { job.png()? }))
    }

    /// Trace a frame of an animation, whose noise is taken out together with that of others.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn add_to(
        self,
        steady: &mut render::Steady,
        mut progress: impl FnMut(usize, usize) -> bool,
    ) -> Result<bool, String> {
        let (gpu, cpu) = (self.job(RenderDevice::Gpu), self.job(RenderDevice::Cpu));
        let saving = self.saving;
        let mut renderer = self.renderer()?;
        if saving.device == RenderDevice::Gpu {
            match steady.trace(&mut renderer, &gpu, &mut progress) {
                Err(message) if !saving.fixed => {
                    info!("The processor traces this picture. {message}");
                }
                done => return done,
            }
        }
        steady.trace(&mut renderer, &cpu, progress)
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn job(&self, device: RenderDevice) -> render::Job {
        render::Job {
            settings: self.settings.clone(),
            view: self.lens(),
            device,
            ..Default::default()
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn encode_on_gpu(
    mut picture: render::GpuProgressive,
    exr: bool,
    settings: &RenderSettings,
    mut progress: impl FnMut(usize, usize) -> bool,
) -> Result<Option<Vec<u8>>, String> {
    let total = settings.height as usize;
    let row = u64::from(settings.width) * u64::from(settings.samples);
    loop {
        let now = picture.step()?;
        // The filter at the end belongs to the last row.
        let rows = ((now.paths / row) as usize).min(total - usize::from(!now.complete));
        if !progress(rows, total) {
            return Ok(None);
        }
        if now.complete {
            break;
        }
    }
    let Some(frame) = picture.finish(|_, _| true)? else {
        return Ok(None);
    };
    let format = match exr {
        true => render::OutputFormat::Exr,
        false => render::OutputFormat::Png,
    };
    frame.encode(format).map(Some)
}

/// A deterministic, incremental CPU path tracer for the project's active camera.
pub struct OfflineRender(render::OfflineRender);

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

    #[cfg(not(target_arch = "wasm32"))]
    fn traced(&self) -> bool {
        self.0.traced()
    }

    pub fn rows(&self) -> usize {
        self.0.rows()
    }
    pub fn height(&self) -> usize {
        self.0.height()
    }
    pub fn advance(&mut self, paths: usize) -> bool {
        self.0.advance(paths)
    }
    pub fn png(&self) -> Result<Vec<u8>, String> {
        self.0.png()
    }
    pub fn exr(&self) -> Result<Vec<u8>, String> {
        self.0.exr()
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

#[cfg(not(target_arch = "wasm32"))]
/// Per-shot overrides. Unspecified camera and quality values come from the
/// project. These settings and material assignments never edit the source.
pub struct RenderOptions {
    pub device: RenderDevice,
    /// Integrator gamut. Linear Rec.709 or ACEScg.
    pub working_space: render::ColorSpace,
    /// Linear EXR gamut, independent of the display curve.
    pub output_space: render::ColorSpace,
    /// Override the project's PNG tone mapping.
    pub tone: Option<render::ToneMapping>,
    /// Exposure compensation in stops for PNG output.
    pub exposure_stops: f32,
    pub size: Option<[u32; 2]>,
    pub samples: Option<u32>,
    pub bounces: Option<u32>,
    pub seed: Option<u32>,
    pub transparent: Option<bool>,
    /// Time for selected animation clips, light patterns and material graphs.
    pub seconds: f32,
    /// Project object ID to clip name. Other objects retain their saved poses.
    pub clips: BTreeMap<u64, String>,
    /// Stop a pixel once each channel's estimated standard error is below this fraction of
    /// its mean (floor 0.01 in linear RGBA). The smaller it is, the later is the first look.
    pub noise_threshold: Option<f32>,
    /// Add compositing and diagnostic channels to an EXR.
    pub passes: bool,
    /// Filter beauty in linear light. The EXR first and indirect passes
    /// always reconstruct the original unfiltered radiance.
    pub denoise: bool,
    /// Project object ID to compiled surface. Missing or hidden targets fail.
    pub materials: BTreeMap<u64, MaterialX>,
}

#[cfg(not(target_arch = "wasm32"))]
impl Default for RenderOptions {
    fn default() -> Self {
        Self {
            device: RenderDevice::Cpu,
            working_space: render::ColorSpace::AcesCg,
            output_space: render::ColorSpace::Rec709,
            tone: None,
            exposure_stops: 0.,
            size: None,
            samples: None,
            bounces: None,
            seed: None,
            transparent: None,
            seconds: 0.,
            clips: BTreeMap::new(),
            noise_threshold: None,
            passes: false,
            denoise: false,
            materials: BTreeMap::new(),
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl RenderOptions {
    /// Render a saved project with the active camera. Requires a new absolute
    /// .png or .exr destination. Return false from progress to cancel between
    /// batches. Cancellation returns Ok(None) without publishing a picture.
    pub fn render_file(
        &self,
        project: &Path,
        destination: &Path,
        progress: impl FnMut(usize, usize) -> bool,
    ) -> Result<Option<RenderReport>, String> {
        let exr = Snapshot::is_exr(destination)?;
        if self.passes && !exr {
            return Err("Render passes require an EXR destination".into());
        }
        if self.noise_threshold.is_some_and(|t| !(t > 0. && t <= 1.)) {
            return Err("Noise threshold must be greater than zero and at most one".into());
        }
        let publication = publication::Batch::prepare(destination, [], false, None)?;
        if !exr && self.output_space != render::ColorSpace::Rec709 {
            return Err("PNG uses sRGB. Choose EXR for a different output space".into());
        }
        let (mut renderer, job) = self.prepare_file(project)?;
        let Some(frame) = renderer.render(&job, progress)? else {
            return Ok(None);
        };
        let bytes = frame.encode(if exr {
            render::OutputFormat::Exr
        } else {
            render::OutputFormat::Png
        })?;
        publication.write(0, |file| file.write_all(&bytes))?;
        publication.publish()?;
        Ok(Some(frame.report))
    }

    /// Prepare a fixed-time project once for a batch of camera and sampling jobs.
    pub fn prepare_file(&self, project: &Path) -> Result<(render::Renderer, render::Job), String> {
        let mut world = crate::project::output::from_file(project, &self.clips, self.seconds)?;
        let mut profile = world.resource::<SceneLook>().render;
        if let Some([width, height]) = self.size {
            profile.width = width;
            profile.height = height;
        }
        profile.samples = self.samples.unwrap_or(profile.samples);
        profile.bounces = self.bounces.unwrap_or(profile.bounces);
        profile.seed = self.seed.unwrap_or(profile.seed);
        profile.transparent = self.transparent.unwrap_or(profile.transparent);
        profile.validate()?;
        let snapshot = Snapshot::with_profile_at(&mut world, profile, self.seconds)?;
        drop(world);
        let mut view = snapshot.lens();
        if let Some(tone) = self.tone {
            view.tone = Some(tone);
        }
        let mut settings = snapshot.settings;
        settings.exposure *= self.exposure_stops.exp2();
        settings.validate(&view)?;
        let lights = snapshot.light.prepare(&settings, true);
        let ids = snapshot.object_ids;
        if let Some(id) = self.materials.keys().find(|id| !ids.contains(&Some(**id))) {
            return Err(format!("No visible renderable object with project ID {id}"));
        }
        let scene = input::convert(snapshot.scene, ids)?;
        let mut renderer = render::Renderer::with_space(scene, lights, self.working_space)?;
        if !self.materials.is_empty() {
            renderer.set_materials(self.materials.clone())?;
        }
        Ok((
            renderer,
            render::Job {
                settings,
                view,
                device: self.device,
                noise_threshold: self.noise_threshold,
                passes: self.passes,
                denoise: self.denoise,
                output_space: self.output_space,
            },
        ))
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
    fn sample_count_must_keep_opaque_alpha_exact() {
        let mut world = sky();
        world.resource_mut::<SceneLook>().render.samples = (1 << 24) + 1;
        assert!(OfflineRender::project(&mut world).is_err());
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
        assert!(clear.0.sums().iter().all(|p| *p == Vec4::ZERO));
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
        assert!(!sliced.advance(21 * 19 * 3));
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

    /// What the processor takes over from the graphics card becomes the usual picture.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn a_renderer_goes_on_as_a_single_picture() {
        let mut world = sky();
        let mut usual = OfflineRender::project(&mut world).unwrap();
        let shot = Snapshot::project(&mut world).unwrap();
        let job = shot.job(RenderDevice::Cpu);
        let renderer = shot.renderer().unwrap();
        let mut other = renderer.offline(job.settings, job.view).unwrap();
        assert!(usual.advance(usize::MAX) && other.advance(usize::MAX));
        assert_eq!(usual.png().unwrap(), other.png().unwrap());
    }

    /// Two objects with one material, of which one gets another, and one that is brushed.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn changed_materials_look_like_another_copy() {
        use super::super::Looks;
        let mut world = sky();
        world.init_resource::<Assets<Mesh>>();
        world.init_resource::<Assets<StandardMaterial>>();
        world.init_resource::<Assets<Image>>();
        let mesh = world
            .resource_mut::<Assets<Mesh>>()
            .add(Cuboid::from_length(0.6));
        let mut materials = world.resource_mut::<Assets<StandardMaterial>>();
        let [shared, own] = [Color::WHITE, Color::srgb(0.8, 0.2, 0.1)].map(|c| materials.add(c));
        let objects = [(-0.7, &shared), (0., &shared), (0.7, &own)].map(|(x, material)| {
            world
                .spawn((
                    #[cfg(feature = "selection")]
                    crate::Selectable { id: "cube".into() },
                    Mesh3d(mesh.clone()),
                    MeshMaterial3d(material.clone()),
                    Transform::from_xyz(x, 0., 0.),
                ))
                .id()
        });
        let shot = Snapshot::project(&mut world).unwrap();
        let (job, copied) = (shot.job(RenderDevice::Cpu), shot.objects(&world));
        assert!(copied.iter().all(|c| objects.contains(&c.entity)));
        assert_eq!(copied.len(), objects.len());
        let mut renderer = shot.live().unwrap();
        let show = |r: &mut render::Renderer| {
            let frame = r.render(&job, |_, _| true).unwrap().unwrap();
            frame.pixels().collect::<Vec<_>>()
        };
        let before = show(&mut renderer);

        let mut materials = world.resource_mut::<Assets<StandardMaterial>>();
        let mut look = materials.get_mut(&shared).unwrap();
        (look.base_color, look.perceptual_roughness) = (Color::srgb(0.1, 0.6, 0.3), 0.2);
        drop(look);
        world.entity_mut(objects[2]).insert(crate::waves::Waves {
            film: 400.,
            ..default()
        });
        let looks = Looks::of(&world, &copied, &default()).unwrap();
        let looks = looks.over(renderer.looks());
        renderer.set_looks(looks).unwrap();
        let after = show(&mut renderer);
        let mut fresh = Snapshot::project(&mut world).unwrap().live().unwrap();
        assert!(after != before && after == show(&mut fresh));
        world.entity_mut(objects[2]).insert(crate::waves::Waves {
            smoke: Some(default()),
            ..default()
        });
        assert!(
            Looks::of(&world, &copied, &default()).is_none(),
            "smoke has another shape"
        );
        // Hair has a material of its own, which follows that of its object.
        world.entity_mut(objects[2]).insert(crate::waves::Waves {
            hair: Some(pentimento_ipc::Hair {
                count: 300,
                thickness: 20.,
                ..default()
            }),
            ..default()
        });
        assert!(Looks::of(&world, &copied, &default()).is_none());
        let shot = Snapshot::project(&mut world).unwrap();
        let copied = shot.objects(&world);
        let mut renderer = shot.live().unwrap();
        let before = show(&mut renderer);
        let mut materials = world.resource_mut::<Assets<StandardMaterial>>();
        materials.get_mut(&shared).unwrap().base_color = Color::srgb(0.9, 0.1, 0.2);
        let looks = Looks::of(&world, &copied, &default()).unwrap();
        let looks = looks.over(renderer.looks());
        assert_eq!(looks.len(), copied.len() + 1);
        renderer.set_looks(looks).unwrap();
        let after = show(&mut renderer);
        let mut fresh = Snapshot::project(&mut world).unwrap().live().unwrap();
        assert!(after != before && after == show(&mut fresh));
        world.entity_mut(objects[2]).remove::<crate::waves::Waves>();
        world.despawn(objects[0]);
        assert!(Looks::of(&world, &copied, &default()).is_none());
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    #[ignore = "requires a hardware compute adapter"]
    fn a_picture_saved_by_the_graphics_card_is_the_same() {
        let mut world = sky();
        let encode = |world: &mut World, device, exr| {
            let mut shot = Snapshot::project(world).unwrap();
            assert_eq!(shot.saving.device, RenderDevice::Cpu, "without the page");
            shot.saving.device = device;
            let (height, mut last) = (shot.settings.height as usize, 0);
            let bytes = shot.encode(exr, |rows, total| {
                assert!(rows >= last && total == height);
                last = rows;
                true
            });
            assert_eq!(last, height);
            bytes.unwrap().unwrap()
        };
        let pixels = |bytes: &[u8]| image::load_from_memory(bytes).unwrap().to_rgba32f();
        for exr in [false, true] {
            let slow = pixels(&encode(&mut world, RenderDevice::Cpu, exr));
            let fast = pixels(&encode(&mut world, RenderDevice::Gpu, exr));
            assert_eq!(slow.dimensions(), fast.dimensions());
            for (a, b) in slow.iter().zip(fast.iter()) {
                assert!((a - b).abs() < 0.02 * a.abs().max(0.5), "{a} {b}");
            }
        }
        let mut shot = Snapshot::project(&mut world).unwrap();
        shot.saving.device = RenderDevice::Gpu;
        assert!(shot.encode(false, |_, _| false).unwrap().is_none());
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
        assert!(picture.0.sums().iter().any(|p| p.w == 0.));
        assert!(
            picture
                .0
                .sums()
                .iter()
                .any(|p| p.w > 0.4 && p.x > 0. && p.y.abs() < p.x * 1e-5)
        );
        world.entity_mut(canvas).insert(Visibility::Hidden);
        assert!(canvases::capture(&mut world).unwrap().is_empty());
    }
}
