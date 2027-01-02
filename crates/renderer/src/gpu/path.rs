//! The whole path tracer on the GPU. It follows the same steps as [crate::LightPath] with
//! random numbers of its own, so pictures agree within their noise but not bit by bit.
//!
//! The scene stays on the device. Every dispatch adds samples to some rows of a picture,
//! as many as take a small part of a second, so the desktop stays responsive and a picture
//! can be given up at any time.
use super::*;
use crate::materialx::card::Writer;
use crate::{Job, table};
use glam::{Mat3, Vec2, Vec4};
use rayon::prelude::*;
use std::f32::consts::PI;
use std::ops::Range;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Instant;

mod clean;
mod images;
mod lights;
mod record;
mod scene;

use images::{Image, Pages};
pub(crate) use record::{HEAD, Records};

/// How long a dispatch should take.
const STEP: Duration = Duration::from_millis(50);
/// Rows of a workgroup.
const GROUP: u32 = 8;
/// Samples of a small picture in one dispatch.
const MOST_SAMPLES: u32 = 16;
/// Every pixel gets this many samples one by one. Later ones come together, because threads
/// that begin another path keep their group busy.
const SINGLE: u32 = 4;
const TOGETHER: u32 = 4;
/// Light on the screen that is too little to always be followed.
const GLIMPSE: f32 = 0.01;
/// Paths of the first dispatch, when nothing is known about their cost.
const FIRST: u64 = 1 << 15;
/// Pages of textures. One more holds the pictures of the light.
const PAGES: usize = 3;

const GUIDES: u32 = 1;
const PASSES: u32 = 2;
const VARIANCE: u32 = 4;
const GUIDE_PLANES: usize = 5;
/// One more where fog is in the scene.
const MOST_GUIDES: usize = GUIDE_PLANES + 1;
const PASS_PLANES: usize = 4;

fn reserve<T>(count: usize) -> Result<Vec<T>, String> {
    let bytes = count as u64 * size_of::<T>() as u64;
    painting::memory::room_for(bytes).map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    out.try_reserve_exact(count).map_err(|e| e.to_string())?;
    Ok(out)
}

/// The layout of `View` in path.wgsl.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct View {
    eye: [f32; 3],
    scale: f32,
    forward: [f32; 3],
    aperture: f32,
    right: [f32; 3],
    focus: f32,
    up: [f32; 3],
    unit: f32,
    to_working: [[f32; 4]; 3],
    sky_turn: [[f32; 4]; 3],
    background: [f32; 4],
    haze: [f32; 4],
    haze_color: [f32; 4],
    corner: [f32; 2],
    sky_tint: f32,
    sky_blur: f32,
    exposure_unit: f32,
    emitter_area: f32,
    emitter_count: u32,
    lamp_count: u32,
    sky_image: u32,
    haze_kind: u32,
    canvas_count: u32,
    transparent: u32,
    width: u32,
    height: u32,
    frame_width: u32,
    first_pixel: u32,
    seed: u32,
    bounces: u32,
    planes: u32,
    sky_active: u32,
    row: u32,
    rows: u32,
    sample: u32,
    samples: u32,
    glimpse: f32,
    band: u32,
    record: u32,
    fog: u32,
    output: [[f32; 4]; 3],
    patience: f32,
    least: f32,
    travels: u32,
    planned: u32,
    end_eye: [f32; 3],
    end_scale: f32,
    target: [f32; 3],
    end_aperture: f32,
    end_target: [f32; 3],
    end_focus: f32,
}

fn columns(m: Mat3) -> [[f32; 4]; 3] {
    [m.x_axis, m.y_axis, m.z_axis].map(|v| v.extend(0.).to_array())
}

/// The device, which pictures keep alive without the scene.
#[derive(Clone)]
struct Gpu {
    name: String,
    device: Device,
    queue: Queue,
}

impl Gpu {
    fn open() -> Result<Self, String> {
        let adapter = adapter()?;
        let limits = adapter.limits();
        if limits.max_storage_buffers_per_shader_stage < 16
            || limits.max_bindings_per_bind_group < 13
        {
            return Err("This GPU cannot reach enough buffers at a time. Choose the CPU.".into());
        }
        let (device, queue) = block_on(adapter.request_device(&DeviceDescriptor {
            required_limits: limits,
            ..Default::default()
        }))
        .map_err(|e| format!("Cannot start the GPU: {e}"))?;
        Ok(Self {
            name: adapter.get_info().name,
            device,
            queue,
        })
    }

    fn buffer(&self, label: &str, size: u64, usage: BufferUsages) -> Result<Buffer, String> {
        let limits = self.device.limits();
        let most = limits
            .max_storage_buffer_binding_size
            .min(limits.max_buffer_size);
        if size > most {
            return Err(format!(
                "{label}: {} MB are more than this GPU takes at once. Choose the CPU.",
                size >> 20
            ));
        }
        checked(&self.device, || {
            Ok(self.device.create_buffer(&BufferDescriptor {
                label: Some(label),
                size: size.max(16),
                usage,
                mapped_at_creation: false,
            }))
        })
        .map_err(|e| format!("The memory of the GPU is not enough for the scene ({label}): {e}"))
    }

    /// A buffer that the shader reads. An empty one gets room for one element.
    fn storage<T: Pod>(&self, label: &str, data: &[T]) -> Result<Buffer, String> {
        /// Data waits in memory of the driver until it is sent.
        const PART: usize = 64 << 20;
        let bytes: &[u8] = bytemuck::cast_slice(data);
        let size = bytes.len().max(size_of::<T>()) as u64;
        let usage = BufferUsages::STORAGE | BufferUsages::COPY_DST;
        let buffer = self.buffer(label, size, usage)?;
        for (i, part) in bytes.chunks(PART).enumerate() {
            checked(&self.device, || {
                self.queue.write_buffer(&buffer, (i * PART) as u64, part);
                if bytes.len() > PART {
                    self.wait(self.queue.submit([]))?;
                }
                Ok(())
            })?;
        }
        Ok(buffer)
    }

    fn wait(&self, submission: SubmissionIndex) -> Result<(), String> {
        self.device
            .poll(PollType::Wait {
                submission_index: Some(submission),
                timeout: Some(Duration::from_secs(20)),
            })
            .map(|_| ())
            .map_err(|e| format!("The GPU stopped: {e}"))
    }

    /// Give back the memory of what was dropped. The device keeps it until it is asked.
    fn settle(&self) -> Result<(), String> {
        self.wait(self.queue.submit([]))
    }

    /// The numbers of graphs, if there are any.
    fn numbers(&self, values: &[Vec4]) -> Result<Option<Buffer>, String> {
        if values.is_empty() {
            return Ok(None);
        }
        let usage = BufferUsages::UNIFORM | BufferUsages::COPY_DST;
        let values: Vec<_> = values.iter().map(Vec4::to_array).collect();
        let bytes = bytemuck::cast_slice(&values);
        let buffer = self.buffer("Numbers of graphs", bytes.len() as u64, usage)?;
        self.queue.write_buffer(&buffer, 0, bytes);
        Ok(Some(buffer))
    }

    /// Copy parts of buffers to the host, each from a place on and with a size.
    fn read(&self, parts: &[(&Buffer, u64, u64)]) -> Result<Vec<Vec<[f32; 4]>>, String> {
        checked(&self.device, || {
            let copies: Vec<_> = parts
                .iter()
                .map(|(.., size)| {
                    self.device.create_buffer(&BufferDescriptor {
                        label: Some("Picture on its way back"),
                        size: *size,
                        usage: BufferUsages::COPY_DST | BufferUsages::MAP_READ,
                        mapped_at_creation: false,
                    })
                })
                .collect();
            let mut encoder = self
                .device
                .create_command_encoder(&CommandEncoderDescriptor::default());
            for ((from, at, size), to) in parts.iter().zip(&copies) {
                encoder.copy_buffer_to_buffer(from, *at, to, 0, *size);
            }
            let submission = self.queue.submit([encoder.finish()]);
            let (send, receive) = std::sync::mpsc::channel();
            for copy in &copies {
                let send = send.clone();
                copy.slice(..).map_async(MapMode::Read, move |status| {
                    // The receiver may have left after a timeout.
                    let _ = send.send(status);
                });
            }
            self.wait(submission)?;
            let mut out = Vec::with_capacity(parts.len());
            for _ in &copies {
                // Another thread that waits for the card may still be about to tell.
                receive
                    .recv_timeout(Duration::from_secs(20))
                    .map_err(|e| format!("The GPU returned no picture: {e}"))?
                    .map_err(|e| format!("Cannot read the picture back: {e}"))?;
            }
            for copy in &copies {
                let data = copy
                    .slice(..)
                    .get_mapped_range()
                    .map_err(|e| e.to_string())?;
                let mut values = reserve(data.len() / 16)?;
                values
                    .extend_from_slice(bytemuck::try_cast_slice(&data).map_err(|e| e.to_string())?);
                out.push(values);
            }
            Ok(out)
        })
    }
}

/// What does not change with the light.
struct Solid {
    extras: Extras,
    /// Whether any object moves while the shutter is open.
    moves: bool,
    /// Whether objects share shapes.
    copies: bool,
    /// Whether any object is hair.
    strands: bool,
    /// Where the attributes tell about fog.
    fog: u32,
    nodes: Buffer,
    triangles: Buffer,
    attributes: Buffer,
    objects: Buffer,
    looks: Buffer,
    emitters: Buffer,
    emitter_count: u32,
    emitter_area: f32,
    images: Vec<Image>,
    pages: Vec<Buffer>,
    /// The numbers of the graphs, behind the pages.
    constants: Option<Buffer>,
}

impl Solid {
    fn new(gpu: &Gpu, studio: &Studio) -> Result<Self, String> {
        let mut tree = scene::Tree::pack(studio)?;
        let (emitters, emitter_area) = tree.emitters(studio)?;
        let emitter_count = emitters.len() as u32;
        let emitters = gpu.storage("Glowing triangles", &emitters)?;
        // Free each copy on the host before the next one is made.
        let nodes = gpu.storage("Nodes", &std::mem::take(&mut tree.nodes))?;
        let triangles = gpu.storage("Triangles", &std::mem::take(&mut tree.triangles))?;
        let mut pages = Pages::new(0, PAGES, &gpu.device.limits());
        scene::textures(studio, &mut pages)?;
        let mut writer = Writer::new(studio.working_space, pages.images.len());
        let numbers = studio
            .objects
            .iter()
            .map(|o| {
                let graph = o.materialx.as_ref().filter(|g| !g.volume_only());
                graph.map(|g| writer.add(g)).transpose()
            })
            .collect::<Result<Vec<_>, _>>()?;
        let mut graphs = String::new();
        let mut constants = None;
        if numbers.iter().any(Option::is_some) {
            let written = writer.finish();
            graphs = written.text;
            constants = gpu.numbers(&written.numbers)?;
            scene::graph_pictures(studio, &written.pictures, &mut pages)?;
        }
        let fog = if studio.volumes.active() {
            studio.volumes.packed(studio.lights.unit())?
        } else {
            Vec::new()
        };
        let extras = Extras {
            graphs,
            fog: !fog.is_empty(),
        };
        let attributes = scene::attributes(studio, &mut tree.objects, &numbers, &fog)?;
        let fog = (attributes.len() - fog.len()) as u32;
        let attributes = gpu.storage("Vertices", &attributes)?;
        let (pages, images) = pages.upload(gpu)?;
        Ok(Self {
            extras,
            moves: studio.moves(),
            copies: studio.objects.iter().any(|o| o.surface.place().is_some()),
            strands: studio.objects.iter().any(|o| o.surface.strands().is_some()),
            fog,
            nodes,
            triangles,
            attributes,
            objects: gpu.storage("Objects", &tree.objects)?,
            looks: gpu.storage("Materials", &scene::looks(studio))?,
            emitters,
            emitter_count,
            emitter_area,
            images,
            pages,
            constants,
        })
    }
}

struct Lit {
    lamps: Buffer,
    canvases: Buffer,
    tables: Buffer,
    images: Buffer,
    pages: Vec<Buffer>,
    /// Filled in as far as the light goes.
    view: View,
}

impl Lit {
    fn new(gpu: &Gpu, solid: &Solid, studio: &Studio) -> Result<Self, String> {
        let table = studio.lights.table()?;
        let mut page = Pages::new(PAGES as u32, 1, &gpu.device.limits());
        let known = solid.images.len() as u32;
        let packed = lights::pack(&table, &studio.environment, known, &mut page)?;
        let (page, images) = page.upload(gpu)?;
        let around = &table.surroundings;
        let mut view = View {
            unit: table.unit,
            exposure_unit: table.exposure_unit,
            to_working: columns(studio.working_space.from_rec709()),
            sky_turn: columns(around.turn),
            sky_tint: around.tint,
            sky_blur: around.blur,
            sky_image: packed.sky_image,
            sky_active: packed.sky_active.into(),
            lamp_count: packed.lamps.len() as u32,
            canvas_count: table.canvases.len() as u32,
            emitter_count: solid.emitter_count,
            emitter_area: solid.emitter_area,
            fog: solid.fog,
            ..View::zeroed()
        };
        if let Some(color) = around.background {
            view.background = color.extend(1.).to_array();
        }
        if let Some(haze) = table.haze {
            view.haze_kind = 1 + u32::from(haze.own);
            view.haze = haze.extinction.extend(haze.scattering).to_array();
            view.haze_color = haze.color.extend(haze.start).to_array();
        }
        let all = [solid.images.as_slice(), &images].concat();
        let pages: Vec<_> = solid.pages.iter().chain(&page).cloned().collect();
        Ok(Self {
            lamps: gpu.storage("Lamps", &packed.lamps)?,
            canvases: gpu.storage("Canvases", &packed.canvases)?,
            tables: gpu.storage("Tables", &packed.tables)?,
            images: gpu.storage("Pictures", &all)?,
            pages,
            view,
        })
    }
}

/// Bind these buffers in their order.
fn group(
    gpu: &Gpu,
    pipeline: &ComputePipeline,
    index: u32,
    buffers: &[&Buffer],
) -> Result<BindGroup, String> {
    let entries: Vec<_> = buffers
        .iter()
        .enumerate()
        .map(|(i, buffer)| binding(i as u32, buffer))
        .collect();
    checked(&gpu.device, || {
        Ok(gpu.device.create_bind_group(&BindGroupDescriptor {
            label: Some("Path tracer"),
            layout: &pipeline.get_bind_group_layout(index),
            entries: &entries,
        }))
    })
}

fn compile(gpu: &Gpu, source: &str, entry: &str, way: Way) -> Result<ComputePipeline, String> {
    checked(&gpu.device, || {
        let module = gpu.device.create_shader_module(ShaderModuleDescriptor {
            label: Some("Path tracer"),
            source: ShaderSource::Wgsl(source.into()),
        });
        Ok(gpu
            .device
            .create_compute_pipeline(&ComputePipelineDescriptor {
                label: Some("Path tracer"),
                layout: None,
                module: &module,
                entry_point: Some(entry),
                compilation_options: PipelineCompilationOptions {
                    constants: &[
                        ("HALTON", f64::from(way.halton)),
                        ("MOTION", f64::from(way.motion)),
                        ("COPIES", f64::from(way.copies)),
                        ("STRANDS", f64::from(way.strands)),
                    ],
                    ..Default::default()
                },
                cache: None,
            }))
    })
}

/// What the scenes of a shader have beyond the usual.
#[derive(Clone, Default, PartialEq)]
struct Extras {
    /// The functions of their graphs, or nothing.
    graphs: String,
    fog: bool,
}

impl Extras {
    /// The whole shader, which keeps the light of each source apart for the Light Mixer.
    fn shader(&self, record: bool) -> String {
        macro_rules! part {
            ($name:literal) => {
                include_str!(concat!("path/", $name, ".wgsl"))
            };
        }
        [
            part!("scene"),
            part!("random"),
            part!("hair"),
            part!("bsdf"),
            part!("below"),
            part!("lights"),
            if record {
                part!("record")
            } else {
                part!("record_none")
            },
            if self.fog {
                part!("fog")
            } else {
                part!("fog_none")
            },
            part!("path"),
            if self.graphs.is_empty() {
                part!("graph_none")
            } else {
                part!("graph")
            },
            &self.graphs,
        ]
        .concat()
    }
}

/// How pictures are traced, each way with a compiled shader of its own.
#[derive(Clone, Copy, Default, PartialEq)]
struct Way {
    /// Keep the light of each source apart.
    record: bool,
    /// Take Halton's numbers.
    halton: bool,
    /// Something moves while the shutter is open.
    motion: bool,
    /// Objects share shapes.
    copies: bool,
    /// There is hair.
    strands: bool,
}

type Variant = (Way, ComputePipeline);

/// The device with the compiled shader. Drivers take seconds to compile it, so every scene
/// uses the same one.
#[derive(Clone)]
struct Engine {
    gpu: Gpu,
    cleaner: ComputePipeline,
    /// Compiled for the first picture that needs them.
    pipelines: Arc<Mutex<Vec<Variant>>>,
    extras: Arc<Extras>,
    lost: Arc<AtomicBool>,
}

impl Engine {
    fn get() -> Result<Self, String> {
        static KEPT: Mutex<Option<Engine>> = Mutex::new(None);
        // Others wait until it is there instead of compiling another one.
        let mut kept = KEPT.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(engine) = &*kept
            && !engine.lost.load(Ordering::Relaxed)
        {
            return Ok(engine.clone());
        }
        *kept = None;
        let engine = Self::new()?;
        *kept = Some(engine.clone());
        Ok(engine)
    }

    fn new() -> Result<Self, String> {
        let gpu = Gpu::open()?;
        let lost = Arc::new(AtomicBool::new(false));
        let flag = lost.clone();
        gpu.device
            .set_device_lost_callback(move |_, _| flag.store(true, Ordering::Relaxed));
        let cleaner = checked(&gpu.device, || Ok(clean::pipeline(&gpu.device)))?;
        let engine = Self {
            gpu,
            cleaner,
            pipelines: Arc::default(),
            extras: Arc::default(),
            lost,
        };
        engine.pipeline(Way::default())?;
        Ok(engine)
    }

    fn pipeline(&self, way: Way) -> Result<ComputePipeline, String> {
        let mut ready = self
            .pipelines
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some((_, pipeline)) = ready.iter().find(|(known, _)| *known == way) {
            return Ok(pipeline.clone());
        }
        let limits = self.gpu.device.limits();
        if way.record
            && (limits.max_storage_buffers_per_shader_stage < 18
                || limits.max_bindings_per_bind_group < 15)
        {
            return Err("This GPU cannot keep the lights apart. Choose the CPU.".into());
        }
        let pipeline = compile(&self.gpu, &self.extras.shader(way.record), "main", way)?;
        ready.push((way, pipeline.clone()));
        Ok(pipeline)
    }

    /// The same for a scene with graphs or fog. The last few are kept, because a scene is
    /// often loaded again with the same materials, or with a part switched off and on.
    fn with(&self, extras: &Extras) -> Result<Self, String> {
        static KEPT: Mutex<Vec<Engine>> = Mutex::new(Vec::new());
        if *extras == Extras::default() {
            return Ok(self.clone());
        }
        let mut kept = KEPT.lock().unwrap_or_else(PoisonError::into_inner);
        kept.retain(|engine| engine.gpu.device == self.gpu.device);
        let known = kept.iter().position(|engine| *engine.extras == *extras);
        let engine = match known {
            Some(i) => kept.remove(i),
            None => Self {
                pipelines: Arc::default(),
                extras: extras.clone().into(),
                ..self.clone()
            },
        };
        if kept.len() == 4 {
            kept.remove(0);
        }
        kept.push(engine.clone());
        Ok(engine)
    }
}

/// Compile what the GPU needs for any scene, which takes some seconds the first time. Call
/// it from a thread of its own before the first picture, so that one starts sooner.
pub fn prepare_gpu() -> Result<(), String> {
    Engine::get().map(|_| ())
}

/// A scene on the device.
pub(crate) struct Tracer {
    engine: Engine,
    solid: Solid,
    lit: Option<Lit>,
}

impl Tracer {
    pub fn new(studio: &Studio) -> Result<Self, String> {
        let engine = Engine::get()?;
        // Two copies of a large scene may not fit.
        engine.gpu.settle()?;
        let solid = Solid::new(&engine.gpu, studio)?;
        Ok(Self {
            engine: engine.with(&solid.extras)?,
            solid,
            lit: None,
        })
    }

    /// The materials of the scene have other values. What they let pass stayed the same.
    pub fn set_looks(&mut self, studio: &Studio) -> Result<(), String> {
        let gpu = &self.engine.gpu;
        self.solid.looks = gpu.storage("Materials", &scene::looks(studio))?;
        Ok(())
    }

    /// The light of the scene changed.
    pub fn forget_lights(&mut self) {
        self.lit = None;
    }

    /// Begin a picture. [Run::record] keeps this many parts of its light apart, if any.
    /// With room for a plan if it is `planned`. See [Run::follow].
    pub fn start(
        &mut self,
        studio: &Studio,
        job: &Job,
        camera: Camera,
        parts: Option<usize>,
        planned: bool,
    ) -> Result<Run, String> {
        if self.lit.is_none() {
            self.lit = Some(Lit::new(&self.engine.gpu, &self.solid, studio)?);
        }
        let lit = self.lit.as_ref().ok_or("The light is missing")?;
        let s = &job.settings;
        let output = (studio.working_space != job.output_space)
            .then(|| studio.working_space.transform_to(job.output_space));
        let mut planes = 0;
        let mut count = 0;
        if s.denoise && !job.denoise {
            (planes, count) = (GUIDES, GUIDE_PLANES + usize::from(studio.volumes.active()));
        }
        // Pixels tell their error and how often they were traced by their passes.
        let adaptive = job.noise_threshold.is_some();
        if job.passes || job.denoise || adaptive {
            (planes, count) = (planes | PASSES, count + PASS_PLANES);
            if job.passes && output.is_some() {
                (planes, count) = (planes | VARIANCE, count + 1);
            }
        }
        let [x, y] = camera.at;
        let record = parts.map_or(0, |count| HEAD + 3 * count);
        let mut view = View {
            record: record as u32,
            eye: camera.eye.to_array(),
            forward: camera.forward.to_array(),
            right: camera.right.to_array(),
            up: camera.up.to_array(),
            scale: camera.scale,
            aperture: camera.aperture,
            focus: camera.focus,
            corner: [
                x as f32 - 0.5 * camera.frame[0] as f32,
                y as f32 - 0.5 * camera.frame[1] as f32,
            ],
            transparent: s.transparent.into(),
            width: s.width,
            height: s.height,
            frame_width: camera.frame[0],
            first_pixel: y.wrapping_mul(camera.frame[0]).wrapping_add(x),
            seed: s.seed,
            bounces: s.bounces,
            planes,
            glimpse: GLIMPSE / s.exposure,
            output: columns(output.unwrap_or_default()),
            patience: job.noise_threshold.unwrap_or(0.),
            least: job
                .noise_threshold
                .map_or(0., |t| crate::shot::native::least_samples(t) as f32),
            target: camera.target.to_array(),
            ..lit.view
        };
        if let Some(end) = camera.end {
            view.travels = 1;
            view.end_eye = end.eye.to_array();
            view.end_target = end.target.to_array();
            (view.end_scale, view.end_aperture, view.end_focus) =
                (end.scale, end.aperture, end.focus);
        }
        let gpu = self.engine.gpu.clone();
        let limit = gpu.device.limits().max_compute_workgroups_per_dimension;
        if s.width.max(s.height).div_ceil(GROUP) > limit {
            return Err("The picture is too wide or too high for the GPU".into());
        }
        let bytes = u64::from(s.width) * u64::from(s.height) * 16;
        let kept = BufferUsages::STORAGE | BufferUsages::COPY_SRC | BufferUsages::COPY_DST;
        count += usize::from(planned);
        let film = gpu.buffer("Film", bytes, kept)?;
        // One more place tells whether any pixel still needs samples.
        let notes = gpu.buffer("Passes", bytes * count as u64 + 16, kept)?;
        let uniform = gpu.buffer(
            "View",
            size_of::<View>() as u64,
            BufferUsages::UNIFORM | BufferUsages::COPY_DST,
        )?;
        let recorder = match parts {
            Some(_) => Some(record::Recorder::new(&gpu, [s.width, s.height], record)?),
            None => None,
        };
        let solid = &self.solid;
        let mut buffers = vec![
            &solid.nodes,
            &solid.triangles,
            &solid.attributes,
            &solid.objects,
            &solid.looks,
            &lit.images,
            &lit.tables,
            &lit.lamps,
            &solid.emitters,
            &uniform,
            &lit.canvases,
            &film,
            &notes,
        ];
        if let Some(own) = &recorder {
            buffers.extend([&own.parts, &own.others]);
        }
        let pipeline = self.engine.pipeline(Way {
            record: recorder.is_some(),
            halton: job.view.sampler == crate::Sampler::Halton,
            motion: camera.end.is_some() || solid.moves,
            copies: solid.copies,
            strands: solid.strands,
        })?;
        let pages: Vec<_> = lit.pages.iter().chain(&solid.constants).collect();
        let textures = group(&gpu, &pipeline, 1, &pages)?;
        let groups = [group(&gpu, &pipeline, 0, &buffers)?, textures];
        Ok(Run {
            pipeline,
            cleaner: self.engine.cleaner.clone(),
            groups,
            film: (film, bytes),
            notes,
            uniform,
            view,
            target: s.samples,
            plan: None,
            budget: FIRST,
            most: u64::MAX,
            most_samples: MOST_SAMPLES,
            window: [0, s.height],
            recorder,
            fog: studio.volumes.active(),
            settled: false,
            gpu,
        })
    }
}

pub(crate) struct Camera {
    pub eye: Vec3,
    pub forward: Vec3,
    pub right: Vec3,
    pub up: Vec3,
    pub scale: f32,
    pub aperture: f32,
    pub focus: f32,
    pub target: Vec3,
    /// Where it is when the shutter closes, if it moves.
    pub end: Option<crate::shot::Stand>,
    /// Pixels of the whole frame, and where the picture lies in it.
    pub frame: [u32; 2],
    pub at: [u32; 2],
}

/// What a pixel collected, as sums.
#[derive(Clone, Copy, Default)]
pub(crate) struct Collected {
    pub sum: Vec4,
    pub samples: u32,
    /// Plain light and the brightness of the rest, color and its square, normal and hits,
    /// place, squared brightness of the color and of the plain light with
    /// the number of turns and squared brightness of light from fog, and that light with
    /// how far away it is.
    pub guide: [Vec4; MOST_GUIDES],
    /// Albedo and hits, first light and distance, normal, squared deviations, and those of
    /// the output space.
    pub passes: [Vec4; PASS_PLANES + 1],
}

/// A picture that grows on the device.
pub(crate) struct Run {
    gpu: Gpu,
    pipeline: ComputePipeline,
    cleaner: ComputePipeline,
    groups: [BindGroup; 2],
    film: (Buffer, u64),
    notes: Buffer,
    uniform: Buffer,
    view: View,
    target: u32,
    plan: Option<Plan>,
    /// Paths of the next dispatch, and how many there may be at most.
    budget: u64,
    most: u64,
    most_samples: u32,
    /// The rows that are traced, from the first one to the one after the last.
    window: [u32; 2],
    recorder: Option<record::Recorder>,
    /// Whether there is fog, whose light has a plane of its own.
    fog: bool,
    /// No pixel needs more samples.
    settled: bool,
}

/// How many samples each pixel gets, if they differ.
struct Plan {
    goals: Vec<u32>,
    /// The same with the largest first, as the card takes them.
    order: Vec<u32>,
}

impl Plan {
    /// How many pixels need more than so many samples, and how many all of these need.
    fn after(&self, samples: u32) -> (usize, u32) {
        let pixels = self.order.partition_point(|goal| *goal > samples);
        let least = pixels
            .checked_sub(1)
            .map_or(samples, |last| self.order[last]);
        (pixels, least)
    }
}

impl Run {
    pub fn name(&self) -> &str {
        &self.gpu.name
    }

    /// Whole sweeps over the picture, and pixels of the next one.
    pub fn done(&self) -> (u32, usize) {
        let next = self.view.row as usize * self.view.width as usize;
        (self.view.sample, next)
    }

    /// Every path that was traced.
    pub fn paths(&self) -> u64 {
        let v = &self.view;
        if let Some(plan) = &self.plan {
            let whole = |goal: &u32| u64::from(v.sample.min(*goal));
            let begun = u64::from(v.row) * u64::from(v.width) * u64::from(v.samples);
            return plan.goals.par_iter().map(whole).sum::<u64>() + begun;
        }
        let pixels =
            u64::from(v.height) * u64::from(v.sample) + u64::from(v.row) * u64::from(v.samples);
        u64::from(v.width) * pixels
    }

    pub fn is_complete(&self) -> bool {
        self.settled || self.view.sample == self.target
    }

    /// Trace so many samples for each pixel. Nothing may be traced yet.
    pub fn follow(&mut self, plan: Vec<u32>) -> Result<(), String> {
        let (bytes, size) = (self.film.1, self.notes.size());
        // The place after the last plane tells whether pixels still need samples.
        let last = (size - 16).checked_sub(bytes);
        let last = last.ok_or("The picture has no place for a plan")?;
        if plan.len() as u64 * 16 != bytes {
            return Err("A plan has a number for each pixel".into());
        }
        // Neighbors stay together among pixels with the same number of samples.
        let mut pixels: Vec<u32> = reserve(plan.len())?;
        pixels.extend(0..plan.len() as u32);
        pixels.par_sort_by_key(|i| (std::cmp::Reverse(plan[*i as usize]), *i));
        let mut list: Vec<[f32; 4]> = reserve(plan.len())?;
        list.extend(pixels.iter().map(|i| [*i as f32, 0., 0., 0.]));
        checked(&self.gpu.device, || {
            let bytes = bytemuck::cast_slice(&list);
            self.gpu.queue.write_buffer(&self.notes, last, bytes);
            Ok(())
        })?;
        self.target = plan.iter().copied().max().unwrap_or(0);
        let order = pixels.iter().map(|i| plan[*i as usize]).collect();
        self.plan = Some(Plan { goals: plan, order });
        Ok(())
    }

    /// Trace for a small part of a second.
    pub fn step(&mut self) -> Result<(), String> {
        if self.is_complete() {
            return Ok(());
        }
        let v = &mut self.view;
        let width = u64::from(v.width);
        let mut together = u32::MAX;
        if let Some(plan) = &self.plan {
            let (pixels, all) = plan.after(v.sample);
            v.planned = pixels as u32;
            self.window = [0, v.planned.div_ceil(v.width)];
            together = all - v.sample;
        }
        let [top, end] = self.window;
        if v.row == top {
            let whole = self.budget / (width * u64::from(end - top));
            let least = if v.sample < SINGLE { 1 } else { TOGETHER };
            let samples = whole.clamp(least.into(), MOST_SAMPLES.into()) as u32;
            v.samples = samples
                .min(self.target - v.sample)
                .min(self.most_samples)
                .min(together);
        }
        let left = end - v.row;
        let rows = self.budget.min(self.most) / (width * u64::from(v.samples));
        let rows = rows.min(u64::from(left)) as u32;
        v.rows = if rows == left {
            left
        } else {
            (rows / GROUP * GROUP).max(GROUP).min(left)
        };
        let groups = [v.width.div_ceil(GROUP), v.rows.div_ceil(GROUP)];
        let paths = width * u64::from(v.rows) * u64::from(v.samples);
        let gpu = &self.gpu;
        let started = Instant::now();
        checked(&gpu.device, || {
            gpu.queue
                .write_buffer(&self.uniform, 0, bytemuck::bytes_of(&self.view));
            let mut encoder = gpu
                .device
                .create_command_encoder(&CommandEncoderDescriptor::default());
            {
                let mut pass = encoder.begin_compute_pass(&ComputePassDescriptor::default());
                pass.set_pipeline(&self.pipeline);
                pass.set_bind_group(0, &self.groups[0], &[]);
                pass.set_bind_group(1, &self.groups[1], &[]);
                pass.dispatch_workgroups(groups[0], groups[1], 1);
            }
            gpu.wait(gpu.queue.submit([encoder.finish()]))
        })?;
        let spent = started.elapsed().as_secs_f64().max(1e-5);
        let change = (STEP.as_secs_f64() / spent).clamp(0.25, 4.);
        self.budget = ((paths as f64 * change) as u64).max(u64::from(GROUP) * width);
        let v = &mut self.view;
        v.row += v.rows;
        if v.row == end {
            v.row = top;
            let begun = v.sample;
            v.sample += v.samples;
            if v.patience > 0. && self.recorder.is_none() && begun > 0 {
                let last = self.notes.size() - 16;
                let word = self.gpu.read(&[(&self.notes, last, 16)])?;
                self.settled = word[0][0][0] <= begun as f32;
            }
        }
        Ok(())
    }

    /// What was collected so far. Pixels without a sample stay empty. Guides and passes are
    /// left out unless they are asked for, which saves most of the time.
    pub fn read(&self, guides: bool, passes: bool) -> Result<Vec<Collected>, String> {
        let bytes = self.film.1;
        let kept = |plane: u32| self.view.planes & plane != 0;
        let first = match kept(GUIDES) {
            true => GUIDE_PLANES + usize::from(self.fog),
            false => 0,
        };
        let mut parts = vec![(&self.film.0, 0, bytes)];
        let mut plane = |i: usize| parts.push((&self.notes, i as u64 * bytes, bytes));
        let guides = if guides { first } else { 0 };
        (0..guides).for_each(&mut plane);
        if passes && kept(PASSES) {
            let count = PASS_PLANES + usize::from(kept(VARIANCE));
            (first..first + count).for_each(&mut plane);
        }
        // Pixels that need no more samples stay behind the others.
        let adaptive = self.view.patience > 0.;
        if adaptive {
            plane(first + 2);
        }
        let mut read = self.gpu.read(&parts)?;
        let counts = adaptive.then(|| read.pop()).flatten();
        let film = &read[0];
        let count = film.len();
        let (guides, passes) = read[1..].split_at(guides);
        let (sweeps, next) = self.done();
        let mut out = reserve(count)?;
        film.par_iter()
            .enumerate()
            .map(|(i, sum)| {
                let samples = match &counts {
                    Some(normals) => normals[i][3] as u32,
                    None => {
                        let done = sweeps + if i < next { self.view.samples } else { 0 };
                        (self.plan.as_ref()).map_or(done, |plan| done.min(plan.goals[i]))
                    }
                };
                if samples == 0 {
                    return Collected::default();
                }
                let plane = |planes: &[Vec<[f32; 4]>], j: usize| {
                    planes.get(j).map_or(Vec4::ZERO, |p| Vec4::from(p[i]))
                };
                Collected {
                    sum: Vec4::from(*sum),
                    samples,
                    guide: std::array::from_fn(|j| plane(guides, j)),
                    passes: std::array::from_fn(|j| plane(passes, j)),
                }
            })
            .collect_into_vec(&mut out);
        for pixel in &out {
            judge(pixel.sum)?;
        }
        Ok(out)
    }
}

/// What the shader tells about a pixel that it gave up.
fn judge(sum: Vec4) -> Result<(), String> {
    if sum.w >= 0. && sum.is_finite() {
        return Ok(());
    }
    Err(match sum.w {
        -1. => crate::bsdf::NESTING.into(),
        -3. => "Glass within glass is limited to 16 layers on the GPU".into(),
        _ => "Non-finite path sample. Check material and lighting ranges.".into(),
    })
}

/// All registers of each graph at each of these places of every triangle of a scene, and the
/// faces of the triangles. The values of a place are together, and the triangles of a place.
#[cfg(test)]
pub(crate) fn probe(
    studio: &Studio,
    graphs: &[&crate::MaterialX],
    weights: &[Vec3],
) -> Result<(Vec<u32>, Vec<Vec<Vec4>>), String> {
    let engine = Engine::get()?;
    let gpu = &engine.gpu;
    let mut tree = scene::Tree::pack(studio)?;
    let faces: Vec<u32> = tree.faces().collect();
    let mut pages = Pages::new(0, PAGES + 1, &gpu.device.limits());
    let mut writer = Writer::new(studio.working_space, 0);
    let mut sizes = Vec::new();
    for graph in graphs {
        let number = writer.add(graph)?;
        sizes.push(writer.probe(number));
    }
    let written = writer.finish();
    scene::graph_pictures(studio, &written.pictures, &mut pages)?;
    let (pages, images) = pages.upload(gpu)?;
    let places = faces.len() * weights.len();
    let mut calls = String::new();
    let mut first = 0;
    for (i, size) in sizes.iter().enumerate() {
        calls += &format!("    probe_{i}(p, {first}u + {size}u * place);\n");
        first += size * places;
    }
    // A list of constants that is read by a number loses its order with some drivers.
    let weight = |(i, w): (usize, &Vec3)| {
        format!(
            "if id.y == {i}u {{ w = vec3f({:?}, {:?}, {:?}); }}",
            w.x, w.y, w.z
        )
    };
    let choice = weights.iter().enumerate().map(weight).collect::<String>();
    let main = format!(
        "
@group(2) @binding(0) var<storage, read_write> results: array<vec4f>;

@compute @workgroup_size(1)
fn probe(@builtin(global_invocation_id) id: vec3u) {{
    var w: vec3f;
    {}
    let tri = triangles[id.x];
    var p = site_of(id.x, tri.object, w, tri.a * w.x + tri.b * w.y + tri.c * w.z);
    p.view = p.normal;
    let place = id.y * {}u + id.x;
    // Nothing here may be left out of the layout.
    if view.width == 7u {{
        results[0].x = f32(images[0].page + page_0[0] + page_1[0] + page_2[0] + page_3[0]);
    }}
{calls}}}
",
        choice,
        faces.len()
    );
    let extras = Extras {
        graphs: written.text + &main,
        fog: false,
    };
    let pipeline = compile(gpu, &extras.shader(false), "probe", Way::default())?;
    let numbers = vec![Some(0); studio.objects.len()];
    let attributes = scene::attributes(studio, &mut tree.objects, &numbers, &[])?;
    let view = View {
        unit: 1.,
        exposure_unit: 1.,
        to_working: columns(studio.working_space.from_rec709()),
        ..View::zeroed()
    };
    let usage = BufferUsages::UNIFORM | BufferUsages::COPY_DST;
    let uniform = gpu.buffer("View", size_of::<View>() as u64, usage)?;
    gpu.queue
        .write_buffer(&uniform, 0, bytemuck::bytes_of(&view));
    let bytes = first as u64 * 16;
    let results = gpu.buffer(
        "Values",
        bytes,
        BufferUsages::STORAGE | BufferUsages::COPY_SRC,
    )?;
    let solid = [
        (1, gpu.storage("Triangles", &tree.triangles)?),
        (2, gpu.storage("Vertices", &attributes)?),
        (3, gpu.storage("Objects", &tree.objects)?),
        (5, gpu.storage("Pictures", &images)?),
        (9, uniform),
    ];
    let constants = gpu.numbers(&written.numbers)?;
    let pages: Vec<_> = (0..).zip(pages.into_iter().chain(constants)).collect();
    let groups = [&solid[..], &pages, &[(0, results.clone())]];
    checked(&gpu.device, || {
        let mut encoder = gpu
            .device
            .create_command_encoder(&CommandEncoderDescriptor::default());
        {
            let mut pass = encoder.begin_compute_pass(&ComputePassDescriptor::default());
            pass.set_pipeline(&pipeline);
            for (i, buffers) in (0..).zip(groups) {
                let entries: Vec<_> = buffers.iter().map(|(at, b)| binding(*at, b)).collect();
                let group = gpu.device.create_bind_group(&BindGroupDescriptor {
                    label: Some("Probe"),
                    layout: &pipeline.get_bind_group_layout(i),
                    entries: &entries,
                });
                pass.set_bind_group(i, &group, &[]);
            }
            pass.dispatch_workgroups(faces.len() as u32, weights.len() as u32, 1);
        }
        gpu.wait(gpu.queue.submit([encoder.finish()]))
    })?;
    let all = gpu.read(&[(&results, 0, bytes)])?.remove(0);
    let mut rest = all.as_slice();
    let found = sizes.iter().map(|size| {
        let (own, others) = rest.split_at(size * places);
        rest = others;
        own.iter().map(|v| Vec4::from(*v)).collect()
    });
    Ok((faces, found.collect()))
}
