//! Native compute for the hybrid integrator and resident GPU
//! integrators. Both reuse the same prepared geometry and WGSL traversal.
use super::{Geometry, Studio, Vec3};
use bytemuck::{Pod, Zeroable};
use painting::SurfacePoint;
use pollster::block_on;
use std::time::Duration;
use wgpu::*;

mod denoise;
pub(crate) mod path;
pub(crate) mod resident;
#[cfg(test)]
mod tests;
mod tree;
mod wave;

use super::MAX_RAYS;
const WORKGROUP: u32 = 64;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Ray {
    origin: [f32; 3],
    count: u32,
    direction: [f32; 3],
    limit: f32,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Contact {
    position: [f32; 3],
    object: u32,
    weights: [f32; 3],
    face: u32,
}

type Intersection = Option<(usize, SurfacePoint)>;

pub(super) struct Intersector {
    name: String,
    device: Device,
    queue: Queue,
    pipeline: ComputePipeline,
    denoiser: Option<ComputePipeline>,
    resident: Option<resident::Transport>,
    nodes: Buffer,
    triangles: Buffer,
    group: BindGroup,
    rays: Buffer,
    contacts: Buffer,
    staging: Buffer,
    face_counts: Vec<usize>,
}

fn adapter() -> Result<Adapter, String> {
    let options = InstanceDescriptor::new_without_display_handle_from_env();
    let backends = options.backends & Backends::PRIMARY;
    if (backends & Instance::enabled_backend_features()).is_empty() {
        return Err("No native GPU compute backend is enabled".into());
    }
    let instance = Instance::new(InstanceDescriptor {
        backends,
        ..options
    });
    let requested = match std::env::var("WGPU_ADAPTER_NAME") {
        Ok(name) => name.to_lowercase(),
        Err(std::env::VarError::NotPresent) => String::new(),
        Err(std::env::VarError::NotUnicode(_)) => return Err("Invalid GPU adapter name".into()),
    };
    block_on(instance.enumerate_adapters(backends))
        .into_iter()
        .filter(|a| {
            let info = a.get_info();
            matches!(
                info.device_type,
                DeviceType::DiscreteGpu | DeviceType::IntegratedGpu
            ) && info.name.to_lowercase().contains(&requested)
        })
        .min_by_key(|a| a.get_info().device_type != DeviceType::DiscreteGpu)
        .ok_or_else(|| {
            "No matching hardware GPU. Check WGPU_ADAPTER_NAME or select CPU rendering.".into()
        })
}

fn checked<T>(device: &Device, operation: impl FnOnce() -> Result<T, String>) -> Result<T, String> {
    let scopes = [
        ErrorFilter::Internal,
        ErrorFilter::OutOfMemory,
        ErrorFilter::Validation,
    ]
    .map(|filter| device.push_error_scope(filter));
    let mut result = operation();
    for scope in scopes.into_iter().rev() {
        if let Some(error) = block_on(scope.pop()) {
            result = Err(format!("GPU computation failed: {error}"));
        }
    }
    result
}

fn binding(binding: u32, buf: &Buffer) -> BindGroupEntry<'_> {
    BindGroupEntry {
        binding,
        resource: buf.as_entire_binding(),
    }
}

impl Intersector {
    pub(super) fn new(studio: &Studio) -> Result<Self, String> {
        let adapter = adapter()?;
        let limits = adapter.limits();
        let max_size = limits
            .max_buffer_size
            .min(limits.max_storage_buffer_binding_size);
        if limits.max_storage_buffers_per_shader_stage < 4
            || limits.max_compute_invocations_per_workgroup < WORKGROUP
            || limits.max_compute_workgroup_size_x < WORKGROUP
            || limits.max_compute_workgroups_per_dimension < MAX_RAYS as u32 / WORKGROUP
            || max_size < (MAX_RAYS * size_of::<Ray>()) as u64
        {
            return Err("This GPU cannot fit a tracing batch".into());
        }
        let tree = tree::Tree::pack(&studio.index, &studio.objects, max_size)?;
        let (device, queue) = block_on(adapter.request_device(&DeviceDescriptor {
            required_limits: limits,
            ..Default::default()
        }))
        .map_err(|e| format!("Cannot start GPU ray tracing: {e}"))?;

        let pipeline = checked(&device, || {
            let module = device.create_shader_module(ShaderModuleDescriptor {
                label: Some("Hybrid intersection"),
                source: ShaderSource::Wgsl(
                    concat!(
                        include_str!("gpu/intersect.wgsl"),
                        include_str!("gpu/trace.wgsl")
                    )
                    .into(),
                ),
            });
            Ok(device.create_compute_pipeline(&ComputePipelineDescriptor {
                label: Some("Closest ray hits"),
                layout: None,
                module: &module,
                entry_point: Some("trace"),
                compilation_options: Default::default(),
                cache: None,
            }))
        })?;
        let buffer = |size, usage| {
            device.create_buffer(&BufferDescriptor {
                size,
                usage,
                label: None,
                mapped_at_creation: false,
            })
        };
        let input = BufferUsages::STORAGE | BufferUsages::COPY_DST;
        let bytes = (MAX_RAYS * size_of::<Contact>()) as u64;
        let (nodes, triangles, rays, contacts, staging) = checked(&device, || {
            Ok((
                buffer(size_of_val(tree.nodes.as_slice()) as u64, input),
                buffer(size_of_val(tree.triangles.as_slice()) as u64, input),
                buffer((MAX_RAYS * size_of::<Ray>()) as u64, input),
                buffer(bytes, BufferUsages::STORAGE | BufferUsages::COPY_SRC),
                buffer(bytes, BufferUsages::COPY_DST | BufferUsages::MAP_READ),
            ))
        })?;
        let group = checked(&device, || {
            queue.write_buffer(&nodes, 0, bytemuck::cast_slice(&tree.nodes));
            queue.write_buffer(&triangles, 0, bytemuck::cast_slice(&tree.triangles));
            Ok(device.create_bind_group(&BindGroupDescriptor {
                label: Some("Ray hierarchy and batch"),
                layout: &pipeline.get_bind_group_layout(0),
                entries: &[
                    binding(0, &nodes),
                    binding(1, &triangles),
                    binding(2, &rays),
                    binding(3, &contacts),
                ],
            }))
        })?;
        Ok(Self {
            name: adapter.get_info().name,
            device,
            queue,
            pipeline,
            denoiser: None,
            resident: None,
            nodes,
            triangles,
            group,
            rays,
            contacts,
            staging,
            face_counts: studio
                .objects
                .iter()
                .map(|o| o.surface.face_count())
                .collect(),
        })
    }

    pub(super) fn name(&self) -> &str {
        &self.name
    }

    fn intersect(&mut self, rays: &[(Vec3, Vec3, f32)]) -> Result<Vec<Intersection>, String> {
        if rays.is_empty() {
            return Ok(Vec::new());
        }
        if rays.len() > MAX_RAYS {
            return Err("GPU ray batch exceeds capacity".into());
        }
        let batch: Vec<_> = rays
            .iter()
            .map(|(origin, direction, distance)| Ray {
                origin: origin.to_array(),
                direction: direction.to_array(),
                count: rays.len() as u32,
                limit: distance.min(f32::MAX),
            })
            .collect();
        let bytes = (rays.len() * size_of::<Contact>()) as u64;
        checked(&self.device, || {
            self.queue
                .write_buffer(&self.rays, 0, bytemuck::cast_slice(&batch));
            let mut encoder = self
                .device
                .create_command_encoder(&CommandEncoderDescriptor::default());
            {
                let mut pass = encoder.begin_compute_pass(&ComputePassDescriptor::default());
                pass.set_pipeline(&self.pipeline);
                pass.set_bind_group(0, &self.group, &[]);
                pass.dispatch_workgroups((rays.len() as u32).div_ceil(WORKGROUP), 1, 1);
            }
            encoder.copy_buffer_to_buffer(&self.contacts, 0, &self.staging, 0, bytes);
            self.readback(encoder, &self.staging, bytes, |data| {
                bytemuck::cast_slice::<_, Contact>(data)
                    .iter()
                    .map(|contact| self.decode(contact))
                    .collect()
            })
        })
    }

    fn wait(&self, submission: SubmissionIndex) -> Result<(), String> {
        self.device
            .poll(PollType::Wait {
                submission_index: Some(submission),
                timeout: Some(Duration::from_secs(20)),
            })
            .map_err(|e| format!("GPU computation stopped: {e}"))?;
        Ok(())
    }

    fn readback<T>(
        &self,
        encoder: CommandEncoder,
        staging: &Buffer,
        bytes: u64,
        read: impl FnOnce(&[u8]) -> Result<T, String>,
    ) -> Result<T, String> {
        let submission = self.queue.submit([encoder.finish()]);
        let slice = staging.slice(..bytes);
        let (send, receive) = std::sync::mpsc::channel();
        slice.map_async(MapMode::Read, move |status| {
            // The receiver may have left after a timeout or device loss.
            let _ = send.send(status);
        });
        self.wait(submission)?;
        receive
            .try_recv()
            .map_err(|e| format!("GPU readback callback missing: {e}"))?
            .map_err(|e| format!("GPU readback failed: {e}"))?;
        let result = slice
            .get_mapped_range()
            .map_err(|e| e.to_string())
            .and_then(|data| read(&data));
        staging.unmap();
        result
    }

    fn decode(&self, contact: &Contact) -> Result<Intersection, String> {
        if contact.object == u32::MAX {
            return Ok(None);
        }
        let object = contact.object as usize;
        let point = SurfacePoint {
            face: contact.face,
            position: contact.position.into(),
            barycentric: contact.weights.into(),
        };
        if self
            .face_counts
            .get(object)
            .is_none_or(|&count| point.face as usize >= count)
            || !point.position.is_finite()
            || !point.barycentric.is_finite()
            || point.barycentric.min_element() < 0.
            || (point.barycentric.element_sum() - 1.0).abs() > 1e-5
        {
            return Err("GPU returned an invalid surface intersection".into());
        }
        Ok(Some((object, point)))
    }
}
