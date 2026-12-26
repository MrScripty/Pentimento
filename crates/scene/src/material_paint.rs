//! Shows painted roughness and metalness on objects.
//!
//! Both live in one texture beside the paint colour, laid out as the standard
//! material reads them: roughness in green and metalness in blue. An object gets
//! that texture with its first painted material and returns to its own values when
//! none is left.

use bevy::asset::RenderAssetUsages;
use bevy::prelude::*;
use bevy::render::render_resource::{Extent3d, TextureDimension, TextureFormat};
use std::sync::Arc;

use crate::mesh_paint_mode::PaintableMesh;
use crate::mesh_painting_system::{MeshPaintTexture, MeshPaintingResource, Region, copy_region};
use crate::painted_relief::PaintedRelief;
use crate::painting_system::{DirtyTileUpload, DirtyTileUploadBuffer};
use crate::surface_shading::ShownShading;
use crate::uv_layer_scene::rounded;

/// The texture that carries an object's painted material, and what it had before.
#[derive(Component, Clone, Debug)]
pub struct PaintedMaterial {
    pub image: Handle<Image>,
    /// Whether the object shows it at the moment.
    pub bound: bool,
    original: OriginalMaterial,
}

#[derive(Clone, Debug)]
struct OriginalMaterial {
    roughness: f32,
    metallic: f32,
    texture: Option<Handle<Image>>,
}

impl OriginalMaterial {
    fn of(material: &StandardMaterial) -> Self {
        Self {
            roughness: material.perceptual_roughness,
            metallic: material.metallic,
            texture: material.metallic_roughness_texture.clone(),
        }
    }
    fn restore(&self, material: &mut StandardMaterial) {
        material.perceptual_roughness = self.roughness;
        material.metallic = self.metallic;
        material.metallic_roughness_texture = self.texture.clone();
    }
}

impl PaintedMaterial {
    /// The object's own material, without what paint does to it.
    pub(crate) fn unpainted(&self, material: &mut StandardMaterial) {
        if self.bound {
            self.original.restore(material);
        }
    }
    /// Change what the paint lies on. The object's texture is laid over it anew once
    /// all of it is drawn again.
    #[cfg(feature = "atmosphere")]
    pub(crate) fn set_original(&mut self, roughness: f32, metallic: f32) {
        self.original.roughness = roughness;
        self.original.metallic = metallic;
    }
    /// Whether the material still shows what this component says it does.
    pub(crate) fn owns(&self, material: &StandardMaterial) -> bool {
        !self.bound
            || material.metallic_roughness_texture.as_ref() == Some(&self.image)
                && material.perceptual_roughness == 1.0
                && material.metallic == 1.0
    }
}

/// An object's own material, without what paint does to it beside its colour.
pub(crate) fn unpainted(world: &World, entity: Entity, material: &mut StandardMaterial) {
    if let Some(painted) = world.get::<PaintedMaterial>(entity) {
        painted.unpainted(material);
    }
    if let Some(painted) = world.get::<PaintedRelief>(entity) {
        painted.unpainted(material);
    }
    if let Some(shown) = world.get::<ShownShading>(entity) {
        shown.unpainted(material);
    }
}

/// Whether nobody else changed what paint shows beside colour.
pub(crate) fn owns(world: &World, entity: Entity, material: &StandardMaterial) -> bool {
    world
        .get::<PaintedMaterial>(entity)
        .is_none_or(|m| m.owns(material))
        && world
            .get::<PaintedRelief>(entity)
            .is_none_or(|m| m.owns(material))
        && world
            .get::<ShownShading>(entity)
            .is_none_or(|m| m.owns(material))
}

/// Give an object its own material back, before its paint is replaced.
pub(crate) fn release(world: &mut World, entity: Entity) {
    let painted = world.entity_mut(entity).take::<PaintedMaterial>();
    let relief = world.entity_mut(entity).take::<PaintedRelief>();
    let shading = world.entity_mut(entity).take::<ShownShading>();
    if painted.is_none() && relief.is_none() && shading.is_none() {
        return;
    }
    let handle = world
        .get::<MeshMaterial3d<StandardMaterial>>(entity)
        .map(|m| m.0.clone());
    if let Some(handle) = handle
        && let Some(mut material) = world
            .resource_mut::<Assets<StandardMaterial>>()
            .get_mut(&handle)
    {
        if let Some(painted) = painted {
            painted.unpainted(&mut material);
        }
        if let Some(relief) = relief {
            relief.unpainted(&mut material);
        }
        if let Some(shading) = shading {
            shading.unpainted(&mut material);
        }
    }
}

/// Texels of an object's own roughness and metalness texture, if it has one.
struct Below<'a> {
    values: [f32; 2],
    texture: Option<(&'a [u8], u32, u32)>,
}

impl<'a> Below<'a> {
    fn new(original: &OriginalMaterial, images: &'a Assets<Image>) -> Self {
        let texture = original.texture.as_ref().and_then(|handle| {
            let image = images.get(handle)?;
            let size = image.texture_descriptor.size;
            let data = image.data.as_deref()?;
            (data.len() == size.width as usize * size.height as usize * 4).then_some((
                data,
                size.width,
                size.height,
            ))
        });
        Self {
            values: [original.roughness, original.metallic],
            texture,
        }
    }
    fn at(&self, x: u32, y: u32, width: u32, height: u32) -> [f32; 2] {
        let Some((data, w, h)) = self.texture else {
            return self.values;
        };
        // Both textures cover the same UV square, at sizes of their own.
        let place = |v: u32, to: u32, from: u32| {
            (((v as u64 * 2 + 1) * from as u64 / (to as u64 * 2)) as u32).min(from - 1)
        };
        let i = (place(y, height, h) as usize * w as usize + place(x, width, w) as usize) * 4;
        [
            self.values[0] * data[i + 1] as f32 / 255.0,
            self.values[1] * data[i + 2] as f32 / 255.0,
        ]
    }
}

/// What painted roughness and metalness lie on, for a thread of its own.
pub(crate) struct Ground {
    values: [f32; 2],
    texture: Option<(Vec<u8>, u32, u32)>,
}
impl PaintedMaterial {
    pub(crate) fn ground(&self, images: &Assets<Image>) -> Ground {
        let below = Below::new(&self.original, images);
        Ground {
            values: below.values,
            texture: below.texture.map(|(data, w, h)| (data.to_vec(), w, h)),
        }
    }
    /// The object's own values and texture, below the painted ones.
    pub(crate) fn below(&self) -> ([f32; 2], Option<&Handle<Image>>) {
        let own = &self.original;
        ([own.roughness, own.metallic], own.texture.as_ref())
    }
}
impl Ground {
    /// Bytes of the texture for one rectangle of painted texels.
    pub(crate) fn write(
        &self,
        painted: &[[f32; 4]],
        region: Region,
        size: (u32, u32),
        out: &mut [u8],
    ) {
        let texture = self.texture.as_ref();
        let below = Below {
            values: self.values,
            texture: texture.map(|(data, w, h)| (&data[..], *w, *h)),
        };
        write_material(painted, &below, region, size, out);
    }
}

fn material_bytes(
    painted: &[[f32; 4]],
    below: &Below,
    region: Region,
    size: (u32, u32),
) -> Vec<u8> {
    let mut bytes = vec![0; painted.len() * 4];
    write_material(painted, below, region, size, &mut bytes);
    bytes
}

fn write_material(
    painted: &[[f32; 4]],
    below: &Below,
    (x, y, w, _): Region,
    (width, height): (u32, u32),
    out: &mut [u8],
) {
    let across = (w as usize).max(1);
    let out = out.as_chunks_mut::<4>().0.chunks_mut(across);
    for ((painted, out), y) in painted.chunks(across).zip(out).zip(y..) {
        for ((texel, out), x) in painted.iter().zip(out).zip(x..) {
            let below = below.at(x, y, width, height);
            let [r, m] = painting::material::on_surface(*texel, below)
                .map(|v| rounded(v.clamp(0.0, 1.0) * 255.0) as u8);
            *out = [0, r, m, 255];
        }
    }
}

/// Rows worked out together when the whole texture is needed.
const BAND: u32 = 64;

/// Bring every object's material texture up to date with its paint.
pub(crate) fn upload_painted_material(
    mut commands: Commands,
    painting: Res<MeshPaintingResource>,
    mut images: ResMut<Assets<Image>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut uploads: Option<ResMut<DirtyTileUploadBuffer>>,
    mut query: Query<(
        Entity,
        &PaintableMesh,
        &MeshPaintTexture,
        &MeshMaterial3d<StandardMaterial>,
        Option<&mut PaintedMaterial>,
    )>,
) {
    for (entity, paintable, texture, handle, mut painted) in &mut query {
        let id = paintable.mesh_id;
        let (Some(layers), Some(surface)) = (painting.uv_layers(id), painting.get_uv_surface(id))
        else {
            continue;
        };
        if painting.history_conflicted(id) {
            continue;
        }
        let document = layers.document();
        let stroke = painting.stroke_on(id);
        let needed = document.has_material()
            || stroke.is_some_and(|s| s.style().changes_material(false) && !s.is_empty());
        let bound = painted.as_ref().is_some_and(|p| p.bound);
        if !needed {
            if bound
                && let Some(painted) = painted.as_mut()
                && let Some(mut material) = materials.get_mut(&handle.0)
            {
                painted.unpainted(&mut material);
                painted.bound = false;
            }
            continue;
        }
        let full = !bound || texture.needs_full_upload;
        if !full && !surface.has_dirty_tiles() {
            continue;
        }
        let Some(original) = painted
            .as_ref()
            .map(|p| p.original.clone())
            .filter(|_| bound)
            .or_else(|| materials.get(&handle.0).map(OriginalMaterial::of))
        else {
            continue;
        };
        let (width, height) = surface.dimensions();
        let regions: Vec<Region> = if full {
            (0..height)
                .step_by(BAND as usize)
                .map(|y| (0, y, width, BAND.min(height - y)))
                .collect()
        } else {
            surface
                .atlas
                .dirty_tiles()
                .map(|tile| surface.atlas.get_tile_bounds(tile))
                .collect()
        };
        let patches = {
            let document = document.apart();
            let below = Below::new(&original, &images);
            let active = layers.at_work(surface.atlas.surface());
            let compose = |region: Region| {
                let texels = document.material_region(active, stroke, region);
                (
                    region,
                    material_bytes(&texels, &below, region, (width, height)),
                )
            };
            crate::projection_mapping::in_parallel(regions.len(), |i| vec![compose(regions[i])])
        };
        if !full {
            let painted = painted.as_ref().expect("bound");
            let id = painted.image.id();
            let incremental = uploads.is_some();
            let image = if incremental {
                images.bypass_change_detection().get_mut_untracked(id)
            } else {
                images.get_mut(id).map(|image| image.into_inner())
            };
            let Some(bytes) = image.and_then(|image| image.data.as_mut()) else {
                continue;
            };
            for (region, patch) in &patches {
                copy_region(bytes, width as usize, *region, patch);
            }
            if let Some(uploads) = uploads.as_mut() {
                let tiles = patches
                    .into_iter()
                    .map(|((x, y, w, h), data)| DirtyTileUpload {
                        offset: (x, y),
                        size: (w, h),
                        data: Arc::from(data),
                    })
                    .collect();
                uploads.merge(id, tiles);
            }
            continue;
        }
        let size = Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        };
        // Bands arrive in the order they were finished.
        let mut bytes = vec![0; width as usize * height as usize * 4];
        for (region, patch) in &patches {
            copy_region(&mut bytes, width as usize, *region, patch);
        }
        let image = images.add(Image::new(
            size,
            TextureDimension::D2,
            bytes,
            TextureFormat::Rgba8Unorm,
            RenderAssetUsages::RENDER_WORLD | RenderAssetUsages::MAIN_WORLD,
        ));
        if let Some(uploads) = uploads.as_mut()
            && let Some(painted) = &painted
        {
            uploads.discard(painted.image.id());
        }
        let Some(mut material) = materials.get_mut(&handle.0) else {
            continue;
        };
        material.perceptual_roughness = 1.0;
        material.metallic = 1.0;
        material.metallic_roughness_texture = Some(image.clone());
        let next = PaintedMaterial {
            image,
            bound: true,
            original,
        };
        match painted.as_mut() {
            Some(painted) => **painted = next,
            None => {
                commands.entity(entity).insert(next);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paint_covers_the_objects_own_values_texel_for_texel() {
        let data = [0, 255, 0, 255, 0, 0, 255, 255];
        let below = Below {
            values: [0.8, 1.0],
            texture: Some((&data, 2, 1)),
        };
        let clear = [[0.0; 4]; 4];
        let bytes = material_bytes(&clear, &below, (0, 0, 4, 1), (4, 1));
        let green: Vec<u8> = bytes.chunks(4).map(|p| p[1]).collect();
        let blue: Vec<u8> = bytes.chunks(4).map(|p| p[2]).collect();
        assert_eq!(green, [204, 204, 0, 0]);
        assert_eq!(blue, [0, 0, 255, 255]);
        let painted = [[0.25, 0.5, 1.0, 1.0]];
        let bytes = material_bytes(&painted, &below, (0, 0, 1, 1), (4, 1));
        assert_eq!(bytes, [0, 166, 255, 255]);
    }
}
