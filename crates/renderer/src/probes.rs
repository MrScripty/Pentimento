//! Visibility and diffuse samples for light-grid baking.
use super::*;

pub struct ProbeScene(Studio);
pub struct ProbeRandom(Random);

pub enum ProbeSample {
    Background(Vec3),
    Reflected(Vec3),
    BackFace,
}

impl ProbeRandom {
    pub fn new(seed: u64) -> Self {
        Self(Random(seed))
    }
    pub fn uniform(&mut self) -> f32 {
        self.0.next()
    }
}

impl ProbeScene {
    pub fn new(scene: Scene, lights: impl Lighting + 'static) -> Result<Self, String> {
        Studio::prepare(scene, lights, ColorSpace::AcesCg).map(Self)
    }
    pub fn sample(&self, at: Vec3, direction: Vec3, random: &mut ProbeRandom) -> ProbeSample {
        let studio = &self.0;
        if let Some(hit) = studio.visible(at, direction, &mut random.0) {
            if !hit.entering && !hit.two_sided && hit.glass < 0.5 {
                ProbeSample::BackFace
            } else {
                // The scene light grid and environment share a linear Rec.709 boundary.
                ProbeSample::Reflected(
                    studio.working_space.transform_to(ColorSpace::Rec709)
                        * studio.diffuse(&hit, &mut random.0),
                )
            }
        } else {
            ProbeSample::Background(studio.lights.environment(direction, false, Vec2::ZERO))
        }
    }
    pub fn clearance(&self, at: Vec3, dir: Vec3, step: f32) -> f32 {
        self.0.clearance(at, dir, step)
    }
    pub fn bounds(&self, foreground: &[bool]) -> Option<(Vec3, Vec3)> {
        let objects = &self.0.objects;
        let any = foreground.contains(&true);
        objects
            .iter()
            .zip(foreground)
            .filter(|(_, visible)| **visible || !any)
            .map(|(piece, _)| piece.surface.bounds())
            .reduce(|(a, b), (c, d)| (a.min(c), b.max(d)))
    }
}
impl Studio {
    fn diffuse(&self, hit: &Hit, random: &mut Random) -> Vec3 {
        if hit.unlit {
            return hit.emission;
        }
        let origin = hit.position + hit.offset_normal;
        let mut incoming = Vec3::ZERO;
        for lamp in 0..self.lights.light_count() {
            let Some(sample) = self.lights.sample(lamp, origin, random.pair()) else {
                continue;
            };
            let cosine = hit.normal.dot(sample.direction);
            if !hit.reflects(sample.direction) {
                continue;
            }
            let visible = if sample.shadows {
                self.transmission(origin, sample.direction, sample.distance)
            } else {
                Vec3::ONE
            };
            incoming += self.working_space.from_rec709() * sample.irradiance * visible * cosine;
        }
        hit.emission
            + incoming * hit.color * ((1. - hit.metallic) * (1. - hit.glass) * hit.occlusion / PI)
    }
}
