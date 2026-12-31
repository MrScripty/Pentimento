//! Explicit resident GPU transport. Scene buffers live on the same
//! hardware device as the BVH. The host schedules bounded batches and
//! converts the final film to the requested output gamut in one readback.
use super::*;
use crate::{AlphaMode, Job, Light, Lighting, Lights};
use glam::Vec4;

mod maps;
#[cfg(test)]
mod tests;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Model {
    Lambertian,
    Ggx,
}

impl Model {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Lambertian => "Lambertian",
            Self::Ggx => "GGX",
        }
    }
}

const TILE: u32 = 8;
const MAX_LIGHTS: usize = 32;
// The shader's Media stack holds one index per transmitted continuation.
const MAX_BOUNCES: u32 = 16;
const SHADOW_LIMIT: u32 = 64;
// Bound a submission by nominal ray count, including shadow rays, to
// provide cancellation points even for a one-row, high-sample image.
const RAY_BUDGET: u32 = 4 * 1024 * 1024;

/// Capture the concrete light type before trait erasure. A generic lighting
/// callback can represent arbitrary environments and participating media.
pub(crate) fn lights(source: &(impl Lighting + 'static)) -> Result<Lights, &'static str> {
    let lights = (source as &dyn std::any::Any)
        .downcast_ref::<Lights>()
        .ok_or("Resident GPU tracing requires built-in Lights")?;
    if lights.sources.len() > MAX_LIGHTS {
        return Err("Resident GPU tracing supports at most 32 lights");
    }
    if !lights
        .sources
        .iter()
        .all(|source| matches!(source, Light::Point { .. } | Light::Directional { .. }))
    {
        return Err("Resident GPU tracing supports only point and directional lights");
    }
    Ok(lights.clone())
}

pub(crate) fn validate(studio: &Studio, options: &Job, model: Model) -> Result<(), String> {
    if options.settings.bounces > MAX_BOUNCES {
        return Err(format!(
            "Resident {} tracing supports at most 16 bounces",
            model.label()
        ));
    }
    if options.noise_threshold.is_some() || options.passes || options.settings.denoise {
        return Err(format!(
            "Resident {} tracing requires fixed sampling without saved denoising or extra passes",
            model.label()
        ));
    }
    for object in &studio.objects {
        let m = &studio.materials[object.material];
        if m.base_texture.is_some() && object.surface.face_uvs(0).is_none() {
            return Err(format!(
                "Object {} needs UVs for its resident base texture",
                object.id
            ));
        }
        if m.transmission > 0. && !m.ior.powi(2).is_finite() {
            return Err(format!("Object {} has an unsupported glass IOR", object.id));
        }
        let maps = [
            m.normal_texture,
            m.surface_texture,
            m.occlusion_texture,
            m.emission_texture,
            m.reflectance_texture,
            m.finish_texture,
            m.body.amounts_texture,
            m.body.far_color_texture,
        ];
        if object.materialx.is_some()
            || !object.colors.is_empty()
            || maps.iter().any(Option::is_some)
            || m.body.reach_texture.is_some()
            || m.unlit
            || !matches!(m.alpha_mode, AlphaMode::Opaque)
            || (model == Model::Lambertian
                && (m.dielectric_f0 != [0.; 3] || m.metallic != 0. || m.transmission != 0.))
            || m.emission != [0.; 3]
            || [
                m.coat,
                m.finish_coat,
                m.glow,
                m.sheen,
                m.body.scatter,
                m.body.glow,
                m.body.through,
            ]
            .into_iter()
            .any(|v| v != 0.)
        {
            if model == Model::Ggx {
                return Err(format!(
                    "Object {} requires GGX with opaque alpha and no emission, coat, sheen, subsurface, vertex colors, MaterialX or maps other than base color",
                    object.id
                ));
            }
            return Err(format!(
                "Object {} requires an opaque Lambertian material with dielectric_f0 [0,0,0], no emission, vertex colors, MaterialX or maps other than base color",
                object.id
            ));
        }
    }
    Ok(())
}

pub(crate) struct Camera {
    pub model: Model,
    pub eye: Vec3,
    pub forward: Vec3,
    pub right: Vec3,
    pub up: Vec3,
    pub scale: f32,
    pub aperture: f32,
    pub focus: f32,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Params {
    eye: [f32; 3],
    scale: f32,
    forward: [f32; 3],
    aperture: f32,
    right: [f32; 3],
    focus: f32,
    up: [f32; 3],
    transparent: u32,
    sky: [f32; 3],
    light_count: u32,
    size: [u32; 2],
    seed: u32,
    bounces: u32,
    row: u32,
    rows: u32,
    first: u32,
    count: u32,
    samples: u32,
    filter_enabled: u32,
    padding: [u32; 2],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Pigment {
    color: [f32; 3],
    first_face: u32,
    map: maps::Map,
    f0: [f32; 3],
    roughness: f32,
    metallic: f32,
    glass: f32,
    ior: f32,
    padding: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Lamp {
    vector: [f32; 3],
    point: u32,
    energy: [f32; 3],
    shadows: u32,
}

type Normals = [[f32; 4]; 3];

pub(super) struct Transport {
    model: Model,
    shadow_steps: u32,
    pipeline: ComputePipeline,
    pigments: Buffer,
    normals: Buffer,
    lamps: Buffer,
    maps: Buffer,
    params: Buffer,
}

fn bytes<T>(count: usize, limits: &Limits) -> Result<u64, String> {
    let bytes = count
        .max(1)
        .checked_mul(size_of::<T>())
        .ok_or("Resident GPU buffer size overflow")?;
    if count > u32::MAX as usize
        || bytes > isize::MAX as usize
        || bytes as u64
            > limits
                .max_storage_buffer_binding_size
                .min(limits.max_buffer_size)
    {
        return Err("The resident GPU scene or film exceeds the device storage limit".into());
    }
    Ok(bytes as u64)
}

fn pack<T: Pod>(count: usize) -> Result<Vec<T>, String> {
    let mut v = Vec::new();
    v.try_reserve_exact(count.max(1))
        .map_err(|e| e.to_string())?;
    if count == 0 {
        v.push(T::zeroed());
    }
    Ok(v)
}

impl Transport {
    fn new(
        gpu: &Intersector,
        studio: &Studio,
        lights: &Lights,
        model: Model,
    ) -> Result<Self, String> {
        let device = &gpu.device;
        let limits = device.limits();
        if limits.max_storage_buffers_per_shader_stage < 8
            || limits.max_bindings_per_bind_group < 9
            || limits.max_uniform_buffers_per_shader_stage == 0
            || limits.max_uniform_buffer_binding_size < size_of::<Params>() as u64
            || limits.max_compute_workgroup_size_y < TILE
        {
            return Err("GPU does not support resident GPU bindings or workgroups".into());
        }
        let count = studio
            .objects
            .iter()
            .try_fold(0usize, |n, o| n.checked_add(o.surface.face_count()))
            .ok_or("Resident GPU face count overflow")?;
        let total = bytes::<Normals>(count, &limits)?
            + bytes::<Pigment>(studio.objects.len(), &limits)?
            + bytes::<Lamp>(lights.sources.len(), &limits)?;
        let mut maps = maps::Maps::new(studio, &limits, total, model)?;
        let to_working = studio.working_space.from_rec709();
        let mut pigments = pack(studio.objects.len())?;
        let mut glass_faces = 0u32;
        let mut normals = pack::<Normals>(count)?;
        for object in &studio.objects {
            let material = &studio.materials[object.material];
            if material.transmission > 0. && material.metallic < 1. {
                glass_faces = glass_faces
                    .saturating_add(object.surface.face_count() as u32)
                    .min(SHADOW_LIMIT);
            }
            let f0 = (to_working
                * Vec3::from(material.dielectric_f0)
                * material.body.reflections.powi(2))
            .clamp(Vec3::ZERO, Vec3::ONE);
            let [r, g, b, _] = material.base_color;
            let color = to_working * Vec3::new(r, g, b);
            if !color.is_finite() {
                return Err("Non-finite GPU reflectance".into());
            }
            pigments.push(Pigment {
                color: color.to_array(),
                f0: f0.to_array(),
                roughness: material.roughness,
                metallic: material.metallic,
                glass: material.transmission,
                ior: material.ior,
                padding: 0,
                map: maps.bind(studio, object)?,
                first_face: normals.len() as u32,
            });
            for face in 0..object.surface.face_count() as u32 {
                let [a, b, c] = object.surface.face_positions(face);
                let normal = (b - a).cross(c - a).try_normalize().ok_or_else(|| {
                    format!("Degenerate resident GPU face on object {}", object.id)
                })?;
                let corners = object.surface.render_corners(face);
                normals.push(std::array::from_fn(|i| {
                    object.normals[corners[i] as usize]
                        .extend(normal[i])
                        .to_array()
                }));
            }
        }
        let mut lamps = pack(lights.sources.len())?;
        for source in &lights.sources {
            let (vector, point, color, intensity, shadows) = match *source {
                Light::Point {
                    position,
                    color,
                    intensity,
                    shadows,
                } => (position, 1, color, intensity, shadows),
                Light::Directional {
                    direction,
                    color,
                    intensity,
                    shadows,
                } => (
                    Vec3::from(direction).normalize().to_array(),
                    0,
                    color,
                    intensity,
                    shadows,
                ),
                _ => {
                    return Err(
                        "Resident GPU tracing supports only point and directional lights".into(),
                    );
                }
            };
            let energy = to_working * (Vec3::from(color) * intensity);
            if !energy.is_finite() {
                return Err("Non-finite resident GPU light".into());
            }
            lamps.push(Lamp {
                vector,
                point,
                energy: energy.to_array(),
                shadows: u32::from(shadows),
            });
        }

        let pipeline = checked(device, || {
            let module = device.create_shader_module(ShaderModuleDescriptor {
                label: Some("Resident path transport"),
                source: ShaderSource::Wgsl(
                    concat!(
                        include_str!("intersect.wgsl"),
                        include_str!("resident.wgsl"),
                        include_str!("resident/ggx.wgsl"),
                        include_str!("resident/glass.wgsl")
                    )
                    .into(),
                ),
            });
            Ok(device.create_compute_pipeline(&ComputePipelineDescriptor {
                label: Some("Resident path transport"),
                layout: None,
                module: &module,
                entry_point: Some("integrate"),
                compilation_options: PipelineCompilationOptions {
                    constants: &[
                        ("GGX", f64::from(model == Model::Ggx)),
                        ("GLASS", f64::from(glass_faces > 0)),
                        ("SHADOW_LIMIT", f64::from(SHADOW_LIMIT)),
                    ],
                    ..Default::default()
                },
                cache: None,
            }))
        })?;
        let storage = |label, data: &[u8]| -> Result<Buffer, String> {
            let buffer = checked(device, || {
                Ok(device.create_buffer(&BufferDescriptor {
                    label: Some(label),
                    size: data.len() as u64,
                    usage: BufferUsages::STORAGE | BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                }))
            })?;
            checked(device, || {
                gpu.queue.write_buffer(&buffer, 0, data);
                Ok(buffer)
            })
        };
        let params = checked(device, || {
            Ok(device.create_buffer(&BufferDescriptor {
                label: Some("Resident camera and batch"),
                size: size_of::<Params>() as u64,
                usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }))
        })?;
        let shadow_steps = lamps.iter().map(|lamp| lamp.shadows * glass_faces).sum();
        Ok(Self {
            model,
            shadow_steps,
            pipeline,
            params,
            pigments: storage("Surface pigments", bytemuck::cast_slice(&pigments))?,
            normals: storage("Shading normals", bytemuck::cast_slice(&normals))?,
            lamps: storage("Analytic lights", bytemuck::cast_slice(&lamps))?,
            maps: storage(
                "Surface textures, UVs and GGX coefficients",
                bytemuck::cast_slice(&maps.data),
            )?,
        })
    }
}

impl Intersector {
    pub(crate) fn resident_frame(
        &mut self,
        studio: &Studio,
        lights: &Lights,
        options: &Job,
        camera: Camera,
        pixels: &mut Vec<Vec4>,
        progress: &mut impl FnMut(usize, usize) -> bool,
    ) -> Result<bool, String> {
        let s = &options.settings;
        let limits = self.device.limits();
        let size = bytes::<[f32; 4]>(pixels.len(), &limits)?;
        if s.width.max(s.height).div_ceil(TILE) > limits.max_compute_workgroups_per_dimension {
            return Err("Resident GPU frame exceeds dispatch limits".into());
        }
        let guide_size = if options.denoise {
            self.check_denoise([s.width, s.height])?;
            if pixels.len() > u32::MAX as usize / 3 {
                return Err("Resident GPU statistics exceed shader index range".into());
            }
            bytes::<[[f32; 4]; 3]>(pixels.len(), &limits)?
        } else {
            16
        };
        if self
            .resident
            .as_ref()
            .is_none_or(|scene| scene.model != camera.model)
        {
            self.resident = None;
            self.resident = Some(Transport::new(self, studio, lights, camera.model)?);
        }
        let shader = self
            .resident
            .as_ref()
            .ok_or("Missing resident GPU pipeline")?;
        let device = &self.device;
        let required = if options.denoise { 13 * size } else { 2 * size };
        painting::memory::room_for(required + 16).map_err(|e| e.to_string())?;
        let create = |label, size, usage| {
            device.create_buffer(&BufferDescriptor {
                label: Some(label),
                size,
                usage,
                mapped_at_creation: false,
            })
        };
        let storage = BufferUsages::STORAGE | BufferUsages::COPY_SRC;
        let (film, statistics) = checked(device, || {
            Ok((
                create("Resident camera film", size, storage),
                create("Resident denoising statistics", guide_size, storage),
            ))
        })?;
        let group = checked(device, || {
            Ok(device.create_bind_group(&BindGroupDescriptor {
                label: Some("Resident scene, camera and film"),
                layout: &shader.pipeline.get_bind_group_layout(0),
                entries: &[
                    binding(0, &self.nodes),
                    binding(1, &self.triangles),
                    binding(2, &shader.pigments),
                    binding(3, &shader.normals),
                    binding(4, &shader.lamps),
                    binding(5, &film),
                    binding(6, &shader.params),
                    binding(7, &statistics),
                    binding(8, &shader.maps),
                ],
            }))
        })?;
        let sky = studio.working_space.from_rec709() * Vec3::from(lights.environment);
        if !sky.is_finite() {
            return Err("Non-finite resident GPU environment".into());
        }
        let mut params = Params {
            eye: camera.eye.to_array(),
            scale: camera.scale,
            forward: camera.forward.to_array(),
            aperture: camera.aperture,
            right: camera.right.to_array(),
            focus: camera.focus,
            up: camera.up.to_array(),
            transparent: u32::from(s.transparent),
            sky: sky.to_array(),
            light_count: lights.sources.len() as u32,
            size: [s.width, s.height],
            seed: s.seed,
            bounces: s.bounces,
            row: 0,
            rows: 0,
            first: 0,
            count: 0,
            samples: s.samples,
            filter_enabled: u32::from(options.denoise),
            padding: [0; 2],
        };
        let work = (s.bounces + 1) * (params.light_count + shader.shadow_steps + 2);
        let budget = (RAY_BUDGET / work / s.width).max(1);
        while params.row < s.height {
            params.rows = (s.height - params.row).min(budget);
            let batch = (budget / params.rows).min(64);
            params.first = 0;
            while params.first < s.samples {
                params.count = (s.samples - params.first).min(batch);
                checked(device, || {
                    self.queue
                        .write_buffer(&shader.params, 0, bytemuck::bytes_of(&params));
                    let mut encoder =
                        device.create_command_encoder(&CommandEncoderDescriptor::default());
                    {
                        let mut pass =
                            encoder.begin_compute_pass(&ComputePassDescriptor::default());
                        pass.set_pipeline(&shader.pipeline);
                        pass.set_bind_group(0, &group, &[]);
                        pass.dispatch_workgroups(
                            s.width.div_ceil(TILE),
                            params.rows.div_ceil(TILE),
                            1,
                        );
                    }
                    self.wait(self.queue.submit([encoder.finish()]))
                })?;
                params.first += params.count;
                let rows = params.row as u64
                    + u64::from(params.rows) * u64::from(params.first) / u64::from(s.samples);
                if !progress(rows as usize, s.height as usize) {
                    return Ok(false);
                }
            }
            params.row += params.rows;
        }
        if options.denoise {
            let Some(filtered) = self.filter_frame(
                [s.width, s.height],
                pixels.len(),
                [1, 2, 4],
                super::denoise::Input::Resident {
                    film: &film,
                    statistics: &statistics,
                },
                || progress(s.height as usize, s.height as usize),
            )?
            else {
                return Ok(false);
            };
            *pixels = filtered;
        } else {
            let readback = checked(device, || {
                Ok(create(
                    "Completed camera film",
                    size,
                    BufferUsages::COPY_DST | BufferUsages::MAP_READ,
                ))
            })?;
            checked(device, || {
                let mut encoder =
                    device.create_command_encoder(&CommandEncoderDescriptor::default());
                encoder.copy_buffer_to_buffer(&film, 0, &readback, 0, size);
                self.readback(encoder, &readback, size, |data| {
                    let values: &[[f32; 4]] =
                        bytemuck::try_cast_slice(data).map_err(|e| e.to_string())?;
                    for (pixel, &sample) in pixels.iter_mut().zip(values) {
                        *pixel = Vec4::from_array(sample);
                    }
                    Ok(())
                })
            })?;
        }
        let output = (studio.working_space != options.output_space)
            .then(|| studio.working_space.transform_to(options.output_space));
        for pixel in pixels {
            // Failed paths store a negative alpha untouched by later batches.
            if pixel.w == -1. {
                return Err("Invalid resident glass nesting. Use consistently oriented, non-intersecting shells with one mesh per material boundary".into());
            }
            if pixel.w == -2. {
                return Err(format!(
                    "Resident glass shadow could not advance or exceeded {SHADOW_LIMIT} interfaces"
                ));
            }
            if let Some(transform) = output {
                *pixel = (transform * pixel.truncate()).extend(pixel.w);
            }
            if !pixel.is_finite() || !(0. ..=s.samples as f32).contains(&pixel.w) {
                return Err("Invalid resident GPU camera sample".into());
            }
        }
        Ok(true)
    }
}
