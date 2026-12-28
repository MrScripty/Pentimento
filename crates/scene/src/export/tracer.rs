//! Offline CPU sampling of the geometry and texture pixels used for export.
//! Paths use metres in world space, and linear light until the PNG conversion.
use super::*;
use crate::look::illumination::Illumination;
use serde::{Deserialize, Serialize};
use std::f32::consts::{PI, TAU};
pub(crate) mod indirect;
#[cfg(all(feature = "agent", not(target_arch = "wasm32")))]
pub(crate) use indirect::probe;
mod shot;
mod surface;
mod tone;
pub use shot::OfflineRender;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) use shot::Snapshot;

/// Pinhole camera and deterministic sampling controls. Vertical FOV in degrees.
/// A bounce count of zero includes direct illumination at the first hit.
#[cfg_attr(feature = "agent", derive(schemars::JsonSchema))]
#[derive(Clone, Debug, Serialize, Deserialize)]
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
            seconds: 0.,
        }
    }
}

struct Geometry {
    surface: painting::RayMesh,
    normals: Vec<Vec3>,
    colors: Vec<[f32; 4]>,
    material: usize,
}

struct Hit {
    position: Vec3,
    normal: Vec3,
    entering: bool,
    opacity: f32,
    two_sided: bool,
    occlusion: f32,
    ior: f32,
    glass: f32,
    coat: f32,
    sheen: f32,
    color: Vec3,
    emission: Vec3,
    metallic: f32,
    roughness: f32,
}

struct Studio {
    objects: Vec<Geometry>,
    index: painting::RayIndex,
    looks: Vec<Look>,
    pictures: Vec<Picture>,
    lights: Illumination,
}

impl Studio {
    fn new(mut scene: Scene, lights: Illumination) -> Result<Self, String> {
        #[cfg(feature = "mesh_painting")]
        scene.make_shapes()?;
        let mut objects = Vec::new();
        for piece in scene.pieces {
            let transform = piece.place.compute_affine();
            let normal_matrix = transform.matrix3.inverse().transpose();
            let positions: Vec<_> = piece
                .positions
                .iter()
                .map(|p| transform.transform_point3(Vec3::from(*p)))
                .collect();
            let normals = piece
                .normals
                .iter()
                .map(|n| (normal_matrix * Vec3::from(*n)).normalize_or_zero())
                .collect();
            let surface = painting::RayMesh::new(
                positions,
                piece
                    .indices
                    .chunks_exact(3)
                    .map(|v| [v[0], v[1], v[2]])
                    .collect(),
                piece.uvs,
            )
            .map_err(|e| format!("Cannot trace {}: {e:?}", piece.name))?;
            objects.push(Geometry {
                surface,
                normals,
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
            index,
            objects,
            lights,
            pictures: scene.pictures,
            looks: scene.looks,
        })
    }

    fn trace(
        &self,
        mut origin: Vec3,
        mut dir: Vec3,
        bounces: u32,
        transparent: bool,
        random: &mut Random,
    ) -> Vec4 {
        let mut radiance = Vec3::ZERO;
        let mut throughput = Vec3::ONE;
        for depth in 0..=bounces {
            let nearest = self.visible(origin, dir, random);
            if depth == 0 && transparent && nearest.is_none() {
                return Vec4::ZERO;
            }
            if depth == 0 {
                let distance = nearest
                    .as_ref()
                    .map_or(f32::INFINITY, |hit| hit.position.distance(origin));
                let (keep, haze) = self.lights.through_medium(dir, distance);
                radiance += haze;
                throughput *= keep;
            }
            let Some(hit) = nearest else {
                radiance += throughput * self.lights.environment(dir, depth == 0, random.pair());
                break;
            };
            radiance += throughput * hit.emission;
            let offset = hit.normal * (1e-5 * hit.position.abs().max_element().max(1.));
            origin = hit.position + offset;
            let facing = (-dir.dot(hit.normal)).clamp(0.0, 1.0);
            let f0 = ((hit.ior - 1.) / (hit.ior + 1.)).powi(2);
            let fresnel = f0 + (1. - f0) * (1.0 - facing).powi(5);
            for light in &self.lights.sources {
                let Some(light) = light.sample(origin, random.pair()) else {
                    continue;
                };
                let incoming = light.direction;
                let cosine = incoming.dot(hit.normal);
                if cosine <= 0. {
                    continue;
                }
                let transmission = if light.shadows {
                    self.transmission(origin, incoming, light.distance)
                } else {
                    Vec3::ONE
                };
                if transmission == Vec3::ZERO {
                    continue;
                }
                let halfway = (incoming - dir).normalize_or_zero();
                let exponent = (2. / hit.roughness.max(0.03).powi(2) - 2.).max(1.);
                let specular =
                    hit.normal.dot(halfway).max(0.).powf(exponent) * (exponent + 2.) / (8. * PI);
                let reflectance = Vec3::splat(0.04).lerp(hit.color, hit.metallic);
                let fibers = hit.color.sqrt() * hit.sheen * (1. - facing).powi(2);
                let body = (hit.color * (1. - hit.metallic) + fibers) * (1. - hit.glass) / PI;
                let varnish = hit.normal.dot(halfway).max(0.).powi(136) * (138. / (8. * PI));
                let brdf = (body + reflectance * specular) * (1. - hit.coat * fresnel)
                    + Vec3::splat(hit.coat * fresnel * varnish);
                radiance += throughput * brdf * light.irradiance * cosine * transmission;
            }
            if depth == bounces {
                break;
            }
            throughput *= hit.occlusion;
            if hit.glass > 0.0 && random.next() < hit.glass {
                let eta = if hit.entering { 1.0 / hit.ior } else { hit.ior };
                let transmitted = dir.refract(hit.normal, eta);
                if transmitted == Vec3::ZERO || random.next() < fresnel {
                    dir = dir.reflect(hit.normal);
                } else {
                    dir = transmitted.normalize();
                    origin = hit.position - offset;
                    if hit.entering {
                        throughput *= hit.color;
                    }
                }
            } else if hit.coat > 0.0 && random.next() < hit.coat * fresnel {
                dir = dir.reflect(hit.normal);
            } else {
                let diffuse = random.cosine_hemisphere(hit.normal);
                dir = if random.next() < hit.metallic {
                    dir.reflect(hit.normal)
                        .lerp(diffuse, hit.roughness.powi(2))
                        .normalize_or_zero()
                } else {
                    diffuse
                };
                throughput *= hit.color;
            }
            if depth >= 3 {
                let keep = throughput.max_element().clamp(0.05, 0.95);
                if random.next() >= keep {
                    break;
                }
                throughput /= keep;
            }
        }
        radiance.extend(1.)
    }
}

struct Random(u64);
impl Random {
    fn next(&mut self) -> f32 {
        self.0 = self.0.wrapping_add(0x9e3779b97f4a7c15);
        let mut x = self.0;
        x = (x ^ (x >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
        x = (x ^ (x >> 27)).wrapping_mul(0x94d049bb133111eb);
        ((x ^ (x >> 31)) >> 40) as f32 / 16777216.
    }

    fn pair(&mut self) -> Vec2 {
        Vec2::new(self.next(), self.next())
    }

    fn cosine_hemisphere(&mut self, n: Vec3) -> Vec3 {
        let (a, b) = n.any_orthonormal_pair();
        let (s, c) = (TAU * self.next()).sin_cos();
        let r = self.next();
        n * (1. - r).sqrt() + (a * c + b * s) * r.sqrt()
    }
}
