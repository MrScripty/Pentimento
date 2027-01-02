//! Noise reduction of a growing picture without a way through the host, which the preview
//! would wait for. The steps are those of [crate::shot]'s own filter.
use super::*;

/// Divide by the color of the surface, dim spots, smooth five times, and put the color back.
const STAGES: u32 = 8;
const SMOOTH: u32 = 2;
const PUT_BACK: u32 = 3;

/// The layout of `Params` in clean.wgsl.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Params {
    eye: [f32; 3],
    pixel: f32,
    width: u32,
    height: u32,
    sweeps: u32,
    first: u32,
    more: u32,
    samples: f32,
    stage: u32,
    step: i32,
    fog: u32,
    _pad: [u32; 3],
}

pub(super) fn pipeline(device: &Device) -> ComputePipeline {
    let module = device.create_shader_module(ShaderModuleDescriptor {
        label: Some("Noise reduction"),
        source: ShaderSource::Wgsl(include_str!("clean.wgsl").into()),
    });
    device.create_compute_pipeline(&ComputePipelineDescriptor {
        label: Some("Noise reduction"),
        layout: None,
        module: &module,
        entry_point: Some("main"),
        compilation_options: Default::default(),
        cache: None,
    })
}

impl Run {
    /// Whether [Self::clean] finds what it needs.
    pub fn keeps_guides(&self) -> bool {
        self.view.planes & GUIDES != 0
    }

    /// The picture so far without its grain, as sums of this many samples. Pixels without a
    /// sample stay empty.
    pub fn clean(&self, samples: u32) -> Result<Vec<[f32; 4]>, String> {
        if !self.keeps_guides() {
            return Err("The job does not reduce noise".into());
        }
        let gpu = &self.gpu;
        let (film, bytes) = (&self.film.0, self.film.1);
        let usage = BufferUsages::STORAGE | BufferUsages::COPY_SRC;
        // Light of the fog lies behind that of the surfaces.
        let room = bytes * (1 + u64::from(self.fog));
        let planes = [
            gpu.buffer("Light without color", room, usage)?,
            gpu.buffer("Smoother light", room, usage)?,
        ];
        let v = &self.view;
        let (sweeps, first) = self.done();
        let groups = [v.width.div_ceil(GROUP), v.height.div_ceil(GROUP)];
        for i in 0..STAGES {
            let params = Params {
                eye: v.eye,
                pixel: v.scale,
                width: v.width,
                height: v.height,
                sweeps,
                first: first as u32,
                more: v.samples,
                samples: samples as f32,
                stage: match i {
                    0 | 1 => i,
                    _ if i < STAGES - 1 => SMOOTH,
                    _ => PUT_BACK,
                },
                step: 1 << i.saturating_sub(2).min(4),
                fog: self.fog.into(),
                _pad: [0; 3],
            };
            let size = size_of::<Params>() as u64;
            let uniform = gpu.buffer(
                "Filter",
                size,
                BufferUsages::UNIFORM | BufferUsages::COPY_DST,
            )?;
            checked(&gpu.device, || {
                let [from, to] = [(i + 1) % 2, i % 2].map(|j| &planes[j as usize]);
                let group = gpu.device.create_bind_group(&BindGroupDescriptor {
                    label: Some("Filter"),
                    layout: &self.cleaner.get_bind_group_layout(0),
                    entries: &[
                        binding(0, film),
                        binding(1, &self.notes),
                        binding(2, from),
                        binding(3, to),
                        binding(4, &uniform),
                    ],
                });
                gpu.queue
                    .write_buffer(&uniform, 0, bytemuck::bytes_of(&params));
                let mut encoder = gpu
                    .device
                    .create_command_encoder(&CommandEncoderDescriptor::default());
                {
                    let mut pass = encoder.begin_compute_pass(&ComputePassDescriptor::default());
                    pass.set_pipeline(&self.cleaner);
                    pass.set_bind_group(0, &group, &[]);
                    pass.dispatch_workgroups(groups[0], groups[1], 1);
                }
                // Steps of their own leave time for the desktop.
                gpu.queue.submit([encoder.finish()]);
                Ok(())
            })?;
        }
        let last = &planes[(STAGES as usize - 1) % 2];
        let out = gpu.read(&[(last, 0, bytes)])?.pop();
        let out = out.ok_or("The GPU returned no picture")?;
        for pixel in &out {
            judge(Vec4::from(*pixel))?;
        }
        Ok(out)
    }
}
