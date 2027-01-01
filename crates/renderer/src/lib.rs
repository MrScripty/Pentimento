//! Standalone path tracing. Prepare meshes and lights once with [Renderer],
//! then render independent [Job]s on the CPU or a hardware compute adapter.
//! The renderer does not open project files, textures, windows or output paths.
#![forbid(unsafe_code)]
use glam::{Vec2, Vec3, Vec4};
use serde::{Deserialize, Serialize};
use std::f32::consts::{PI, TAU};

pub use color::{ColorSpace, DisplayLut};
use pentimento_color as color;
mod input;
pub use input::*;
pub mod encoding;
mod probes;
pub use probes::{ProbeRandom, ProbeSample, ProbeScene};
#[cfg(not(target_arch = "wasm32"))]
pub mod agent;
pub const GPU_ENABLED: bool = cfg!(all(feature = "gpu", not(target_arch = "wasm32")));
#[cfg(not(target_arch = "wasm32"))]
const MAX_RAYS: usize = 65536;
#[cfg(not(target_arch = "wasm32"))]
mod bake;
#[cfg(not(target_arch = "wasm32"))]
pub use bake::{
    AtlasLayout, AtlasMode, AtlasObject, AtlasSettings, BakeSettings, BakedLightGroup,
    BakedLightmap,
};
#[cfg(not(target_arch = "wasm32"))]
mod cryptomatte;
#[cfg(not(target_arch = "wasm32"))]
mod display;
#[cfg(not(target_arch = "wasm32"))]
pub use shot::native::lightmap::{FrameLightmap, LightGroup, LightMix};
mod below;
mod bsdf;
mod direct;
mod emitter;
mod environment;
#[cfg(all(feature = "gpu", not(target_arch = "wasm32")))]
mod gpu;
#[cfg(not(target_arch = "wasm32"))]
mod materialx;
#[cfg(not(target_arch = "wasm32"))]
pub use materialx::{GeometryProperty, MaterialImage, MaterialX, MaterialXLight};
mod shot;
mod surface;
mod tone;
#[cfg(not(target_arch = "wasm32"))]
mod volume;
#[cfg(all(feature = "gpu", not(target_arch = "wasm32")))]
pub use gpu::path::prepare_gpu;
#[cfg(all(feature = "gpu", not(target_arch = "wasm32")))]
pub use shot::native::GpuProgressive;
#[cfg(not(target_arch = "wasm32"))]
pub use shot::native::{
    Frame, Job, OutputFormat, Pass, Progress, Progressive, RenderDevice, RenderReport, Renderer,
};
pub use shot::{Crop, OfflineRender, Stance, View};
mod sampling;
use sampling::Random;
pub use sampling::Sampler;
pub use tone::ToneMapping;

/// Pinhole camera and deterministic sampling controls. Vertical FOV in degrees.
/// A bounce count of zero includes direct illumination at the first hit.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct RenderSettings {
    pub width: u32,
    pub height: u32,
    pub eye: [f32; 3],
    pub target: [f32; 3],
    pub vertical_fov: f32,
    pub samples: u32,
    pub bounces: u32,
    pub seed: u32,
    pub exposure: f32,
    /// Exclude the background from primary rays. Reflections still see it.
    pub transparent: bool,
    /// Denoise after tracing, with the same row budget as incremental rendering.
    pub denoise: bool,
    /// Sample moving light patterns at this time, in seconds.
    pub seconds: f32,
}

impl Default for RenderSettings {
    fn default() -> Self {
        Self {
            width: 512,
            height: 512,
            eye: [1.4, 1.0, 2.0],
            target: [0.; 3],
            vertical_fov: 38.,
            samples: 8,
            bounces: 3,
            seed: 1,
            exposure: 1.,
            transparent: false,
            denoise: true,
            seconds: 0.,
        }
    }
}

struct Geometry {
    index: u32,
    #[cfg(not(target_arch = "wasm32"))]
    id: u64,
    #[cfg(not(target_arch = "wasm32"))]
    name: String,
    #[cfg(not(target_arch = "wasm32"))]
    materialx: Option<MaterialX>,
    #[cfg(not(target_arch = "wasm32"))]
    world_from_local: glam::Affine3A,
    /// The same at later moments while the shutter is open.
    #[cfg(not(target_arch = "wasm32"))]
    later_frames: Vec<glam::Affine3A>,
    #[cfg(not(target_arch = "wasm32"))]
    seconds: f32,
    surface: painting::RayMesh,
    normals: Vec<Vec3>,
    /// For each of the later places of the surface.
    later_normals: Vec<Vec<Vec3>>,
    colors: Vec<[f32; 4]>,
    material: usize,
}

#[derive(Clone)]
struct Hit {
    /// When it was hit, from zero as the shutter opens to one.
    moment: f32,
    diffuse_bsdf: Option<bsdf::Diffuse>,
    object: u32,
    sheet: (f32, Vec3),
    below: Option<below::Below>,
    /// Geometric normal towards the incident ray, scaled to clear the triangle.
    offset_normal: Vec3,
    light_cosine: f32,
    unlit: bool,
    position: Vec3,
    normal: Vec3,
    entering: bool,
    opacity: f32,
    two_sided: bool,
    occlusion: f32,
    ior: f32,
    dielectric_f0: Vec3,
    transmission_color: Vec3,
    coat_roughness: f32,
    glass: f32,
    coat: f32,
    sheen: f32,
    /// Only MaterialX graphs have these. The first is what the chosen surface of a mixture
    /// counts for.
    share: Vec3,
    fuzz: Option<bsdf::Fuzz>,
    /// Glass that lets light through but mirrors none.
    clear: bool,
    /// Glass at some places and something else at others, so light can come in through one
    /// and leave through the other.
    patchy: bool,
    color: Vec3,
    emission: Vec3,
    metallic: f32,
    /// That of a stretched highlight has the same area.
    roughness: f32,
    stretch: Option<bsdf::Stretch>,
    film: Option<bsdf::Film>,
    /// How far glass spreads the colors.
    dispersion: f32,
}

/// Vertices and normals of a mesh in the world.
fn placed(
    transform: glam::Affine3A,
    shape: &[[f32; 3]],
    normals: &[[f32; 3]],
    faces: &[[u32; 3]],
) -> (Vec<Vec3>, Vec<Vec3>) {
    let normal_matrix = transform.matrix3.inverse().transpose();
    let positions: Vec<_> = shape
        .iter()
        .map(|p| transform.transform_point3(Vec3::from(*p)))
        .collect();
    let turned = |n: Vec3| (normal_matrix * n).normalize_or_zero();
    if !normals.is_empty() {
        let normals = normals.iter().map(|n| turned(Vec3::from(*n)));
        return (positions, normals.collect());
    }
    let mut sums = vec![Vec3::ZERO; positions.len()];
    for &face in faces {
        // Generate in local space so mirrored transforms preserve
        // the same inside/outside convention as supplied normals.
        let [a, b, c] = face.map(|v| Vec3::from(shape[v as usize]));
        let n = (b - a).cross(c - a);
        for i in face {
            sums[i as usize] += n;
        }
    }
    (positions, sums.into_iter().map(turned).collect())
}

struct Studio {
    #[cfg(not(target_arch = "wasm32"))]
    volumes: volume::Volumes,
    emitters: emitter::Emitters,
    environment: environment::EnvironmentSampler,
    objects: Vec<Geometry>,
    index: painting::RayIndex,
    materials: Vec<Material>,
    textures: Vec<Texture>,
    lights: Box<dyn Lighting>,
    working_space: ColorSpace,
}

impl Studio {
    #[cfg(target_arch = "wasm32")]
    fn volume_pass(&self, _origin: Vec3, _dir: Vec3, _distance: f32) -> Vec3 {
        Vec3::ONE
    }

    #[cfg(test)]
    fn new(scene: Scene, lights: impl Lighting + 'static) -> Result<Self, String> {
        Self::prepare(scene, lights, ColorSpace::Rec709)
    }

    fn prepare(
        scene: Scene,
        lights: impl Lighting + 'static,
        working_space: ColorSpace,
    ) -> Result<Self, String> {
        if working_space == ColorSpace::Aces2065_1 {
            return Err(
                "Choose rec709 or acescg for transport. AP0 is available for EXR output.".into(),
            );
        }
        scene.validate()?;
        lights.validate()?;
        let mut objects = Vec::with_capacity(scene.meshes.len());
        for piece in scene.meshes {
            let transform = piece.transform;
            let faces = piece.indices.as_chunks::<3>().0.to_vec();
            let (positions, normals) = placed(transform, &piece.positions, &piece.normals, &faces);
            let mut later = Vec::with_capacity(piece.moves.len());
            let mut later_normals = Vec::with_capacity(piece.moves.len());
            for step in &piece.moves {
                let (shape, normals) = if step.positions.is_empty() {
                    (&piece.positions, &piece.normals)
                } else {
                    (&step.positions, &step.normals)
                };
                let (positions, normals) = placed(step.transform, shape, normals, &faces);
                later.push(positions);
                later_normals.push(normals);
            }
            let surface = painting::RayMesh::moving(positions, later, faces, piece.uvs)
                .map_err(|e| format!("Cannot trace {}: {e:?}", piece.name))?;
            objects.push(Geometry {
                index: objects.len() as u32,
                #[cfg(not(target_arch = "wasm32"))]
                id: piece.id,
                #[cfg(not(target_arch = "wasm32"))]
                name: piece.name,
                #[cfg(not(target_arch = "wasm32"))]
                materialx: None,
                #[cfg(not(target_arch = "wasm32"))]
                world_from_local: transform,
                #[cfg(not(target_arch = "wasm32"))]
                later_frames: piece.moves.iter().map(|step| step.transform).collect(),
                #[cfg(not(target_arch = "wasm32"))]
                seconds: 0.,
                surface,
                normals,
                later_normals,
                colors: piece.colors,
                material: piece.material,
            });
        }
        let bounds = objects
            .iter()
            .map(|object| object.surface.bounds())
            .collect::<Vec<_>>();
        let index =
            painting::RayIndex::new(&bounds).map_err(|e| format!("Invalid render bounds: {e}"))?;
        Ok(Self {
            #[cfg(not(target_arch = "wasm32"))]
            volumes: Default::default(),
            emitters: Default::default(),
            environment: Default::default(),
            index,
            objects,
            lights: Box::new(lights),
            working_space,
            textures: scene.textures,
            materials: scene.materials,
        })
    }

    fn prepare_lights(&mut self) -> Result<(), String> {
        self.emitters = emitter::Emitters::new(self)?;
        self.environment = environment::EnvironmentSampler::new(self.lights.as_ref());
        Ok(())
    }

    /// Whether anything moves while the shutter is open.
    fn moves(&self) -> bool {
        self.objects.iter().any(|o| !o.surface.later().is_empty())
    }

    fn sky(&self, dir: Vec3, primary: bool, jitter: Vec2) -> Vec3 {
        self.working_space.from_rec709() * self.lights.environment(dir, primary, jitter)
    }
}

struct Connection {
    origin: Vec3,
    sample: LightSample,
    radiance: Vec3,
    #[cfg(not(target_arch = "wasm32"))]
    diffuse: Vec3,
}

impl Hit {
    fn set_geometry(&mut self, [a, b, c]: [Vec3; 3], w: Vec3, dir: Vec3) {
        let face = (b - a).cross(c - a).try_normalize().unwrap_or(self.normal);
        let facing = face.dot(dir);
        let normal = if facing > 0. { -face } else { face };
        self.light_cosine = facing.abs();
        // Project the rounding error of the barycentric reconstruction onto
        // the face normal. A large translation parallel to a sheet must not
        // make rays jump across a nearby sheet. Keep a small floor at zero.
        let scale = a.abs() * w.x + b.abs() * w.y + c.abs() * w.z;
        let distance = (4. * f32::EPSILON * normal.abs().dot(scale)).max(1e-7);
        self.offset_normal = normal * distance;
    }

    fn reflects(&self, dir: Vec3) -> bool {
        dir.dot(self.normal) > 0. && dir.dot(self.offset_normal) > 0.
    }

    fn continuation_origin(&self, dir: Vec3) -> Option<Vec3> {
        // Reject a reflection that travels under the physical surface, or
        // a refraction that never crossed it, even if a normal map allows it.
        let side = dir.dot(self.normal).signum();
        (dir.dot(self.offset_normal) * side > 0.)
            .then_some(self.position + side * self.offset_normal)
    }
}

/// A random stream travels with its path, even when GPU batches compact
/// surviving rays after a bounce. Only intersection varies by device.
struct LightPath {
    #[cfg(not(target_arch = "wasm32"))]
    medium_seed: u64,
    #[cfg(not(target_arch = "wasm32"))]
    recording: Option<Box<shot::native::lightmap::Recording>>,
    plain: Vec3,
    sharp: bool,
    glass: bsdf::Glass,
    before: f32,
    entry: Option<below::Entry>,
    reflection_pdf: f32,
    /// See [Hit::moment].
    moment: f32,
    origin: Vec3,
    dir: Vec3,
    random: Random,
    throughput: Vec3,
    radiance: Vec3,
    depth: u32,
    alpha: f32,
}

impl LightPath {
    fn new(origin: Vec3, dir: Vec3, random: Random) -> Self {
        Self {
            #[cfg(not(target_arch = "wasm32"))]
            medium_seed: random.seed(),
            origin,
            dir,
            random,
            #[cfg(not(target_arch = "wasm32"))]
            recording: None,
            reflection_pdf: 0.,
            moment: 0.,
            depth: 0,
            throughput: Vec3::ONE,
            radiance: Vec3::ZERO,
            alpha: 1.,
            sharp: true,
            glass: bsdf::Glass::default(),
            before: 0.,
            plain: Vec3::ZERO,
            entry: None,
        }
    }
    #[cfg(not(target_arch = "wasm32"))]
    fn indirect(origin: Vec3, dir: Vec3, random: Random) -> Self {
        Self {
            sharp: false,
            ..Self::new(origin, dir, random)
        }
    }

    fn prepare_entry(&mut self, studio: &Studio, hit: &Hit) {
        self.entry = hit
            .below
            .as_ref()
            .and_then(|below| studio.entry(hit, below, &mut self.random));
    }

    fn result(&self) -> Vec4 {
        self.radiance.extend(self.alpha)
    }

    fn bounce(
        &mut self,
        studio: &Studio,
        settings: &RenderSettings,
        nearest: Option<&Hit>,
    ) -> bool {
        let primary = self.depth == 0 && self.sharp;
        let distance = nearest.map_or(f32::INFINITY, |hit| hit.position.distance(self.origin));
        let to_working = studio.working_space.from_rec709();
        if primary {
            // Composite the premultiplied camera-only foreground exactly once.
            let canvas = studio.lights.canvas(self.origin, self.dir, distance);
            self.radiance = to_working * canvas.truncate();
            #[cfg(not(target_arch = "wasm32"))]
            if let Some(rec) = &mut self.recording {
                rec.fixed(self.radiance);
                if let Some(hit) = nearest {
                    rec.surface(hit);
                }
            }
            self.throughput *= 1. - canvas.w;
            if settings.transparent && nearest.is_none() {
                self.alpha = canvas.w;
                #[cfg(not(target_arch = "wasm32"))]
                if studio.volumes.active() {
                    let keep = self.medium_segment(studio, distance);
                    let rgb = studio.working_space.transform_to(ColorSpace::Rec709) * keep;
                    let visibility = rgb.dot(Vec3::new(0.2126, 0.7152, 0.0722)).clamp(0., 1.);
                    self.alpha += (1. - canvas.w) * (1. - visibility);
                }
                self.plain = self.radiance;
                return false;
            }
        }
        if self.sharp && !self.glass.inside() {
            let (keep, haze) = studio
                .lights
                .medium_segment(self.dir, self.before, distance);
            self.before += distance;
            let fog = self.throughput * (to_working * haze);
            self.radiance += fog;
            #[cfg(not(target_arch = "wasm32"))]
            if let Some(rec) = &mut self.recording {
                rec.fixed(fog);
            }
            self.throughput *= to_working * keep;
        }
        #[cfg(not(target_arch = "wasm32"))]
        if studio.volumes.active() {
            self.medium_segment(studio, distance);
        }
        let Some(hit) = nearest else {
            let sky = self.throughput
                * studio.environment.weight(self.dir, self.reflection_pdf)
                * studio.sky(self.dir, primary, self.random.pair());
            self.radiance += sky;
            #[cfg(not(target_arch = "wasm32"))]
            if let Some(rec) = &mut self.recording {
                rec.environment(self.depth, sky);
            }
            if primary {
                self.plain = self.radiance;
            }
            return false;
        };
        let emission =
            self.throughput * studio.mesh_emission(hit, self.origin, self.reflection_pdf);
        self.radiance += emission;
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(rec) = &mut self.recording {
            rec.emission(self.depth, emission);
        }
        if primary {
            self.plain = self.radiance;
        }
        if hit.unlit {
            return false;
        }
        let boundary = hit;
        let relative = self.glass.relative(boundary);
        let hit = relative.as_ref().unwrap_or(boundary);
        let offset = hit.offset_normal;
        let view = -self.dir;
        self.prepare_entry(studio, hit);
        let direct = studio.direct(hit, self);
        let (mesh, _matte_mesh) = studio.mesh_light(
            hit,
            hit.position + offset,
            view,
            &mut self.random,
            self.depth < settings.bounces,
        );
        let (environment, _matte_sky) = studio.sample_environment(
            hit,
            hit.position + offset,
            view,
            &mut self.random,
            self.depth < settings.bounces,
        );
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(rec) = &mut self.recording {
            rec.connect(self.depth, self.throughput);
            rec.reflected(
                1,
                self.depth,
                self.throughput * mesh,
                self.throughput * _matte_mesh,
            );
            rec.reflected(
                0,
                self.depth,
                self.throughput * environment,
                self.throughput * _matte_sky,
            );
        }
        self.radiance += self.throughput * (direct + mesh + environment);
        if self.depth == settings.bounces {
            return false;
        }
        // Each wave has its own way through glass. A path takes one on the first crossing.
        let wave = (hit.dispersion > 0. && hit.dielectric_boundary())
            .then(|| self.glass.wave.unwrap_or_else(|| self.random.next()));
        let scattered = match wave {
            None => hit.scatter_event(view, &mut self.random),
            Some(wave) => Hit {
                ior: hit.ior * bsdf::spread(boundary.ior, hit.dispersion, wave),
                ..hit.clone()
            }
            .scatter_event(view, &mut self.random),
        };
        let Some((mut dir, mut weight, sharp, body)) = scattered else {
            return false;
        };
        let Some(mut origin) = hit.continuation_origin(dir) else {
            return false;
        };
        self.reflection_pdf = hit.reflection_pdf(view, dir);
        self.sharp &= sharp;
        // Transmission through glass is sharp even for a sampled rough
        // facet. Thin-sheet transmission is diffuse and only crosses a solid with glass
        // beside the sheet.
        if (sharp || hit.patchy) && dir.dot(hit.normal) < 0. {
            self.glass.cross(boundary);
            if sharp
                && self.glass.wave.is_none()
                && let Some(wave) = wave
            {
                weight *= bsdf::hue(wave);
                self.glass.wave = Some(wave);
            }
        }
        if body
            && let Some(below) = &hit.below
            && self.random.next() < below.share
        {
            let Some(entry) = self.entry.take() else {
                return false;
            };
            weight *= entry.keep;
            dir = self.random.cosine_hemisphere(entry.normal);
            origin = entry.position + entry.normal * hit.offset_normal.length();
            // No matching direct sample originates at the displaced point.
            self.reflection_pdf = 0.;
        }
        #[cfg(not(target_arch = "wasm32"))]
        if primary && let Some(rec) = &mut self.recording {
            rec.first_bounce(body, dir.dot(hit.normal) < 0.);
        }
        self.dir = dir;
        self.origin = origin;
        self.throughput *= weight * hit.occlusion;
        if self.throughput.max_element() <= 0. {
            return false;
        }
        if self.depth >= 3 {
            let keep = self.throughput.max_element().clamp(0.05, 0.95);
            if self.random.next() >= keep {
                return false;
            }
            self.throughput /= keep;
        }
        self.depth += 1;
        true
    }
}
