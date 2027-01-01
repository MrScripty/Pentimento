//! Move snapshot arrays into the headless renderer without copying their contents.
use crate::export::{Choice, Finish, Picture, Scene, copy_entities};
use crate::look::illumination::{Illumination, Sample};
use bevy::prelude::*;
use pentimento_renderer as render;
use std::collections::HashSet;

pub(super) fn capture(
    world: &World,
    choice: Choice,
    objects: Vec<Entity>,
) -> Result<Scene, String> {
    if objects.is_empty() {
        return Ok(Scene::default());
    }
    copy_entities(world, choice, objects)
}

fn texture(mut p: Picture) -> render::Texture {
    let acescg = if p.half {
        let ap1 = render::ColorSpace::AcesCg.from_rec709();
        let bytes = std::mem::take(&mut p.rgba);
        bytes
            .as_chunks::<8>()
            .0
            .iter()
            .map(|&pixel| {
                let rgba = Vec4::from_array(crate::paint_pixels::decode(pixel));
                (ap1 * rgba.truncate()).extend(rgba.w).to_array()
            })
            .collect()
    } else {
        Vec::new()
    };
    render::Texture {
        acescg,
        width: p.width,
        height: p.height,
        rgba: p.rgba,
        srgb: p.srgb,
        repeats: p.repeats,
    }
}

/// A material without its textures.
fn material(
    from: &StandardMaterial,
    [transmission, finish_coat, glow, sheen]: [f32; 4],
    waves: crate::waves::Waves,
    body: render::Body,
) -> render::Material {
    // Legacy documents accept finite values outside the unit interval.
    // Preserve their clipped appearance at the strict renderer boundary.
    let [r, g, b, a] = from.base_color.to_linear().to_f32_array();
    render::Material {
        base_color: [r, g, b, a.clamp(0., 1.)],
        emission: from.emissive.to_f32_array_no_alpha(),
        emissive_exposure_weight: from.emissive_exposure_weight.clamp(0., 1.),
        body,
        // Body supplies the uniform or painted reflectance multiplier.
        dielectric_f0: (from.specular_tint.to_linear().to_vec3().powf(2.) * 0.16)
            .min(Vec3::ONE)
            .to_array(),
        metallic: from.metallic.clamp(0., 1.),
        roughness: from.perceptual_roughness.clamp(0., 1.),
        transmission,
        coat: from.clearcoat,
        coat_roughness: from.clearcoat_perceptual_roughness,
        finish_coat,
        glow,
        sheen,
        ior: from.ior.max(1.),
        anisotropy: from.anisotropy_strength.clamp(0., 1.),
        anisotropy_rotation: from.anisotropy_rotation,
        film_thickness: waves.film,
        film_ior: waves.film_ior,
        dispersion: waves.dispersion,
        unlit: from.unlit,
        double_sided: from.double_sided,
        flip_normal_map_y: from.flip_normal_map_y,
        uv_transform: from.uv_transform,
        alpha_mode: match from.alpha_mode {
            AlphaMode::Opaque => render::AlphaMode::Opaque,
            AlphaMode::Mask(t) => render::AlphaMode::Mask(t.clamp(0., 1.)),
            _ => render::AlphaMode::Blend,
        },
        ..Default::default()
    }
}

/// What the materials of copied objects are now, without shapes and pictures.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) struct Looks(Vec<(StandardMaterial, crate::waves::Waves, Option<Finish>)>);

#[cfg(not(target_arch = "wasm32"))]
impl Looks {
    /// None if only another copy of the scene can show the change: paint decides about the
    /// finish of an object whose own `finished` changed, or it did not before.
    pub fn of(
        world: &World,
        objects: &[(Entity, bool)],
        finished: &HashSet<Entity>,
    ) -> Option<Self> {
        let materials = world.get_resource::<Assets<StandardMaterial>>()?;
        let look = |&(entity, painted): &(Entity, bool)| {
            let handle = world.get::<MeshMaterial3d<StandardMaterial>>(entity)?;
            let from = materials.get(&handle.0)?.clone();
            let finish = Finish::unpainted(world, entity);
            let known = finish.is_none() == painted && !(painted && finished.contains(&entity));
            let waves = crate::waves::Waves::of_object(world, entity);
            known.then_some((from, waves, finish))
        };
        objects.iter().map(look).collect::<Option<_>>().map(Self)
    }

    /// Whether paint decides about the finish of an object.
    pub fn is_painted(world: &World, entity: Entity) -> bool {
        Finish::unpainted(world, entity).is_none()
    }

    /// Textures stay with the materials that had them.
    pub fn over(self, old: &[render::Material]) -> Vec<render::Material> {
        self.0
            .into_iter()
            .zip(old)
            .map(|((from, waves, finish), old)| {
                let (amounts, body) = match finish {
                    // There is no picture to append, or it would not be unpainted.
                    Some(finish) => (finish.amounts, finish.body.into_render(|_| usize::MAX)),
                    None => (
                        [old.transmission, old.finish_coat, old.glow, old.sheen],
                        old.body,
                    ),
                };
                render::Material {
                    base_texture: old.base_texture,
                    normal_texture: old.normal_texture,
                    surface_texture: old.surface_texture,
                    occlusion_texture: old.occlusion_texture,
                    emission_texture: old.emission_texture,
                    finish_texture: old.finish_texture,
                    ..material(&from, amounts, waves, body)
                }
            })
            .collect()
    }
}

pub(super) fn convert(
    #[allow(unused_mut)] mut scene: Scene,
    ids: Vec<Option<u64>>,
) -> Result<render::Scene, String> {
    #[cfg(feature = "mesh_painting")]
    scene.make_shapes()?;
    if !ids.is_empty() && ids.len() != scene.pieces.len() {
        return Err("Object IDs do not match exported meshes".into());
    }
    let reserved: HashSet<_> = ids.iter().copied().flatten().collect();
    let mut anonymous = (0..=u64::MAX).rev().filter(|id| !reserved.contains(id));
    let meshes = scene
        .pieces
        .into_iter()
        .enumerate()
        .map(|(i, p)| render::Mesh {
            id: ids
                .get(i)
                .copied()
                .flatten()
                .unwrap_or_else(|| anonymous.next().unwrap()),
            name: p.name,
            transform: p.place.compute_affine(),
            positions: p.positions,
            normals: p.normals,
            uvs: p.uvs,
            colors: p.colors,
            indices: p.indices,
            material: p.material,
        })
        .collect();
    let mut textures: Vec<_> = scene.pictures.into_iter().map(texture).collect();
    let materials = scene
        .looks
        .into_iter()
        .map(|look| {
            let mut append = |p| {
                let index = textures.len();
                textures.push(texture(p));
                index
            };
            let finish_texture = look.finish.map.map(&mut append);
            let body = look.finish.body.into_render(append);
            render::Material {
                base_texture: look.color,
                normal_texture: look.normal,
                surface_texture: look.surface,
                occlusion_texture: look.occlusion,
                emission_texture: look.emissive,
                finish_texture,
                ..material(&look.from, look.finish.amounts, look.finish.waves, body)
            }
        })
        .collect();
    Ok(render::Scene {
        meshes,
        materials,
        textures,
    })
}

fn light_sample(s: Sample) -> render::LightSample {
    render::LightSample {
        direction: s.direction,
        distance: s.distance,
        irradiance: s.irradiance,
        shadows: s.shadows,
    }
}

impl render::Lighting for Illumination {
    fn light_count(&self) -> usize {
        self.sources.len()
    }
    fn sample(&self, index: usize, at: Vec3, jitter: Vec2) -> Option<render::LightSample> {
        self.sources
            .get(index)?
            .sample(at, jitter)
            .map(light_sample)
    }
    fn is_extended(&self, index: usize) -> bool {
        self.sources.get(index).is_some_and(|s| s.is_extended())
    }
    fn along(&self, index: usize, at: Vec3, dir: Vec3) -> Option<render::LightSample> {
        self.sources.get(index)?.along(at, dir).map(light_sample)
    }
    fn density(&self, index: usize, at: Vec3, sample: &render::LightSample) -> f32 {
        let sample = Sample {
            direction: sample.direction,
            distance: sample.distance,
            irradiance: sample.irradiance,
            shadows: sample.shadows,
        };
        self.sources
            .get(index)
            .map_or(0., |source| source.density(at, &sample))
    }
    fn canvas(&self, origin: Vec3, dir: Vec3, distance: f32) -> Vec4 {
        super::canvases::over(
            &self.canvases,
            (origin, dir),
            distance,
            self.exposure_unit,
            Vec4::ZERO,
        )
    }
    fn environment(&self, dir: Vec3, primary: bool, jitter: Vec2) -> Vec3 {
        Illumination::environment(self, dir, primary, jitter)
    }
    fn through_medium(&self, dir: Vec3, distance: f32) -> (Vec3, Vec3) {
        Illumination::through_medium(self, dir, 0., distance)
    }
    fn medium_segment(&self, dir: Vec3, before: f32, distance: f32) -> (Vec3, Vec3) {
        Illumination::through_medium(self, dir, before, distance)
    }
    fn exposure_unit(&self) -> f32 {
        self.exposure_unit
    }
    fn unit(&self) -> f32 {
        self.unit
    }
    fn table(&self) -> Result<render::table::LightTable, String> {
        Illumination::table(self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::export::Piece;

    #[test]
    fn anonymous_ids_never_steal_an_authored_id() {
        let scene = Scene {
            pieces: (0..3).map(|_| Piece::default()).collect(),
            ..Default::default()
        };
        let converted = convert(scene, vec![None, Some(u64::MAX), None]).unwrap();
        assert_eq!(
            converted
                .meshes
                .iter()
                .map(|mesh| mesh.id)
                .collect::<Vec<_>>(),
            [u64::MAX - 1, u64::MAX, u64::MAX - 2]
        );
        assert!(convert(Scene::default(), vec![None]).is_err());
    }

    #[test]
    fn legacy_material_values_are_clipped_before_strict_validation() {
        let look = crate::export::Look {
            finish: crate::export::Finish {
                amounts: [0.; 4],
                map: None,
                waves: Default::default(),
                body: crate::export::finish::body::Body::of(
                    [0.25, 0.5, 0.125, 0.25],
                    Vec3::splat(0.01),
                    Vec3::Y * 0.125,
                ),
            },
            from: StandardMaterial {
                base_color: Color::linear_rgba(-0.1, 0.25, 1., 1.2),
                perceptual_roughness: 1.1,
                metallic: -0.01,
                alpha_mode: AlphaMode::Mask(-0.1),
                ..Default::default()
            },
            color: None,
            surface: None,
            normal: None,
            occlusion: None,
            emissive: None,
        };
        let scene = Scene {
            looks: vec![look],
            ..Default::default()
        };
        let converted = convert(scene, Vec::new()).unwrap();
        converted.validate().unwrap();
        let material = &converted.materials[0];
        assert_eq!(material.base_color, [-0.1, 0.25, 1., 1.]);
        assert_eq!(material.roughness, 1.);
        assert_eq!(material.metallic, 0.);
        assert_eq!(material.body.reflections, 0.25);
        assert_eq!(material.body.reach, [0.02; 3]);
        assert_eq!(material.body.glow, 0.25);
        assert_eq!(material.body.far_color, [0., 0.5, 0.]);
    }
}
