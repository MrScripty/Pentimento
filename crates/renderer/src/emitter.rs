//! One explicit mesh-light connection per shading point. The reverse strategy
//! is a continuation ray landing on the light. Both use solid-angle densities.
use super::{Geometry, Hit, Random, Studio, Vec3};
use painting::SurfacePoint;

#[derive(Default)]
pub(super) struct Emitters {
    faces: Vec<Face>,
}

struct Face {
    cumulative_area: f64,
    object: u32,
    face: u32,
}

impl Emitters {
    // Keep every triangle on potentially emissive objects. Sampling only the
    // centroids can miss a painted glow patch or a procedural texture.
    pub(super) fn new(studio: &Studio) -> Result<Self, String> {
        let mut faces = Vec::new();
        let mut area = 0.;
        for (index, object) in studio.objects.iter().enumerate() {
            if !can_emit(studio, object) {
                continue;
            }
            let count = object.surface.face_count();
            painting::memory::room_for(count as u64 * size_of::<Face>() as u64)
                .map_err(|e| e.to_string())?;
            faces
                .try_reserve(count)
                .map_err(|e| format!("Cannot allocate mesh lights: {e}"))?;
            for face in 0..count as u32 {
                let [a, b, c] = object.surface.face_positions(face).map(|p| p.as_dvec3());
                let size = 0.5 * (b - a).cross(c - a).length();
                if size > 0. {
                    area += size;
                    faces.push(Face {
                        cumulative_area: area,
                        object: index as u32,
                        face,
                    });
                }
            }
        }
        Ok(Self { faces })
    }

    fn pdf(&self, distance_squared: f32, cosine: f32) -> f32 {
        let Some(last) = self.faces.last() else {
            return 0.;
        };
        if cosine <= 0. {
            return 0.;
        }
        (f64::from(distance_squared) / (last.cumulative_area * f64::from(cosine))) as f32
    }

    fn sample(&self, random: &mut Random) -> Option<&Face> {
        let area = self.faces.last()?.cumulative_area;
        let target = f64::from(random.next()) * area;
        self.faces
            .get(self.faces.partition_point(|f| f.cumulative_area <= target))
    }
}

pub(super) fn can_emit(studio: &Studio, object: &Geometry) -> bool {
    #[cfg(not(target_arch = "wasm32"))]
    if let Some(graph) = &object.materialx {
        return graph.can_emit();
    } else if object.volume_only() {
        return false;
    }
    if object.surface.strands().is_some() {
        return false;
    }
    let look = &studio.materials[object.material];
    look.unlit
        || Vec3::from_array(look.emission) != Vec3::ZERO
        || look.glow > 0.
        || look.finish_texture.is_some_and(|i| {
            studio.textures[i]
                .rgba
                .as_chunks::<4>()
                .0
                .iter()
                .any(|p| p[2] != 0)
        })
}

/// What decides whether an object glows and whether light passes it. While this stays the
/// same, other values of a material leave every table of the scene as it is.
#[cfg(not(target_arch = "wasm32"))]
pub(super) fn role(m: &crate::Material) -> impl PartialEq + use<> {
    let maps = [
        m.base_texture,
        m.normal_texture,
        m.surface_texture,
        m.occlusion_texture,
        m.emission_texture,
        m.reflectance_texture,
        m.finish_texture,
    ];
    (
        maps,
        matches!(m.alpha_mode, crate::AlphaMode::Opaque),
        m.base_color[3] == 1.,
        m.transmission > 0.,
        m.unlit,
        m.emission != [0.; 3],
        m.glow > 0.,
    )
}

// Power heuristic for one sample from each technique. Dividing first keeps
// both squares from overflowing on narrow specular highlights.
pub(super) fn mis(own: f32, alternative: f32) -> f32 {
    if alternative == 0. {
        1.
    } else {
        1. / (1. + (alternative / own).powi(2))
    }
}

impl Studio {
    pub(super) fn mesh_emission(&self, hit: &Hit, origin: Vec3, reflection_pdf: f32) -> Vec3 {
        // Primary hits and paths through refractive interfaces have no
        // competing explicit connection to the light.
        if reflection_pdf == 0. || hit.emission == Vec3::ZERO {
            return hit.emission;
        }
        let light_pdf = self
            .emitters
            .pdf(origin.distance_squared(hit.position), hit.light_cosine);
        hit.emission * mis(reflection_pdf, light_pdf)
    }

    pub(super) fn mesh_light(
        &self,
        hit: &Hit,
        origin: Vec3,
        view: Vec3,
        random: &mut Random,
        continues: bool,
    ) -> (Vec3, Vec3) {
        let wanted = |dir| hit.reflects(dir).then(|| hit.clearance(dir));
        let Some((dir, light)) = self.emitter_sample(origin, hit.moment, random, wanted) else {
            return (Vec3::ZERO, Vec3::ZERO);
        };
        let (radiance, light_pdf) = (light.truncate(), light.w);
        // At the path limit there will be no continuation sample.
        let alternative = if continues {
            hit.reflection_pdf(view, dir)
        } else {
            0.
        };
        let scale = hit.facing(dir) * hit.occlusion * mis(light_pdf, alternative) / light_pdf;
        let (all, body) = hit.light_response(view, dir, continues);
        (all * radiance * scale, body * radiance * scale)
    }

    /// The direction of a place on something that glows, with the light that arrives from
    /// there and its density. What wants it tells how far away the way there begins.
    pub(super) fn emitter_sample(
        &self,
        origin: Vec3,
        moment: f32,
        random: &mut Random,
        wanted: impl Fn(Vec3) -> Option<f32>,
    ) -> Option<(Vec3, glam::Vec4)> {
        let light = self.emitters.sample(random)?;
        let object = &self.objects[light.object as usize];
        let [a, b, c] = object.surface.face_positions_at(light.face, moment);
        let u = random.pair();
        let r = u.x.sqrt();
        let w = Vec3::new(1. - r, r * (1. - u.y), r * u.y);
        let position = a * w.x + b * w.y + c * w.z;
        let delta = position - origin;
        let dir = delta.try_normalize()?;
        let origin = origin + dir * wanted(dir)?;
        let point = SurfacePoint {
            face: light.face,
            position,
            barycentric: w,
        };
        let source = self.shade(object, point, dir, moment)?;
        if source.emission == Vec3::ZERO || source.opacity <= 0. {
            return None;
        }
        let density = self
            .emitters
            .pdf(delta.length_squared(), source.light_cosine);
        // End the visibility segment on the near side of the emitter.
        let segment = position - origin + source.offset_normal;
        let shadow = segment.try_normalize().filter(|_| density > 0.)?;
        let end = segment.length() * (1. - 4. * f32::EPSILON);
        let coverage = source.opacity * self.mesh_visibility(origin, shadow, end, moment);
        if coverage <= 0. {
            return None;
        }
        let radiance = source.emission * self.volume_pass(origin, shadow, end) * coverage;
        Some((dir, radiance.extend(density)))
    }

    // Alpha cutouts do not consume a bounce. A refractive interface does,
    // so only the continuation strategy can carry light through glass.
    pub(super) fn mesh_visibility(
        &self,
        mut origin: Vec3,
        dir: Vec3,
        mut distance: f32,
        moment: f32,
    ) -> f32 {
        let mut pass = 1.;
        while distance > 0. {
            let Some(hit) = self.hit(origin, dir, distance, moment) else {
                break;
            };
            pass *= 1. - hit.opacity;
            if pass <= 0. {
                return 0.;
            }
            let next = hit.position - hit.offset_normal;
            let moved = (next - origin).dot(dir);
            if moved <= 0. {
                return 0.;
            }
            origin = next;
            distance -= moved;
        }
        pass
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{AlphaMode, Lights, Material, Mesh, Scene};

    fn quad(z: f32, material: usize) -> Mesh {
        Mesh {
            id: material as u64,
            positions: vec![[-1., -1., z], [1., -1., z], [1., 1., z], [-1., 1., z]],
            indices: vec![0, 1, 2, 0, 2, 3],
            normals: vec![[0., 0., 1.]; 4],
            material,
            ..Default::default()
        }
    }

    fn studio(blocker_alpha: Option<f32>) -> Studio {
        let mut scene = Scene {
            meshes: vec![quad(0., 0), quad(1., 1)],
            materials: vec![
                Material {
                    metallic: 1.,
                    roughness: 1.,
                    ..Default::default()
                },
                Material {
                    emission: [1.; 3],
                    ..Default::default()
                },
            ],
            ..Default::default()
        };
        if let Some(alpha) = blocker_alpha {
            scene.meshes.push(quad(0.5, 2));
            scene.materials.push(Material {
                base_color: [1., 1., 1., alpha],
                alpha_mode: AlphaMode::Blend,
                ..Default::default()
            });
        }
        let lights = Lights::default();
        let mut studio = Studio::new(scene, lights).unwrap();
        studio.emitters = Emitters::new(&studio).unwrap();
        assert_eq!(studio.emitters.faces.len(), 2);
        studio
    }

    #[test]
    fn unlit_base_color_is_emission_at_scene_white() {
        let mut studio = studio(None);
        studio.materials[0].unlit = true;
        studio.materials[0].base_color = [0.25, 0.5, 1., 1.];
        assert_eq!(Emitters::new(&studio).unwrap().faces.len(), 4);
        let hit = studio.hit(Vec3::Z * 0.1, Vec3::NEG_Z, 0.5, 0.).unwrap();
        assert!(hit.unlit);
        assert_eq!(
            hit.emission,
            Vec3::new(0.25, 0.5, 1.) * studio.lights.unit()
        );
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn a_steep_graph_normal_cannot_turn_away_from_the_view() {
        let mut studio = studio(None);
        let xml = r#"<materialx version="1.39">
          <standard_surface name="s" type="surfaceshader">
            <input name="normal" type="vector3" value="0.99,0,0.01"/>
          </standard_surface>
          <surfacematerial name="m" type="material">
            <input name="surfaceshader" type="surfaceshader" nodename="s"/>
          </surfacematerial>
        </materialx>"#;
        studio.objects[0].materialx = Some(super::super::MaterialX::parse(xml, None).unwrap());
        for sign in [-1., 1.] {
            let dir = Vec3::new(1., 0., -1.).normalize() * sign;
            let hit = studio.hit(Vec3::Z * (0.1 * sign), dir, 0.5, 0.).unwrap();
            assert_eq!(hit.normal, Vec3::Z * sign);
        }
    }

    #[test]
    fn explicit_and_combined_sampling_each_recover_the_same_square_light_once() {
        let studio = studio(None);
        let hit = studio.hit(Vec3::Z * 0.1, Vec3::NEG_Z, 0.5, 0.).unwrap();
        // An independent midpoint rule over a 2x2 square one metre away.
        // For GGX with alpha = 1 the unreturned fraction at cosine z is
        // z ln(1 + 1/z). Integrating against 2z gives the mean below.
        // The white conductor returns this loss via multiple scattering.
        let normal_loss = std::f32::consts::LN_2;
        let mean_loss = 2. * (2. * normal_loss - 0.5) / 3.;
        let mut expected = 0.;
        for x in 0..100 {
            for y in 0..100 {
                let x = (x as f32 + 0.5) / 50. - 1.;
                let y = (y as f32 + 0.5) / 50. - 1.;
                let z = 1. / (1. + x * x + y * y).sqrt();
                let single = 1. / (std::f32::consts::TAU * (1. + z));
                let multiple =
                    normal_loss * z * (1. + z.recip()).ln() / (mean_loss * std::f32::consts::PI);
                expected += z.powi(4) * (single + multiple);
            }
        }
        expected *= 4. / 10_000.;
        let origin = Vec3::Z * 1e-5;
        for continues in [false, true] {
            let mut random = Random::seeded(74);
            let mut total = Vec3::ZERO;
            let paths = 20_000;
            for _ in 0..paths {
                total += studio
                    .mesh_light(&hit, origin, Vec3::Z, &mut random, continues)
                    .0;
                if continues
                    && let Some((dir, weight)) = hit.scatter(Vec3::Z, &mut random)
                    && let Some(light) = studio.visible(origin, dir, 0., &mut random)
                {
                    let density = hit.reflection_pdf(Vec3::Z, dir);
                    total += weight * studio.mesh_emission(&light, origin, density);
                }
            }
            let estimate = total / paths as f32;
            assert!(
                estimate.abs_diff_eq(Vec3::splat(expected), 0.003),
                "{estimate} vs {expected}"
            );
        }
    }

    #[test]
    fn mesh_light_uses_alpha_coverage_and_opaque_occlusion() {
        let sample = |alpha| {
            let studio = studio(alpha);
            let hit = studio.hit(Vec3::Z * 0.1, Vec3::NEG_Z, 0.5, 0.).unwrap();
            studio
                .mesh_light(
                    &hit,
                    Vec3::Z * 1e-5,
                    Vec3::Z,
                    &mut Random::seeded(952),
                    false,
                )
                .0
        };
        let clear = sample(None);
        assert!(clear.min_element() > 0.);
        assert!(sample(Some(0.25)).abs_diff_eq(clear * 0.75, 1e-6));
        assert_eq!(sample(Some(1.)), Vec3::ZERO);
    }
}
