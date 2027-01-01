//! Keep glTF clear coat, transmission and sheen editable. Even values belong
//! to the object's graph. A varying finish belongs to a paint layer so that
//! it can be masked, combined, saved and changed independently of its tint.

use super::*;

/// The three map indices refer to the decoded texture table. Native emission
/// already has a separate RGB channel on the material.
#[derive(Clone, Debug, Default)]
pub(super) struct Inputs {
    pub maps: [Option<usize>; 3],
    pub glass: f32,
    pub coat: f32,
    pub sheen: Vec3,
}

impl Inputs {
    pub fn present(&self) -> bool {
        self.glass > 0. || self.coat > 0. || self.sheen != Vec3::ZERO
    }
}

#[cfg(feature = "mesh_painting")]
pub(super) use editable::{Finish, check_room, prepare};

#[cfg(feature = "mesh_painting")]
mod editable {
    use super::*;
    use crate::{surface_shading::OwnSurface, texture_sampling::Pixels};
    use painting::procedural::{GraphLink, GraphNode, MaterialGraph, NodeKind, ParamValue};
    use painting::shading::{ORDINARY, Property, Shading, Spread};
    use painting::uv_layers::{UvLayers, UvLayersDocument};

    pub(in crate::import) enum Finish {
        Plain(OwnSurface),
        Layer(UvLayersDocument),
    }

    type Size = (u32, u32);

    // The colour atlas must remain byte-exact for further painting. Sample
    // other textures at its centres. Without one, use the largest finish.
    fn size(m: &Material, images: &[Option<Image>]) -> Option<Size> {
        let extent = |i: usize| {
            images[i]
                .as_ref()
                .map(|image| (image.width(), image.height()))
        };
        let largest = m
            .finish
            .maps
            .into_iter()
            .flatten()
            .filter_map(extent)
            .max_by_key(|&(w, h)| u64::from(w) * u64::from(h))?;
        m.color.and_then(extent).or(Some(largest))
    }

    pub(in crate::import) fn prepare(
        objects: &[Object],
        materials: &[Material],
        images: &[Option<Image>],
        notes: &mut Vec<String>,
    ) -> Result<Vec<Option<Finish>>, String> {
        let mut mapped = vec![false; materials.len()];
        let mut used = vec![false; materials.len()];
        let mut bytes = 0u64;
        let mut no_uv = false;
        for object in objects {
            let Some(i) = object.material else { continue };
            let m = &materials[i];
            if !m.finish.present() {
                continue;
            }
            used[i] = true;
            if let Some((w, h)) = size(m, images) {
                if !object.mesh.contains_attribute(Mesh::ATTRIBUTE_UV_0) {
                    no_uv = true;
                    continue;
                }
                mapped[i] = true;
                // Composite, working pixels, original and shown images, three
                // channels and the temporary storage to restore the atlas.
                bytes = bytes.saturating_add(72 * u64::from(w) * u64::from(h));
            }
        }
        if bytes > 0 {
            painting::memory::room_for(bytes)
                .map_err(|e| format!("Cannot open painted finishes. {e}"))?;
        }
        if no_uv {
            notes.push(
                "Finish maps need UV coordinates and were omitted on surfaces without them.".into(),
            );
        }
        materials
            .iter()
            .enumerate()
            .map(|(i, m)| {
                if !used[i] {
                    return Ok(None);
                }
                if let Some(dimensions) = size(m, images) {
                    if !mapped[i] {
                        return Ok(None);
                    }
                    return layer(m, images, dimensions).map(Finish::Layer).map(Some);
                }
                plain(m).map(Finish::Plain).map(Some)
            })
            .collect()
    }

    fn tint(m: &Material) -> Vec3 {
        Vec3::from_array(m.standard.base_color.to_linear().to_f32_array_no_alpha())
    }

    /// A velvet node uses the square root of the base tint. Project the glTF
    /// sheen colour onto that tint for the closest scalar strength.
    fn sheen(base: Vec3, color: Vec3) -> f32 {
        let hue = base.map(f32::sqrt);
        if hue.length_squared() <= f32::EPSILON {
            return color.max_element();
        }
        (color.dot(hue) / hue.length_squared()).clamp(0., 1.)
    }

    fn plain(m: &Material) -> Result<OwnSurface, String> {
        use ParamValue::{Number, Triple};
        let p = &m.standard;
        let values = [
            ("color", Triple(tint(m).to_array())),
            ("roughness", Number(p.perceptual_roughness)),
            ("metallic", Number(p.metallic)),
            ("reflections", Number(p.reflectance)),
            ("transmission", Number(m.finish.glass)),
            ("sheen", Number(sheen(tint(m), m.finish.sheen))),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_owned(), v))
        .collect();
        let graph = MaterialGraph {
            nodes: vec![
                GraphNode {
                    id: 0,
                    kind: NodeKind::Material,
                    values: Default::default(),
                    at: [360., 0.],
                },
                GraphNode {
                    id: 1,
                    kind: NodeKind::StandardSurface,
                    values,
                    at: [0., 0.],
                },
            ],
            links: vec![GraphLink {
                from: 1,
                to: 0,
                input: "surface".into(),
                output: "surface".into(),
            }],
        };
        OwnSurface::of(graph).map(|(own, _)| own)
    }

    fn layer(
        m: &Material,
        images: &[Option<Image>],
        (width, height): Size,
    ) -> Result<UvLayersDocument, String> {
        let mut layers = UvLayers::new(width, height)?.document().clone();
        layers.compositor = painting::uv_layers::UV_FULL_COMPOSITOR.into();
        let layer = &mut layers.layers[0];
        layer.meta.name = "Imported finish".into();
        let mut shades = ORDINARY;
        shades[Property::Reflections as usize] = m.standard.reflectance;
        let mut shading = Shading::even(shades);
        let count = (width as usize) * (height as usize);
        let uv = |i: usize| {
            let p = Vec2::new((i % width as usize) as f32, (i / width as usize) as f32);
            (p + 0.5) / Vec2::new(width as f32, height as f32)
        };
        let image = |index: Option<usize>| {
            let image = images[index?].as_ref()?;
            Some(Pixels {
                width: image.width(),
                height: image.height(),
                rgba: image.data.as_deref()?,
                half: image.texture_descriptor.format
                    == bevy::render::render_resource::TextureFormat::Rgba16Float,
                srgb: image.texture_descriptor.format.is_srgb(),
                repeats: image.sampler == crate::project_assets::repeating(),
            })
        };
        let [glass, coat, cloth] = m.finish.maps.map(image);
        let channel = |pixel: &(dyn Fn(Vec2) -> f32 + Sync)| {
            let out: Vec<f32> = (0..count).into_par_iter().map(|i| pixel(uv(i))).collect();
            if out.iter().all(|&v| v == out[0]) {
                Spread::Even(out[0])
            } else {
                Spread::Texels(out.into())
            }
        };
        for (prop, factor, map) in [
            (Property::Transmission, m.finish.glass, glass),
            (Property::Coat, m.finish.coat, coat),
        ] {
            if factor > 0. {
                shading.channels[prop as usize] = map.map_or(Spread::Even(factor), |map| {
                    channel(&|p| map.sample(p).x * factor)
                });
            }
        }
        if m.finish.sheen != Vec3::ZERO {
            let color = image(m.color);
            let pixel =
                |map: Option<Pixels>, p| map.map_or(Vec3::ONE, |map| map.sample(p).truncate());
            shading.channels[Property::Sheen as usize] =
                channel(&|p| sheen(tint(m) * pixel(color, p), m.finish.sheen * pixel(cloth, p)));
        }
        layer.shading = Some(shading);
        layers.validate()?;
        Ok(layers)
    }

    pub(in crate::import) fn check_room(world: &World, model: &Model) -> Result<(), String> {
        let next = world
            .get_resource::<crate::MeshIdGenerator>()
            .map_or(0, crate::MeshIdGenerator::document_next_id);
        let count = model
            .objects
            .iter()
            .filter(|o| {
                o.mesh.contains_attribute(Mesh::ATTRIBUTE_UV_0)
                    && matches!(
                        o.material.and_then(|i| model.finishes[i].as_ref()),
                        Some(Finish::Layer(_))
                    )
            })
            .count();
        if count > (u32::MAX - next) as usize {
            return Err("No paint identifiers remain for the imported material maps.".into());
        }
        Ok(())
    }

    impl Finish {
        pub(in crate::import) fn install(
            &self,
            world: &mut World,
            entity: Entity,
            material: Handle<StandardMaterial>,
            textured: bool,
        ) {
            match self {
                Self::Plain(own) => {
                    world.entity_mut(entity).insert(own.clone());
                }
                Self::Layer(doc) if textured => {
                    world.init_resource::<crate::MeshPaintingResource>();
                    world.init_resource::<crate::MeshIdGenerator>();
                    let id = world.resource_mut::<crate::MeshIdGenerator>().next();
                    let storage_mode = painting::MeshStorageMode::UvAtlas {
                        resolution: (doc.width, doc.height),
                    };
                    world.entity_mut(entity).insert(crate::PaintableMesh {
                        mesh_id: id,
                        storage_mode,
                    });
                    crate::uv_layer_scene::install(world, entity, id, doc.clone(), material);
                }
                _ => (),
            }
        }
    }
}
