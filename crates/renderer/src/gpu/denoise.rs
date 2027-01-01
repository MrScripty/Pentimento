//! Three full-resolution à trous passes on the tracing device. Two immutable
//! guides and two alternating radiance planes stay resident until readback.
use super::*;
use glam::Vec4;

const TILE: u32 = 8;
const PIXEL: u64 = size_of::<[f32; 4]>() as u64;

fn plane_bytes(limits: &Limits, [width, height]: [u32; 2]) -> Result<u64, String> {
    // WGSL uses u32 indices and signed offsets up to eight pixels.
    let pixels = width
        .checked_mul(height)
        .ok_or("GPU denoising image size overflow")?;
    let bytes = u64::from(pixels) * PIXEL;
    if pixels == 0 || width.max(height) > i32::MAX as u32 - 8 {
        return Err("Invalid GPU denoising dimensions".into());
    }
    if bytes
        > limits
            .max_storage_buffer_binding_size
            .min(limits.max_buffer_size)
        || bytes > isize::MAX as u64
    {
        return Err("The frame exceeds the GPU denoising buffer limit".into());
    }
    if width.max(height).div_ceil(TILE) > limits.max_compute_workgroups_per_dimension
        || limits.max_compute_workgroup_size_x < TILE
        || limits.max_compute_workgroup_size_y < TILE
        || limits.max_compute_invocations_per_workgroup < TILE * TILE
        || limits.max_storage_buffers_per_shader_stage < 5
        || limits.max_bindings_per_bind_group < 6
        || limits.max_uniform_buffers_per_shader_stage == 0
        || limits.max_uniform_buffer_binding_size < 16
    {
        return Err("This GPU cannot dispatch the full denoising frame".into());
    }
    Ok(bytes)
}

struct Planes {
    radiance: [Buffer; 2],
    surface: Buffer,
    geometry: Buffer,
    params: Buffer,
    readback: Buffer,
}

impl Planes {
    fn new(device: &Device, bytes: u64, upload: bool) -> Result<Self, String> {
        let plane = |label, usage, mapped| {
            device.create_buffer(&BufferDescriptor {
                label: Some(label),
                size: bytes,
                usage,
                mapped_at_creation: mapped,
            })
        };
        let storage = BufferUsages::STORAGE;
        let color = storage | BufferUsages::COPY_SRC;
        let input = storage | BufferUsages::COPY_DST;
        checked(device, || {
            Ok(Self {
                radiance: [
                    plane("Denoise input", input | BufferUsages::COPY_SRC, upload),
                    plane("Denoise output", color, false),
                ],
                surface: plane("Denoise albedo and depth", input, upload),
                geometry: plane("Denoise normal and coverage", input, upload),
                params: device.create_buffer(&BufferDescriptor {
                    label: Some("Denoise dimensions and dilation"),
                    size: 16,
                    usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                }),
                readback: plane(
                    "Denoise readback",
                    BufferUsages::MAP_READ | BufferUsages::COPY_DST,
                    false,
                ),
            })
        })
    }

    // Fill the initial mappings directly instead of retaining a second set
    // of host-side guides. A rejected estimate discards this frame's buffers.
    fn upload(&self, prepare: impl Fn(usize) -> Result<[Vec4; 3], String>) -> Result<(), String> {
        let inputs = [&self.radiance[0], &self.surface, &self.geometry];
        let map = |buffer: &Buffer| buffer.get_mapped_range_mut(..).map_err(|e| e.to_string());
        let result = (|| {
            let [a, b, c] = inputs.map(map);
            let (mut a, mut b, mut c) = (a?, b?, c?);
            for i in 0..a.len() / 16 {
                for (plane, value) in [&mut a, &mut b, &mut c].into_iter().zip(prepare(i)?) {
                    plane
                        .slice(i * 16..i * 16 + 16)
                        .copy_from_slice(bytemuck::bytes_of(&value.to_array()));
                }
            }
            Ok(())
        })();
        for input in inputs {
            input.unmap();
        }
        result
    }

    fn groups(
        &self,
        device: &Device,
        pipeline: &ComputePipeline,
        raw: Option<&Buffer>,
    ) -> Result<[BindGroup; 2], String> {
        checked(device, || {
            let layout = pipeline.get_bind_group_layout(0);
            Ok([0, 1].map(|source| {
                device.create_bind_group(&BindGroupDescriptor {
                    label: Some("Denoise guides and radiance"),
                    layout: &layout,
                    entries: &[
                        binding(0, &self.radiance[source]),
                        binding(1, &self.surface),
                        binding(2, &self.geometry),
                        binding(3, &self.radiance[1 - source]),
                        binding(4, &self.params),
                        binding(5, raw.unwrap_or(&self.radiance[source])),
                    ],
                })
            }))
        })
    }
}

pub(super) enum Input<'a> {
    Host(&'a dyn Fn(usize) -> Result<[Vec4; 3], String>),
    Resident {
        film: &'a Buffer,
        statistics: &'a Buffer,
    },
}

impl Intersector {
    pub(crate) fn check_denoise(&self, size: [u32; 2]) -> Result<u64, String> {
        let bytes = plane_bytes(&self.device.limits(), size)?;
        // Reserve for unified memory: four storage planes, readback,
        // three upload mappings and one host result. Device allocation
        // errors are also checked, including on discrete adapters.
        painting::memory::room_for(bytes * 9 + 16).map_err(|e| e.to_string())?;
        Ok(bytes)
    }

    pub(crate) fn denoise(
        &mut self,
        size: [u32; 2],
        count: usize,
        steps: [u32; 3],
        prepare: impl Fn(usize) -> Result<[Vec4; 3], String>,
        progress: impl FnMut() -> bool,
    ) -> Result<Option<Vec<Vec4>>, String> {
        self.filter_frame(size, count, steps, Input::Host(&prepare), progress)
    }

    pub(super) fn filter_frame(
        &mut self,
        size: [u32; 2],
        count: usize,
        steps: [u32; 3],
        input: Input<'_>,
        mut progress: impl FnMut() -> bool,
    ) -> Result<Option<Vec<Vec4>>, String> {
        let bytes = self.check_denoise(size)?;
        if count as u64 != bytes / PIXEL {
            return Err("GPU denoising frame length mismatch".into());
        }
        let device = &self.device;
        if self.denoiser.is_none() {
            self.denoiser = Some(checked(device, || {
                let module = device.create_shader_module(include_wgsl!("denoise.wgsl"));
                Ok(device.create_compute_pipeline(&ComputePipelineDescriptor {
                    label: Some("Guide-aware beauty denoising"),
                    layout: None,
                    module: &module,
                    entry_point: Some("filter_beauty"),
                    compilation_options: Default::default(),
                    cache: None,
                }))
            })?);
        }
        let pipeline = self
            .denoiser
            .as_ref()
            .ok_or("Missing GPU denoising pipeline")?;
        let planes = Planes::new(device, bytes, matches!(input, Input::Host(_)))?;
        let raw = match input {
            Input::Host(prepare) => {
                checked(device, || planes.upload(prepare))?;
                None
            }
            Input::Resident { film, statistics } => {
                checked(device, || {
                    let mut encoder =
                        device.create_command_encoder(&CommandEncoderDescriptor::default());
                    for (offset, destination) in
                        [&planes.radiance[0], &planes.surface, &planes.geometry]
                            .into_iter()
                            .enumerate()
                    {
                        encoder.copy_buffer_to_buffer(
                            statistics,
                            offset as u64 * bytes,
                            destination,
                            0,
                            bytes,
                        );
                    }
                    self.wait(self.queue.submit([encoder.finish()]))
                })?;
                Some(film)
            }
        };
        let groups = planes.groups(device, pipeline, raw)?;
        let [width, height] = size;
        for (index, step) in steps.into_iter().enumerate() {
            if !progress() {
                return Ok(None);
            }
            let source = index % 2;
            let mut encoder = device.create_command_encoder(&CommandEncoderDescriptor::default());
            checked(device, || {
                self.queue.write_buffer(
                    &planes.params,
                    0,
                    bytemuck::bytes_of(&[
                        width,
                        height,
                        step,
                        u32::from(raw.is_some() && index + 1 == steps.len()),
                    ]),
                );
                let mut pass = encoder.begin_compute_pass(&ComputePassDescriptor::default());
                pass.set_pipeline(pipeline);
                pass.set_bind_group(0, &groups[source], &[]);
                pass.dispatch_workgroups(width.div_ceil(TILE), height.div_ceil(TILE), 1);
                Ok(())
            })?;
            // End each scale before asking the caller for permission to
            // continue. There is no readback or host filtering between scales.
            if index + 1 < steps.len() {
                checked(device, || self.wait(self.queue.submit([encoder.finish()])))?;
            } else {
                return checked(device, || {
                    encoder.copy_buffer_to_buffer(
                        &planes.radiance[1 - source],
                        0,
                        &planes.readback,
                        0,
                        bytes,
                    );
                    self.readback(encoder, &planes.readback, bytes, |data| {
                        let samples: &[[f32; 4]] =
                            bytemuck::try_cast_slice(data).map_err(|e| e.to_string())?;
                        let mut result = Vec::new();
                        result.try_reserve_exact(count).map_err(|e| e.to_string())?;
                        result.extend(samples.iter().copied().map(Vec4::from_array));
                        Ok(Some(result))
                    })
                });
            }
        }
        Err("GPU denoising did not dispatch any passes".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn denoise_capacity_matches_whole_float_planes_and_rounded_dispatch_extents() {
        let mut limits = Limits {
            max_buffer_size: 16 * 128,
            max_storage_buffer_binding_size: 16 * 128,
            max_compute_workgroups_per_dimension: 2,
            ..Default::default()
        };
        assert_eq!(plane_bytes(&limits, [8, 16]).unwrap(), 16 * 128);
        for size in [[1, 17], [17, 1]] {
            assert_eq!(
                plane_bytes(&limits, size).unwrap_err(),
                "This GPU cannot dispatch the full denoising frame"
            );
        }
        assert_eq!(
            plane_bytes(&limits, [65536, 65536]).unwrap_err(),
            "GPU denoising image size overflow"
        );
        assert_eq!(
            plane_bytes(&limits, [0, 8]).unwrap_err(),
            "Invalid GPU denoising dimensions"
        );
        limits.max_storage_buffer_binding_size -= 1;
        assert_eq!(
            plane_bytes(&limits, [8, 16]).unwrap_err(),
            "The frame exceeds the GPU denoising buffer limit"
        );
        limits.max_storage_buffer_binding_size += 1;
        limits.max_buffer_size -= 1;
        assert_eq!(
            plane_bytes(&limits, [8, 16]).unwrap_err(),
            "The frame exceeds the GPU denoising buffer limit"
        );
    }
}
