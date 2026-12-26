//! Shows painted height on objects as relief.
//!
//! The slope of the height goes into a normal map, which leaves the geometry
//! alone and costs nothing while nothing is painted. A normal map needs tangents;
//! a mesh without any gets them with its first relief. An object whose height moves its
//! shown surface keeps the map: it holds all of the shading, see `painted_height`.

use bevy::asset::RenderAssetUsages;
use bevy::mesh::{Indices, VertexAttributeValues};
use bevy::prelude::*;
use bevy::render::render_resource::{Extent3d, TextureDimension, TextureFormat};
#[cfg(feature = "sculpting")]
use painting::HeightMap;
use painting::relief::{Ground, Heights, Relief, Vertices};
use pentimento_ipc::PaintedHeightView;
#[cfg(feature = "sculpting")]
use rayon::prelude::*;
use std::sync::Arc;

use crate::mesh_paint_mode::PaintableMesh;
use crate::mesh_painting_system::{MeshPaintTexture, MeshPaintingResource, Region, copy_region};
use crate::painted_height::{Displaced, Editors, PaintedHeight};
use crate::painting_system::{DirtyTileUpload, DirtyTileUploadBuffer};
use crate::surface_cache::SurfaceCache;

/// The normal map that carries an object's painted height, and what it had before.
#[derive(Component, Clone)]
pub struct PaintedRelief {
    pub image: Handle<Image>,
    /// Whether the object shows it at the moment.
    pub bound: bool,
    original: Original,
    /// Geometry the map was worked out for.
    pub(crate) relief: Arc<Relief>,
    look: Look,
    /// The paint changed while the map was not needed.
    is_behind: bool,
}

/// Shown height for each unit of the painted one, and what it lies on.
pub(crate) type Look = (f32, Ground);

/// The normal map that an object has without paint.
#[derive(Clone, Default, PartialEq)]
pub(crate) struct Original {
    texture: Option<Handle<Image>>,
    flipped: bool,
}
impl Original {
    fn of(material: &StandardMaterial) -> Self {
        Self {
            texture: material.normal_map_texture.clone(),
            flipped: material.flip_normal_map_y,
        }
    }
    pub(crate) fn below(painted: Option<&PaintedRelief>, material: &StandardMaterial) -> Self {
        match painted.filter(|painted| painted.bound) {
            Some(painted) => painted.original.clone(),
            None => Self::of(material),
        }
    }
}

impl PaintedRelief {
    /// The object's own material, without what paint does to it.
    pub(crate) fn unpainted(&self, material: &mut StandardMaterial) {
        if self.bound {
            material.normal_map_texture = self.original.texture.clone();
            material.flip_normal_map_y = self.original.flipped;
        }
    }
    /// Whether the material still shows what this component says it does.
    pub(crate) fn owns(&self, material: &StandardMaterial) -> bool {
        !self.bound
            || material.normal_map_texture.as_ref() == Some(&self.image)
                && !material.flip_normal_map_y
    }
}

/// The object's own normal map below painted relief, for a thread of its own.
pub(crate) struct OwnRelief {
    texture: Option<(Vec<u8>, u32, u32)>,
    flipped: bool,
}
impl PaintedRelief {
    pub(crate) fn own(&self, images: &Assets<Image>) -> OwnRelief {
        OwnRelief::copied(&self.original, images)
    }
    pub(crate) fn look(&self) -> Look {
        self.look
    }
    /// Whether the paint changed since the map was made.
    #[cfg(feature = "sculpting")]
    pub(crate) fn is_behind(&self) -> bool {
        self.is_behind
    }
    /// Take over another layout. The map is made anew for it.
    #[cfg(feature = "sculpting")]
    pub(crate) fn follow(&mut self, relief: Arc<Relief>) {
        self.relief = relief;
        self.is_behind = true;
    }
    /// The object's own normal map, below the painted one.
    pub(crate) fn below(&self) -> Option<&Handle<Image>> {
        self.original.texture.as_ref()
    }
}
impl OwnRelief {
    fn copied(original: &Original, images: &Assets<Image>) -> Self {
        let below = Below::new(original, images);
        Self {
            texture: below.texture.map(|(data, w, h)| (data.to_vec(), w, h)),
            flipped: below.flipped,
        }
    }
    /// The map that a material has without paint.
    pub(crate) fn of(
        painted: Option<&PaintedRelief>,
        material: &StandardMaterial,
        images: &Assets<Image>,
    ) -> Self {
        Self::copied(&Original::below(painted, material), images)
    }
    fn below(&self) -> Below<'_> {
        let texture = self.texture.as_ref();
        Below {
            texture: texture.map(|(data, w, h)| (data.as_slice(), *w, *h)),
            flipped: self.flipped,
        }
    }
    /// The normals that a surface shows after `heights` moved it.
    pub(crate) fn displaced_normals(
        &self,
        relief: &Relief,
        vertices: &Vertices,
        heights: &Heights,
        region: Region,
    ) -> Vec<Vec3> {
        self.below()
            .normals(relief, vertices, heights, region, Ground::Displaced)
    }
    /// Bytes of the texture for one rectangle of painted normals.
    pub(crate) fn write(&self, normals: &[Vec3], region: Region, size: (u32, u32), out: &mut [u8]) {
        let below = self.below();
        let across = (region.2 as usize).max(1);
        let out = out.as_chunks_mut::<4>().0.chunks_mut(across);
        for ((normals, out), y) in normals.chunks(across).zip(out).zip(region.1..) {
            for ((n, out), x) in normals.iter().zip(out).zip(region.0..) {
                *out = encoded(below.with(*n, (x, y), size));
            }
        }
    }
}

/// The normal map of a whole object, made away from the scene.
#[cfg(feature = "sculpting")]
pub(crate) struct WholeRelief {
    relief: Arc<Relief>,
    bytes: Vec<u8>,
    look: Look,
}

#[cfg(feature = "sculpting")]
impl WholeRelief {
    /// The same map that [`upload_painted_relief`] makes of the heights in `map`. `None`
    /// if the mesh does not have what that needs.
    pub fn new(
        relief: Arc<Relief>,
        mesh: &Mesh,
        map: &HeightMap,
        look: Look,
        below: &OwnRelief,
    ) -> Option<Self> {
        let vertices = vertices(mesh).filter(|vertices| relief.fits(vertices))?;
        let size = map.size();
        let mut bytes = vec![0; size.0 as usize * size.1 as usize * 4];
        let row = size.0 as usize * 4;
        bytes
            .par_chunks_mut(row * BAND as usize)
            .enumerate()
            .for_each(|(band, out)| {
                let y = band as u32 * BAND;
                let region = (0, y, size.0, BAND.min(size.1 - y));
                let mut heights = map.region(relief.reach(region));
                heights.values.iter_mut().for_each(|h| *h *= look.0);
                let normals = relief.normals(&vertices, &heights, region, look.1);
                below.write(&normals, region, size, out);
            });
        Some(Self {
            relief,
            bytes,
            look,
        })
    }

    /// Let the object show it instead of the map it has.
    pub fn show(self, world: &mut World, object: Entity) {
        let size = self.relief.atlas().dimensions();
        let Some(handle) = world.get::<MeshMaterial3d<StandardMaterial>>(object) else {
            return;
        };
        let handle = handle.0.clone();
        let image = world
            .resource_mut::<Assets<Image>>()
            .add(image_of(size, self.bytes));
        let before = world.get::<PaintedRelief>(object).cloned();
        if let Some(before) = &before
            && let Some(mut uploads) = world.get_resource_mut::<DirtyTileUploadBuffer>()
        {
            uploads.discard(before.image.id());
        }
        let original = {
            let mut materials = world.resource_mut::<Assets<StandardMaterial>>();
            let Some(mut material) = materials.get_mut(&handle) else {
                return;
            };
            let original = Original::below(before.as_ref(), &material);
            material.normal_map_texture = Some(image.clone());
            material.flip_normal_map_y = false;
            original
        };
        world.entity_mut(object).insert(PaintedRelief {
            image,
            bound: true,
            original,
            relief: self.relief,
            look: self.look,
            is_behind: false,
        });
    }
}

fn image_of((width, height): (u32, u32), bytes: Vec<u8>) -> Image {
    Image::new(
        Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        TextureDimension::D2,
        bytes,
        TextureFormat::Rgb10a2Unorm,
        RenderAssetUsages::RENDER_WORLD | RenderAssetUsages::MAIN_WORLD,
    )
}

/// Slopes of an object's own normal map, if it has one.
struct Below<'a> {
    texture: Option<(&'a [u8], u32, u32)>,
    flipped: bool,
}
impl<'a> Below<'a> {
    fn new(original: &Original, images: &'a Assets<Image>) -> Self {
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
            texture,
            flipped: original.flipped,
        }
    }
    /// Painted relief on top of the object's own for a rectangle of texels.
    fn normals(
        &self,
        relief: &Relief,
        vertices: &Vertices,
        heights: &Heights,
        region: Region,
        ground: Ground,
    ) -> Vec<Vec3> {
        let size = relief.atlas().dimensions();
        let mut normals = relief.normals(vertices, heights, region, ground);
        for (i, normal) in (0u32..).zip(&mut normals) {
            let texel = (region.0 + i % region.2, region.1 + i / region.2);
            *normal = self.with(*normal, texel, size);
        }
        normals
    }
    /// The same at a texel.
    #[inline]
    fn with(&self, painted: Vec3, (x, y): (u32, u32), (width, height): (u32, u32)) -> Vec3 {
        let Some((data, w, h)) = self.texture else {
            return painted;
        };
        // Both textures cover the same UV square, at sizes of their own.
        let place = |v: u32, to: u32, from: u32| {
            (((v as u64 * 2 + 1) * from as u64 / (to as u64 * 2)) as u32).min(from - 1)
        };
        let i = (place(y, height, h) as usize * w as usize + place(x, width, w) as usize) * 4;
        let own = |c: usize| data[i + c] as f32 / 127.5 - 1.0;
        let own = Vec3::new(own(0), if self.flipped { -own(1) } else { own(1) }, own(2));
        // Slopes add up, whatever lies on top of what.
        let up = own.z.max(0.05);
        Vec3::new(
            painted.x / painted.z + own.x / up,
            painted.y / painted.z + own.y / up,
            1.0,
        )
        .normalize()
    }
}

/// Ten bits for each direction: eight show as steps on polished curves.
#[inline]
fn encoded(normal: Vec3) -> [u8; 4] {
    let bits = |v: f32| crate::uv_layer_scene::rounded((v * 0.5 + 0.5).clamp(0.0, 1.0) * 1023.0);
    (bits(normal.x) | bits(normal.y) << 10 | bits(normal.z) << 20 | 3 << 30).to_le_bytes()
}

/// Normals and tangents of a mesh that has both.
pub(crate) fn vertices(mesh: &Mesh) -> Option<Vertices<'_>> {
    let (
        Some(VertexAttributeValues::Float32x3(normals)),
        Some(VertexAttributeValues::Float32x4(tangents)),
    ) = (
        mesh.attribute(Mesh::ATTRIBUTE_NORMAL),
        mesh.attribute(Mesh::ATTRIBUTE_TANGENT),
    )
    else {
        return None;
    };
    Some(Vertices { normals, tangents })
}

/// Tangents for a mesh without any. `None` if it cannot have them.
pub(crate) fn new_tangents(mesh: &Mesh) -> Option<Vec<[f32; 4]>> {
    let (
        Some(VertexAttributeValues::Float32x3(positions)),
        Some(VertexAttributeValues::Float32x3(normals)),
        Some(VertexAttributeValues::Float32x2(uvs)),
    ) = (
        mesh.attribute(Mesh::ATTRIBUTE_POSITION),
        mesh.attribute(Mesh::ATTRIBUTE_NORMAL),
        mesh.attribute(Mesh::ATTRIBUTE_UV_0),
    )
    else {
        return None;
    };
    fn triangles<T: Copy + Into<u32>>(i: &[T]) -> impl Iterator<Item = [u32; 3]> + '_ {
        i.as_chunks::<3>().0.iter().map(|t| t.map(Into::into))
    }
    let tangents = |t: &mut dyn Iterator<Item = [u32; 3]>| {
        painting::relief::tangents(positions, normals, uvs, t)
    };
    Some(match mesh.indices() {
        Some(Indices::U16(i)) => tangents(&mut triangles(i)),
        Some(Indices::U32(i)) => tangents(&mut triangles(i)),
        None => {
            tangents(&mut (0..positions.len() as u32 / 3).map(|i| [0, 1, 2].map(|c| i * 3 + c)))
        }
    })
}

/// Rows worked out together when the whole texture is needed.
const BAND: u32 = 64;

/// Bring every object's normal map up to date with its painted height.
#[allow(clippy::too_many_arguments)]
pub(crate) fn upload_painted_relief(
    mut commands: Commands,
    painting: Res<MeshPaintingResource>,
    mut cache: ResMut<SurfaceCache>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut images: ResMut<Assets<Image>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut uploads: Option<ResMut<DirtyTileUploadBuffer>>,
    editors: Editors,
    mut query: Query<(
        Entity,
        &PaintableMesh,
        &MeshPaintTexture,
        &Mesh3d,
        &MeshMaterial3d<StandardMaterial>,
        Option<&mut PaintedRelief>,
        Option<&PaintedHeight>,
        Option<&Displaced>,
    )>,
) {
    for (entity, paintable, texture, mesh, handle, mut painted, height, displaced) in &mut query {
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
        let settings = height.copied().unwrap_or_default().0;
        let needed = settings.view != PaintedHeightView::Hidden
            && (document.has_height()
                || stroke.is_some_and(|s| s.style().changes_height(false) && !s.is_empty()));
        let ground = match displaced.is_some_and(Displaced::is_shown) {
            true => Ground::Displaced,
            false => Ground::Flat,
        };
        let look = (settings.amount, ground);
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
        if editors.sculpt(entity) {
            // Sculpting shows the painted height in its own way.
            if (texture.needs_full_upload || surface.has_dirty_tiles())
                && let Some(painted) = painted.as_mut()
            {
                painted.is_behind = true;
            }
            continue;
        }
        let size = surface.dimensions();
        let Some(atlas) = cache.atlas_soon(&meshes, mesh.0.id(), size) else {
            continue;
        };
        let known = painted
            .as_ref()
            .map(|p| p.relief.clone())
            .filter(|r| Arc::ptr_eq(r.atlas(), &atlas));
        let same_look = painted.as_ref().is_some_and(|p| p.look == look);
        let is_behind = painted.as_ref().is_some_and(|p| p.is_behind);
        let full =
            !bound || known.is_none() || texture.needs_full_upload || !same_look || is_behind;
        if !full && !surface.has_dirty_tiles() {
            continue;
        }
        if meshes
            .get(&mesh.0)
            .is_some_and(|m| !m.contains_attribute(Mesh::ATTRIBUTE_TANGENT))
        {
            // Tangents are no part of what identifies the geometry for painting.
            let Some(tangents) = meshes.get(&mesh.0).and_then(new_tangents) else {
                continue;
            };
            if let Some(mut mesh) = meshes.get_mut(&mesh.0) {
                mesh.insert_attribute(Mesh::ATTRIBUTE_TANGENT, tangents);
            }
        }
        let Some(vertices) = meshes.get(&mesh.0).and_then(vertices) else {
            continue;
        };
        let relief = known.unwrap_or_else(|| Arc::new(Relief::new(atlas)));
        if full && !relief.fits(&vertices) {
            continue;
        }
        let Some(original) = painted
            .as_ref()
            .map(|p| p.original.clone())
            .filter(|_| bound)
            .or_else(|| materials.get(&handle.0).map(Original::of))
        else {
            continue;
        };
        let (width, height) = size;
        let regions: Vec<Region> = if full {
            (0..height)
                .step_by(BAND as usize)
                .map(|y| (0, y, width, BAND.min(height - y)))
                .collect()
        } else {
            // A change of height tilts the texels next to it as well.
            surface
                .atlas
                .dirty_tiles()
                .map(|tile| {
                    let (x, y, w, h) = surface.atlas.get_tile_bounds(tile);
                    let (left, top) = (x.saturating_sub(1), y.saturating_sub(1));
                    let right = (x + w + 1).min(width);
                    let bottom = (y + h + 1).min(height);
                    (left, top, right - left, bottom - top)
                })
                .collect()
        };
        let patches = {
            let document = document.apart();
            let below = Below::new(&original, &images);
            let active = layers.at_work(surface.atlas.surface());
            let compose = |region: Region| {
                let mut heights = document.height_region(active, stroke, relief.reach(region));
                heights.values.iter_mut().for_each(|h| *h *= look.0);
                let normals = below.normals(&relief, &vertices, &heights, region, ground);
                let bytes: Vec<u8> = normals.into_iter().flat_map(encoded).collect();
                (region, bytes)
            };
            crate::projection_mapping::in_parallel(regions.len(), |i| vec![compose(regions[i])])
        };
        if !full {
            let id = painted.as_ref().expect("bound").image.id();
            let image = if uploads.is_some() {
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
        // Bands arrive in the order they were finished.
        let mut bytes = vec![0; width as usize * height as usize * 4];
        for (region, patch) in &patches {
            copy_region(&mut bytes, width as usize, *region, patch);
        }
        let image = images.add(image_of(size, bytes));
        if let Some(uploads) = uploads.as_mut()
            && let Some(painted) = &painted
        {
            uploads.discard(painted.image.id());
        }
        let Some(mut material) = materials.get_mut(&handle.0) else {
            continue;
        };
        material.normal_map_texture = Some(image.clone());
        material.flip_normal_map_y = false;
        let next = PaintedRelief {
            image,
            bound: true,
            original,
            relief,
            look,
            is_behind: false,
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
    fn slopes_of_paint_and_of_the_objects_own_map_add_up() {
        let tilt = Vec3::new(0.6, 0.0, 0.8);
        let byte = |v: f32| ((v + 1.0) * 127.5).round() as u8;
        let data = [byte(0.6), byte(0.0), byte(0.8), 255];
        let below = |flipped| Below {
            texture: Some((&data, 1, 1)),
            flipped,
        };
        let both = below(false).with(tilt, (3, 2), (8, 8));
        assert!((both.x / both.z - 1.5).abs() < 0.03, "{both}");
        let flat = Below {
            texture: None,
            flipped: false,
        };
        assert_eq!(flat.with(tilt, (0, 0), (8, 8)), tilt);
        assert!(below(true).with(Vec3::Z, (0, 0), (8, 8)).x > 0.5);
        assert_eq!(encoded(Vec3::Z)[3] >> 6, 3);
    }
}
