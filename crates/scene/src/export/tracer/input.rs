//! Move snapshot arrays into the headless renderer without copying their contents.
use crate::export::{Choice, Picture, Scene, copy_entities};
use crate::look::illumination::Illumination;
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
    #[cfg(not(feature = "mesh_painting"))]
    {
        copy_entities(world, choice, objects)
    }
    #[cfg(feature = "mesh_painting")]
    {
        let mut scene = copy_entities(world, choice, objects.clone())?;
        for (entity, piece) in objects.into_iter().zip(&scene.pieces) {
            let look = &mut scene.looks[piece.material];
            if look.reflectance.is_none()
                && let Some(image) = painted_reflectance(world, entity)?
            {
                look.reflectance = Some(scene.pictures.len());
                scene.pictures.push(image);
            }
        }
        Ok(scene)
    }
}

// A textured ShownShading sets the material multiplier to one. The actual
// reflectance is the alpha channel of the first vertically stacked tile.
#[cfg(feature = "mesh_painting")]
fn painted_reflectance(world: &World, entity: Entity) -> Result<Option<Picture>, String> {
    let Some(shown) = world.get::<crate::surface_shading::ShownShading>(entity) else {
        return Ok(None);
    };
    let (Some(packing), Some(handle)) = (shown.below().1, shown.image()) else {
        return Ok(None);
    };
    let image = world
        .resource::<Assets<Image>>()
        .get(handle)
        .ok_or("Painted reflectance is still loading.")?;
    let height = image.height() / packing.tiles() as u32;
    let width = image.width();
    let size = (width as usize)
        .checked_mul(height as usize)
        .and_then(|n| n.checked_mul(4))
        .ok_or("Painted reflectance texture is too large.")?;
    let bytes = image
        .data
        .as_deref()
        .and_then(|data| data.get(..size))
        .ok_or("Painted reflectance data is unavailable.")?;
    painting::memory::room_for(size as u64).map_err(|e| e.to_string())?;
    Ok(Some(Picture {
        half: false,
        width,
        height,
        rgba: crate::surface_cache::copied(bytes),
        srgb: false,
        repeats: false,
    }))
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
            let from = look.from;
            let [transmission, finish_coat, glow, sheen] = look.finish.amounts;
            let finish_texture = look.finish.map.map(|p| {
                let index = textures.len();
                textures.push(texture(p));
                index
            });
            // Legacy documents accept finite values outside the unit interval.
            // Preserve their clipped appearance at the strict renderer boundary.
            let [r, g, b, a] = from.base_color.to_linear().to_f32_array();
            render::Material {
                base_color: [r.max(0.), g.max(0.), b.max(0.), a.clamp(0., 1.)],
                emission: from.emissive.to_f32_array_no_alpha(),
                dielectric_f0: ((from.specular_tint.to_linear().to_vec3() * from.reflectance)
                    .powf(2.)
                    * 0.16)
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
                unlit: from.unlit,
                double_sided: from.double_sided,
                flip_normal_map_y: from.flip_normal_map_y,
                uv_transform: from.uv_transform,
                alpha_mode: match from.alpha_mode {
                    AlphaMode::Opaque => render::AlphaMode::Opaque,
                    AlphaMode::Mask(t) => render::AlphaMode::Mask(t.clamp(0., 1.)),
                    _ => render::AlphaMode::Blend,
                },
                base_texture: look.color,
                normal_texture: look.normal,
                surface_texture: look.surface,
                occlusion_texture: look.occlusion,
                emission_texture: look.emissive,
                finish_texture,
                reflectance_texture: look.reflectance,
            }
        })
        .collect();
    Ok(render::Scene {
        meshes,
        materials,
        textures,
    })
}

impl render::Lighting for Illumination {
    fn light_count(&self) -> usize {
        self.sources.len()
    }
    fn sample(&self, index: usize, at: Vec3, jitter: Vec2) -> Option<render::LightSample> {
        let s = self.sources.get(index)?.sample(at, jitter)?;
        Some(render::LightSample {
            direction: s.direction,
            distance: s.distance,
            irradiance: s.irradiance,
            shadows: s.shadows,
        })
    }
    fn environment(&self, dir: Vec3, primary: bool, jitter: Vec2) -> Vec3 {
        Illumination::environment(self, dir, primary, jitter)
    }
    fn through_medium(&self, dir: Vec3, distance: f32) -> (Vec3, Vec3) {
        Illumination::through_medium(self, dir, distance)
    }
    fn unit(&self) -> f32 {
        self.unit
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
            },
            reflectance: Some(0),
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
            pictures: vec![Picture {
                half: false,
                width: 1,
                height: 1,
                rgba: vec![0, 0, 0, 128],
                srgb: false,
                repeats: false,
            }],
            ..Default::default()
        };
        let converted = convert(scene, Vec::new()).unwrap();
        converted.validate().unwrap();
        let material = &converted.materials[0];
        assert_eq!(material.base_color, [0., 0.25, 1., 1.]);
        assert_eq!(material.roughness, 1.);
        assert_eq!(material.metallic, 0.);
        assert_eq!(material.reflectance_texture, Some(0));
    }
}
