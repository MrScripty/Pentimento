//! Offline CPU sampling of the geometry and texture pixels used for export.
//! Paths use metres in world space, and linear light until the PNG conversion.
use super::*;
use crate::look::illumination::{Illumination, Sample, Source};
use serde::{Deserialize, Serialize};
use std::f32::consts::{PI, TAU};
pub(crate) mod indirect;
#[cfg(all(feature = "agent", not(target_arch = "wasm32")))]
pub(crate) use indirect::probe;
mod below;
mod canvases;
mod grain;
mod lobes;
mod shot;
mod surface;
#[cfg(test)]
mod tests;
mod tone;
use lobes::{Kind, Lobes};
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
    /// Take out what is left of the noise once all paths are traced.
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
    surface: painting::RayMesh,
    normals: Vec<Vec3>,
    colors: Vec<[f32; 4]>,
    material: usize,
}

struct Hit {
    position: Vec3,
    normal: Vec3,
    object: u32,
    entering: bool,
    opacity: f32,
    two_sided: bool,
    occlusion: f32,
    ior: f32,
    glass: f32,
    coat: f32,
    coat_roughness: f32,
    sheen: f32,
    /// Reflections of what is no metal, straight on.
    reflectance: f32,
    /// How much of the light a thin sheet lets through, and in which colour.
    sheet: (f32, Vec3),
    below: Option<below::Below>,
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
    canvases: Vec<canvases::Canvas>,
    /// Light that the camera sees as white.
    unit: f32,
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
            canvases: Vec::new(),
            unit: 1.,
        })
    }

    fn trace(
        &self,
        mut origin: Vec3,
        mut dir: Vec3,
        bounces: u32,
        transparent: bool,
        random: &mut Random,
        mut guide: Option<&mut grain::Guide>,
    ) -> Vec4 {
        let mut radiance = Vec3::ZERO;
        // What the camera ray found by itself.
        let mut plain = Vec3::ZERO;
        let mut throughput = Vec3::ONE;
        // Whether a camera would recognize what a path finds, and whether it is in glass.
        let (mut sharp, mut inside) = (true, false);
        let mut before = 0.;
        let (camera, mut met) = ((origin, dir), f32::INFINITY);
        for depth in 0..=bounces {
            let nearest = self.visible(origin, dir, random);
            if depth == 0 {
                if let Some(hit) = &nearest {
                    met = hit.position.distance(origin);
                } else if transparent {
                    let seen = canvases::over(&self.canvases, camera, met, self.unit, Vec4::ZERO);
                    if let Some(guide) = guide {
                        guide.add(seen.truncate(), seen.truncate());
                    }
                    return seen;
                }
            }
            // Lamps and surroundings light a scene as if there were no water or haze, as in
            // the viewport. It lies before what is seen, also in mirrors and through glass.
            if sharp && !inside {
                let distance = nearest
                    .as_ref()
                    .map_or(f32::INFINITY, |hit| hit.position.distance(origin));
                let (keep, haze) = self.lights.through_medium(dir, before, distance);
                before += distance;
                radiance += throughput * haze;
                throughput *= keep;
            }
            let Some(hit) = nearest else {
                radiance += throughput * self.lights.environment(dir, depth == 0, random.pair());
                if depth == 0 {
                    plain = radiance;
                }
                break;
            };
            radiance += throughput * hit.emission;
            let view = -dir;
            let facing = view.dot(hit.normal).clamp(1e-3, 1.0);
            let lobes = hit.lobes(facing, !sharp);
            if depth == 0 {
                plain = radiance;
                if let Some(guide) = &mut guide {
                    guide.color += throughput * lobes.all(facing).lerp(Vec3::ONE, hit.glass);
                    guide.normal += hit.normal;
                    guide.place += hit.position;
                    guide.hits += 1.;
                }
            }
            // Light that spreads below the surface enters somewhere near by.
            let entry = hit.below.as_ref().map(|b| (b, self.entry(&hit, b, random)));
            radiance += throughput * self.direct(&hit, &lobes, view, entry.as_ref(), random);
            if depth == bounces {
                break;
            }
            throughput *= hit.occlusion;
            let turn = if hit.glass > 0. && random.next() < hit.glass {
                let turn = lobes.bend(&hit, view, random);
                if let Some(turn) = &turn
                    && turn.kind == Kind::Bent
                {
                    if hit.entering {
                        throughput *= hit.color;
                    }
                    inside = hit.entering;
                }
                turn
            } else {
                lobes.turn(hit.normal, view, random)
            };
            let Some(turn) = turn else {
                break;
            };
            throughput *= turn.keep;
            dir = turn.direction;
            origin = match turn.kind {
                Kind::Bent | Kind::Through => beside(hit.position, -hit.normal),
                _ => beside(hit.position, hit.normal),
            };
            if turn.kind == Kind::Body
                && let Some((below, entry)) = &entry
                && random.next() < below.share
            {
                let Some(entry) = entry else {
                    break;
                };
                throughput *= entry.keep;
                dir = random.cosine_hemisphere(entry.normal);
                origin = beside(entry.position, entry.normal);
            }
            sharp &= matches!(turn.kind, Kind::Sharp | Kind::Bent);
            if depth >= 3 {
                let keep = throughput.max_element().clamp(0.05, 0.95);
                if random.next() >= keep {
                    break;
                }
                throughput /= keep;
            }
        }
        let over =
            |light: Vec3| canvases::over(&self.canvases, camera, met, self.unit, light.extend(1.));
        let seen = over(radiance);
        if let Some(guide) = guide {
            guide.add(over(plain).truncate(), seen.truncate());
        }
        seen
    }

    /// Light of all lamps that a surface sends toward the viewer.
    fn direct(
        &self,
        hit: &Hit,
        lobes: &Lobes,
        view: Vec3,
        entry: Option<&(&below::Below, Option<below::Entry>)>,
        random: &mut Random,
    ) -> Vec3 {
        let mut out = Vec3::ZERO;
        let points = lobes.for_points();
        let front = beside(hit.position, hit.normal);
        let matte = lobes.under_coat(view.dot(hit.normal)) * (1. - hit.glass) / PI;
        let share = entry.map_or(0., |(below, _)| below.share);
        for lamp in &self.lights.sources {
            if let Some((sample, light)) = self.arriving(lamp, front, hit.normal, random) {
                let toward = sample.direction;
                let shine = if lamp.is_extended() {
                    // Large lamps are found by chance, and in fine facets by looking.
                    let chance = lamp.density(front, &sample);
                    let other = lobes.glance_density(hit.normal, view, toward);
                    lobes.shine(hit.normal, view, toward) * (chance / (chance + other))
                } else {
                    points.shine(hit.normal, view, toward)
                };
                out += (lobes.body * (matte * (1. - share)) + shine) * light;
            }
            if lamp.is_extended()
                && let Some(toward) = lobes.glance(hit.normal, view, random)
                && let Some(sample) = lamp.along(front, toward)
            {
                let chance = lamp.density(front, &sample);
                let other = lobes.glance_density(hit.normal, view, sample.direction);
                let shine = lobes.shine(hit.normal, view, sample.direction);
                let light = self.reaching(&sample, front, hit.normal);
                out += shine * light * (chance / (chance + other));
            }
            if lobes.through != Vec3::ZERO {
                let behind = beside(hit.position, -hit.normal);
                if let Some((_, light)) = self.arriving(lamp, behind, -hit.normal, random) {
                    out += lobes.through * matte * light;
                }
            }
            if let Some((_, Some(entry))) = entry {
                let place = beside(entry.position, entry.normal);
                if let Some((_, light)) = self.arriving(lamp, place, entry.normal, random) {
                    out += lobes.body * entry.keep * (matte * share) * light;
                }
            }
        }
        out
    }

    /// A place on a lamp and the light that it sends onto a surface.
    fn arriving(
        &self,
        lamp: &Source,
        at: Vec3,
        normal: Vec3,
        random: &mut Random,
    ) -> Option<(Sample, Vec3)> {
        let sample = lamp.sample(at, random.pair())?;
        let light = self.reaching(&sample, at, normal);
        (light != Vec3::ZERO).then_some((sample, light))
    }

    /// What is left of the light of a lamp on a surface behind other things.
    fn reaching(&self, sample: &Sample, at: Vec3, normal: Vec3) -> Vec3 {
        let cosine = sample.direction.dot(normal);
        if cosine <= 0. {
            return Vec3::ZERO;
        }
        let mut light = sample.irradiance * cosine;
        if sample.shadows {
            light *= self.transmission(at, sample.direction, sample.distance);
        }
        light
    }
}

/// A place far enough from a surface for rays to leave it.
fn beside(position: Vec3, side: Vec3) -> Vec3 {
    position + side * (1e-5 * position.abs().max_element().max(1.))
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
