//! Runs plans of `painting` as compute shaders.
//!
//! Bevy ends the program on an error of the renderer that nobody asked for, so all
//! work here lies in error scopes, and any error only ends the use of the card.

use bevy::tasks::block_on;
use painting::procedural::plan::{Kernel, PLACE, Plan, Source, SourceKey, Sources, Work};
use std::borrow::Cow;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};
use wgpu::*;

use super::rays::{self, Body};

/// Texels of one piece of work at first, and at most. Pictures of the screen have to
/// fit between two pieces.
const PIECE: usize = 1 << 16;
const LARGEST_PIECE: usize = 1 << 19;
/// Time that a piece may take before the next ones get smaller.
const LONG: Duration = Duration::from_millis(6);
/// Memory for lanes, which are only in use during the work.
const LANES: u64 = 192 << 20;
/// Memory for what is known about surfaces, kept until no live layer is left.
const KEPT: u64 = 640 << 20;
/// Pieces on their way at once, so that the card does not wait for the processor.
const AHEAD: usize = 3;
/// A card that does not answer for so long is given up.
const PATIENCE: Duration = Duration::from_secs(20);
const TEXEL: u64 = 16;

/// Shaders of one kind, which all take the same buffers.
pub(super) struct Shaders {
    group: BindGroupLayout,
    pub(super) all: Vec<ComputePipeline>,
}

struct Kept {
    key: SourceKey,
    values: Buffer,
    used: u64,
}

/// Work on its way to the card, in pieces that leave time for others.
pub(super) struct Pace {
    /// How much the next piece should do.
    pub(super) piece: usize,
    most: usize,
    least: usize,
    under_way: VecDeque<(Arc<OnceLock<Instant>>, Instant, usize)>,
}

impl Pace {
    pub(super) fn new(piece: usize, most: usize) -> Self {
        Self {
            piece: piece.min(most),
            most,
            least: (piece / 16).max(64),
            under_way: VecDeque::new(),
        }
    }

    /// Send a piece. Waits while there are enough on their way.
    pub(super) fn send(
        &mut self,
        card: &Card,
        encoder: CommandEncoder,
        amount: usize,
        stop: &AtomicBool,
    ) -> Option<()> {
        card.queue.submit([encoder.finish()]);
        let done = Arc::new(OnceLock::new());
        let told = done.clone();
        card.queue.on_submitted_work_done(move || {
            let _ = told.set(Instant::now());
        });
        self.under_way.push_back((done, Instant::now(), amount));
        if self.under_way.len() < AHEAD {
            return Some(());
        }
        let (done, sent, amount) = self.under_way.pop_front().expect("just counted");
        let ended = card.wait(|| done.get().copied(), stop)?;
        // With several on their way, each has waited for those before it.
        let took = (ended - sent) / AHEAD as u32;
        if took > LONG {
            self.piece = (amount / 2).max(self.least).next_multiple_of(64);
        } else if took < LONG / 3 {
            self.piece = (amount * 2).max(self.piece).min(self.most);
        }
        Some(())
    }
}

pub(crate) struct Card {
    device: Device,
    pub(super) queue: Queue,
    kernels: OnceLock<Option<Shaders>>,
    ray_shaders: OnceLock<Option<Shaders>>,
    /// The object that rays were followed through last.
    body: Mutex<Option<(SourceKey, Arc<Body>)>>,
    kept: Mutex<Vec<Kept>>,
    uses: AtomicU32,
    failed: AtomicBool,
}

/// Finished texels in the card's memory that the processor can read: those of all points
/// from the first last step of the plan, then those of the next.
pub(crate) struct Found {
    buffer: Buffer,
    count: usize,
}

impl Found {
    pub(crate) fn read<T>(&self, look: impl FnOnce(&[[u32; 4]]) -> T) -> Option<T> {
        if self.count == 0 {
            return Some(look(&[]));
        }
        let view = self
            .buffer
            .get_mapped_range(..self.count as u64 * TEXEL)
            .ok()?;
        Some(look(bytemuck::cast_slice(&view)))
    }
}

/// The number of each job is its place in one uniform buffer.
struct Jobs {
    bytes: Vec<u8>,
    gap: usize,
}

impl Jobs {
    fn add(
        &mut self,
        first: u32,
        count: u32,
        texels: usize,
        stride: usize,
        constants: usize,
    ) -> u32 {
        let at = self.bytes.len();
        let job = [
            first,
            count,
            texels as u32,
            stride as u32,
            constants as u32,
            0,
            0,
            0,
        ];
        self.bytes.extend_from_slice(bytemuck::cast_slice(&job));
        self.bytes.resize(at + self.gap, 0);
        at as u32
    }
}

pub(super) fn entry_point(kernel: Kernel) -> &'static str {
    match kernel {
        Kernel::Quick => "quick_steps",
        Kernel::Warp => "warp",
        Kernel::Noise => "noise",
        Kernel::Cells => "cell_pattern",
        Kernel::Streaks => "streaks",
        Kernel::Wood => "wood",
        Kernel::Veins => "veins",
        Kernel::Stripes => "stripes",
        Kernel::Plane => "plane",
        Kernel::Patches => "patches",
        Kernel::MaskShape => "mask_shape",
    }
}

impl Card {
    /// `None` for a device that cannot do this, or that is no real card.
    pub(crate) fn new(device: Device, queue: Queue) -> Option<Arc<Self>> {
        let limits = device.limits();
        let fits = device.adapter_info().device_type != DeviceType::Cpu
            && limits.max_storage_buffers_per_shader_stage >= 7
            && limits.max_compute_invocations_per_workgroup >= 64
            && limits.max_compute_workgroups_per_dimension as usize >= LARGEST_PIECE / 64
            && limits.max_storage_buffer_binding_size >= 128 << 20;
        fits.then(|| {
            Arc::new(Self {
                device,
                queue,
                kernels: OnceLock::new(),
                ray_shaders: OnceLock::new(),
                body: Mutex::default(),
                kept: Mutex::default(),
                uses: AtomicU32::new(0),
                failed: AtomicBool::new(false),
            })
        })
    }

    pub(crate) fn works(&self) -> bool {
        !self.failed.load(Ordering::Relaxed)
    }

    /// Make the shaders ready on another thread, which takes a while the first time.
    pub(crate) fn warm_up(self: &Arc<Self>) {
        let card = self.clone();
        let thread = std::thread::Builder::new().name("live shaders".into());
        // Without it, the first layer waits for the shaders.
        let _ = thread.spawn(move || card.kernels().is_some() && card.ray_shaders().is_some());
    }

    /// Do something with the device. Any error of it ends the use of the card.
    fn guarded<T>(&self, work: impl FnOnce() -> Option<T>) -> Option<T> {
        let scopes = [
            ErrorFilter::Internal,
            ErrorFilter::OutOfMemory,
            ErrorFilter::Validation,
        ]
        .map(|filter| self.device.push_error_scope(filter));
        let done = work();
        let mut error = None;
        for scope in scopes.into_iter().rev() {
            error = block_on(scope.pop()).or(error);
        }
        if let Some(error) = error {
            bevy::log::warn!("Live materials do without the graphics card: {error}");
            self.failed.store(true, Ordering::Relaxed);
            self.forget();
            return None;
        }
        done
    }

    fn kernels(&self) -> Option<&Shaders> {
        let make = || {
            let names: Vec<_> = Kernel::ALL.map(entry_point).into_iter().collect();
            let names = [&names[..], &["finish"]].concat();
            self.guarded(|| Some(self.shaders(include_str!("programs.wgsl"), &names, 2)))
        };
        self.kernels.get_or_init(make).as_ref()
    }
    pub(super) fn ray_shaders(&self) -> Option<&Shaders> {
        let make = || self.guarded(|| Some(rays::shaders(self)));
        self.ray_shaders.get_or_init(make).as_ref()
    }

    /// Shaders that take a uniform buffer, then `read` lists and one or two that they
    /// write.
    pub(super) fn shaders(&self, text: &str, names: &[&str], read: u32) -> Shaders {
        let lists = if read == 2 { 4 } else { read + 1 };
        let entries: Vec<_> = (0..=lists)
            .map(|binding| BindGroupLayoutEntry {
                binding,
                visibility: ShaderStages::COMPUTE,
                ty: BindingType::Buffer {
                    ty: match binding {
                        0 => BufferBindingType::Uniform,
                        _ => BufferBindingType::Storage {
                            read_only: binding <= read,
                        },
                    },
                    has_dynamic_offset: binding == 0,
                    min_binding_size: None,
                },
                count: None,
            })
            .collect();
        let group = self
            .device
            .create_bind_group_layout(&BindGroupLayoutDescriptor {
                label: Some("live layer"),
                entries: &entries,
            });
        let layout = self
            .device
            .create_pipeline_layout(&PipelineLayoutDescriptor {
                label: Some("live layer"),
                bind_group_layouts: &[Some(&group)],
                immediate_size: 0,
            });
        let module = self.device.create_shader_module(ShaderModuleDescriptor {
            label: Some("live layer"),
            source: ShaderSource::Wgsl(Cow::Borrowed(text)),
        });
        let make = |name: &&str| {
            self.device
                .create_compute_pipeline(&ComputePipelineDescriptor {
                    label: Some(name),
                    layout: Some(&layout),
                    module: &module,
                    entry_point: Some(name),
                    compilation_options: PipelineCompilationOptions::default(),
                    cache: None,
                })
        };
        let all = names.iter().map(make).collect();
        Shaders { group, all }
    }

    /// Everything a shader takes. `size` is that of one entry of the uniform buffer.
    pub(super) fn group(
        &self,
        shaders: &Shaders,
        uniform: &Buffer,
        size: u64,
        lists: &[&Buffer],
    ) -> BindGroup {
        let jobs = BindGroupEntry {
            binding: 0,
            resource: BindingResource::Buffer(BufferBinding {
                buffer: uniform,
                offset: 0,
                size: std::num::NonZeroU64::new(size),
            }),
        };
        let lists = lists.iter().zip(1..).map(|(list, binding)| BindGroupEntry {
            binding,
            resource: list.as_entire_binding(),
        });
        let entries: Vec<_> = std::iter::once(jobs).chain(lists).collect();
        self.device.create_bind_group(&BindGroupDescriptor {
            label: Some("live layer"),
            layout: &shaders.group,
            entries: &entries,
        })
    }

    pub(super) fn encoder(&self) -> CommandEncoder {
        self.device
            .create_command_encoder(&CommandEncoderDescriptor {
                label: Some("live layer"),
            })
    }

    /// A list that shaders read.
    pub(super) fn filled(&self, bytes: &[u8]) -> Buffer {
        let usage = BufferUsages::STORAGE | BufferUsages::COPY_SRC | BufferUsages::COPY_DST;
        let buffer = self.buffer(bytes.len() as u64, usage);
        self.queue.write_buffer(&buffer, 0, bytes);
        buffer
    }

    /// Run a plan over every point of a surface. `None` if the card cannot, or if
    /// `stop` was raised meanwhile.
    pub(crate) fn run(
        &self,
        plan: &Plan,
        sources: &Sources,
        count: usize,
        stop: &AtomicBool,
    ) -> Option<Found> {
        if !self.works() {
            return None;
        }
        let kernels = self.kernels()?;
        self.guarded(|| self.run_with(kernels, plan, sources, count, stop))
    }

    pub(super) fn buffer(&self, size: u64, usage: BufferUsages) -> Buffer {
        self.device.create_buffer(&BufferDescriptor {
            label: Some("live layer"),
            size: size.max(TEXEL).next_multiple_of(4),
            usage,
            mapped_at_creation: false,
        })
    }

    fn run_with(
        &self,
        kernels: &Shaders,
        plan: &Plan,
        sources: &Sources,
        count: usize,
        stop: &AtomicBool,
    ) -> Option<Found> {
        use BufferUsages as Use;
        let limits = self.device.limits();
        let written = (plan.lanes - plan.constants.len()).max(1);
        let room = LANES.min(limits.max_storage_buffer_binding_size) / 4 / written as u64;
        // Whole groups of texels, whose lanes start where a buffer may be copied to.
        let stride = (room as usize & !63)
            .min(LARGEST_PIECE)
            .min(count.next_multiple_of(64));
        let rounds = plan.finish.len();
        let all = (count * rounds) as u64 * TEXEL;
        if stride == 0 && count > 0 || all > limits.max_buffer_size {
            return None;
        }
        let words = self.filled(bytemuck::cast_slice(&plan.words));
        let constants = self.filled(bytemuck::cast_slice(&plan.constants));
        let lanes = self.buffer((written * stride) as u64 * 4, Use::STORAGE | Use::COPY_DST);
        let made = self.buffer(stride as u64 * TEXEL, Use::STORAGE | Use::COPY_SRC);
        let found = self.buffer(all, Use::MAP_READ | Use::COPY_DST);
        let mut known = Vec::with_capacity(plan.sources.len());
        for source in &plan.sources {
            let values = self.known(source, sources, count, stop);
            // Rays give their values all at once or not at all.
            if values.is_none() && sources.rays(source).is_some() {
                return None;
            }
            known.push(values);
        }
        let gap = limits.min_uniform_buffer_offset_alignment.max(32) as usize;
        let steps = plan.work.len() + rounds;
        let uniform = self.buffer((steps * gap) as u64, Use::UNIFORM | Use::COPY_DST);
        let lists = [&words, &constants, &lanes, &made];
        let group = self.group(kernels, &uniform, size_of::<[u32; 8]>() as u64, &lists);
        let base = plan.constants.len();
        let mut pace = Pace::new(PIECE, stride);
        let mut start = 0;
        while start < count {
            if stop.load(Ordering::Relaxed) {
                return None;
            }
            let texels = pace.piece.min(count - start);
            let mut jobs = Jobs {
                bytes: Vec::with_capacity(steps * gap),
                gap,
            };
            let mut encoder = self.encoder();
            let groups = texels.div_ceil(64) as u32;
            let runs = |work: &Work| matches!(work, Work::Run { .. });
            for some in plan.work.chunk_by(|a, b| runs(a) && runs(b)) {
                if let Work::Fetch { source, lane } = some[0] {
                    let lane = (lane as usize - base) * stride;
                    let shape = &plan.sources[source];
                    match &known[source] {
                        Some(values) => {
                            for i in 0..shape.lanes {
                                encoder.copy_buffer_to_buffer(
                                    values,
                                    (i * count + start) as u64 * 4,
                                    &lanes,
                                    (lane + i * stride) as u64 * 4,
                                    texels as u64 * 4,
                                );
                            }
                        }
                        // What finds no room, or changes every time, goes along.
                        None => {
                            let mut values = vec![0.0; texels * shape.lanes];
                            sources.write(shape, start..start + texels, &mut values);
                            let part =
                                self.buffer(values.len() as u64 * 4, Use::COPY_SRC | Use::COPY_DST);
                            self.queue
                                .write_buffer(&part, 0, bytemuck::cast_slice(&values));
                            for i in 0..shape.lanes {
                                encoder.copy_buffer_to_buffer(
                                    &part,
                                    (i * texels) as u64 * 4,
                                    &lanes,
                                    (lane + i * stride) as u64 * 4,
                                    texels as u64 * 4,
                                );
                            }
                        }
                    }
                    continue;
                }
                let mut pass = encoder.begin_compute_pass(&ComputePassDescriptor::default());
                for work in some {
                    let Work::Run {
                        kernel,
                        first,
                        count,
                    } = *work
                    else {
                        continue;
                    };
                    let pipeline = Kernel::ALL.iter().position(|k| *k == kernel);
                    pass.set_pipeline(&kernels.all[pipeline.expect("every kernel is listed")]);
                    let job = jobs.add(first, count, texels, stride, base);
                    pass.set_bind_group(0, &group, &[job]);
                    pass.dispatch_workgroups(groups, 1, 1);
                }
            }
            for (round, first) in plan.finish.iter().enumerate() {
                let mut pass = encoder.begin_compute_pass(&ComputePassDescriptor::default());
                pass.set_pipeline(kernels.all.last().expect("the last one finishes"));
                let job = jobs.add(*first, 1, texels, stride, base);
                pass.set_bind_group(0, &group, &[job]);
                pass.dispatch_workgroups(groups, 1, 1);
                drop(pass);
                encoder.copy_buffer_to_buffer(
                    &made,
                    0,
                    &found,
                    (round * count + start) as u64 * TEXEL,
                    texels as u64 * TEXEL,
                );
            }
            self.queue.write_buffer(&uniform, 0, &jobs.bytes);
            pace.send(self, encoder, texels, stop)?;
            start += texels;
        }
        if count > 0 {
            let done = Arc::new(OnceLock::new());
            let told = done.clone();
            found.map_async(MapMode::Read, ..all, move |result| {
                let _ = told.set(result.is_ok());
            });
            if !self.wait(|| done.get().copied(), stop)? {
                return None;
            }
        }
        Some(Found {
            buffer: found,
            count: count * rounds,
        })
    }

    /// Wait for an answer of the card without holding up the renderer, which shares
    /// the device's locks.
    fn wait<T>(&self, answer: impl Fn() -> Option<T>, stop: &AtomicBool) -> Option<T> {
        let started = Instant::now();
        loop {
            let polled = self.device.poll(PollType::Poll);
            if let Some(answer) = answer() {
                return Some(answer);
            }
            if stop.load(Ordering::Relaxed) {
                return None;
            }
            if polled.is_err() || started.elapsed() > PATIENCE {
                bevy::log::warn!("Live materials do without the graphics card: no answer");
                self.failed.store(true, Ordering::Relaxed);
                return None;
            }
            std::thread::sleep(Duration::from_micros(150));
        }
    }

    /// The values of a source for the whole surface, from before or made now.
    pub(super) fn known(
        &self,
        source: &Source,
        sources: &Sources,
        count: usize,
        stop: &AtomicBool,
    ) -> Option<Buffer> {
        let key = sources.key(source)?;
        let size = (count * source.lanes) as u64 * 4;
        let used = self.uses.fetch_add(1, Ordering::Relaxed).into();
        let kept = || self.kept.lock().unwrap_or_else(|e| e.into_inner());
        {
            let mut kept = kept();
            kept.retain(|k| k.key.is_alive());
            if let Some(known) = kept.iter_mut().find(|k| k.key == key) {
                known.used = used;
                return Some(known.values.clone());
            }
        }
        let limits = self.device.limits();
        let most = limits
            .max_buffer_size
            .min(limits.max_storage_buffer_binding_size);
        if size == 0 || size > KEPT / 2 || size > most || stop.load(Ordering::Relaxed) {
            return None;
        }
        let values = match sources.rays(source) {
            Some(rays) => {
                let body = self.body(sources)?;
                rays::measure(self, &body, rays, sources, stop)?
            }
            None => {
                let mut made = vec![0.0; count * source.lanes];
                sources.write(source, 0..count, &mut made);
                self.filled(bytemuck::cast_slice(&made))
            }
        };
        let mut kept = kept();
        // What was not used for longest makes room.
        while kept.iter().map(|k| k.values.size()).sum::<u64>() + size > KEPT {
            let oldest = (0..kept.len()).min_by_key(|i| kept[*i].used)?;
            kept.swap_remove(oldest);
        }
        kept.push(Kept {
            key,
            values: values.clone(),
            used,
        });
        Some(values)
    }

    /// The object for rays, from before or made now.
    fn body(&self, sources: &Sources) -> Option<Arc<Body>> {
        // It stays the same as long as places on the surface do.
        let key = sources.key(&PLACE)?;
        let mut kept = self.body.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((_, body)) = kept.as_ref().filter(|(known, _)| *known == key) {
            return Some(body.clone());
        }
        *kept = None;
        let body = Arc::new(Body::new(self, sources.inputs()));
        if body.size() <= KEPT / 2 {
            *kept = Some((key, body.clone()));
        }
        Some(body)
    }

    pub(crate) fn forget(&self) {
        self.kept.lock().unwrap_or_else(|e| e.into_inner()).clear();
        *self.body.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }
}
