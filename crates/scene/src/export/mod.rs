//! Writes objects with their current textures for other programs.
//!
//! The scene is copied first; everything slow happens on another thread. Files appear
//! under their name only once they are complete.

mod glb;
#[cfg(feature = "mesh_painting")]
mod shape;
mod wavefront;

use crate::surface_cache::copied;
use bevy::image::{ImageAddressMode, ImageSampler};
use bevy::mesh::{Indices, VertexAttributeValues};
use bevy::prelude::*;
use bevy::render::render_resource::TextureFormat;
use rayon::prelude::*;
use std::collections::HashMap;
use std::fs::File;
use std::io::BufWriter;
use std::path::{Path, PathBuf};

/// One object with its place in the world.
#[derive(Default)]
struct Piece {
    name: String,
    place: Transform,
    positions: Vec<[f32; 3]>,
    normals: Vec<[f32; 3]>,
    /// Empty where the normal map was made without particular ones.
    tangents: Vec<[f32; 4]>,
    /// Empty if the object has none.
    uvs: Vec<[f32; 2]>,
    indices: Vec<u32>,
    material: usize,
}

/// A material, with its textures as places in the list of the scene.
struct Look {
    from: StandardMaterial,
    color: Option<usize>,
    /// Roughness in green and metalness in blue.
    surface: Option<usize>,
    normal: Option<usize>,
    occlusion: Option<usize>,
    emissive: Option<usize>,
}

struct Picture {
    width: u32,
    height: u32,
    rgba: Vec<u8>,
    srgb: bool,
    repeats: bool,
}

#[derive(Default)]
struct Scene {
    pieces: Vec<Piece>,
    looks: Vec<Look>,
    pictures: Vec<Picture>,
    /// Surfaces that are still to be made, each for one of the pieces.
    #[cfg(feature = "mesh_painting")]
    shapes: Vec<(usize, shape::Shape)>,
}

/// What to write, and whether it may take the place of files.
#[derive(Clone, Copy)]
pub(crate) struct Choice {
    pub selected_only: bool,
    /// Leave out the shape that painted height gives an object on screen.
    pub own_geometry: bool,
    pub replace: bool,
}

pub(crate) fn export(world: &mut World, path: &str, choice: Choice) {
    const OPERATION: &str = "Export";
    let path = PathBuf::from(path.trim());
    let replace = choice.replace;
    let scene = check(&path, replace).and_then(|()| copy(world, choice));
    crate::project::run_file_work(world, OPERATION, "Exporting the model.", move || {
        #[cfg_attr(not(feature = "mesh_painting"), allow(unused_mut))]
        let mut scene = scene?;
        #[cfg(feature = "mesh_painting")]
        scene.make_shapes()?;
        let count = scene.pieces.len();
        match is_binary(&path) {
            true => glb::write(&scene, &path, replace)?,
            false => wavefront::write(&scene, &path, replace)?,
        }
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        let objects = if count == 1 { "object" } else { "objects" };
        let message = format!("Exported {count} {objects} to {name}.");
        Ok(Box::new(move |_: &mut World| Ok(message)))
    });
}

/// Tell interfaces how many objects are shown in another shape than their own.
pub(crate) fn report_displaced(world: &mut World) {
    let mut count = |selected_only| {
        let entities = exported(world, selected_only).into_iter();
        entities
            .filter(|entity| is_displaced(world, *entity))
            .count()
    };
    let message = pentimento_ipc::BevyToUi::DisplacedObjects {
        all: count(false),
        selected: count(true),
    };
    if let Some(mut outbound) = world.get_resource_mut::<crate::OutboundUiMessages>() {
        outbound.send(message);
    }
}

#[cfg(feature = "mesh_painting")]
use shape::is_displaced;
#[cfg(not(feature = "mesh_painting"))]
fn is_displaced(_: &World, _: Entity) -> bool {
    false
}

#[cfg(feature = "mesh_painting")]
impl Scene {
    /// Work out the displayed surfaces, one after the other to need less memory.
    fn make_shapes(&mut self) -> Result<(), String> {
        for (at, shape) in std::mem::take(&mut self.shapes) {
            let (whole, normals) = shape.make()?;
            let piece = &mut self.pieces[at];
            piece.positions = whole.positions;
            piece.normals = whole.normals;
            piece.tangents = whole.tangents;
            piece.uvs = whole.uvs;
            piece.indices = whole.indices;
            self.looks[piece.material].normal = Some(self.pictures.len());
            self.pictures.push(normals);
        }
        Ok(())
    }
}

fn is_binary(path: &Path) -> bool {
    path.extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("glb"))
}

fn check(path: &Path, replace: bool) -> Result<(), String> {
    if !path.is_absolute() {
        return Err("Enter the full path of the new file, starting with /.".into());
    }
    let obj = path
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("obj"));
    if !obj && !is_binary(path) {
        return Err("Choose a name ending in .glb or .obj.".into());
    }
    if !path.parent().is_some_and(Path::is_dir) {
        return Err("The folder for the new file does not exist.".into());
    }
    if path.exists() && !replace {
        return Err(taken(path));
    }
    Ok(())
}

fn taken(path: &Path) -> String {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    format!("There is a file {name} already. Choose another name.")
}

/// Copy what is shown, which includes paint and the state of a sculpted object.
fn copy(world: &mut World, choice: Choice) -> Result<Scene, String> {
    let entities = exported(world, choice.selected_only);
    if entities.is_empty() {
        return Err(match choice.selected_only {
            true => "Select the objects to export first.".into(),
            false => "There are no objects to export.".into(),
        });
    }
    #[cfg(feature = "mesh_painting")]
    for entity in &entities {
        // A material that is not there yet would be missing from the file.
        if let Some(painted) = world.get::<crate::PaintableMesh>(*entity) {
            crate::live_layers::settled(world, painted.mesh_id, |_, _| true)?;
        }
    }
    let meshes = world.resource::<Assets<Mesh>>();
    let materials = world.resource::<Assets<StandardMaterial>>();
    let images = world.resource::<Assets<Image>>();
    let mut scene = Scene::default();
    let mut known = HashMap::new();
    let mut placed = HashMap::new();
    // Memory that the work after this copy needs, over all objects.
    let mut later = 0;
    for entity in entities {
        let name = world.get::<Name>(entity).map_or("Object", |n| n.as_str());
        let handle = world.get::<MeshMaterial3d<StandardMaterial>>(entity);
        let handle = handle.ok_or("An object has no material.")?;
        let place = world.get::<Transform>(entity).copied().unwrap_or_default();
        #[cfg(feature = "mesh_painting")]
        if !choice.own_geometry && is_displaced(world, entity) {
            let from = materials.get(&handle.0);
            let from = from.ok_or("A material is still loading.")?;
            if let Some(shape) = shape::Shape::of(world, entity, name, from)? {
                later += shape.bytes();
                painting::memory::room_for(later).map_err(|shortage| {
                    format!(
                        "{name} cannot be exported in its displayed shape now. {shortage} Its own \
                         geometry needs less."
                    )
                })?;
                // Its normal map fits nothing else, so it has a material of its own.
                let from = StandardMaterial {
                    normal_map_texture: None,
                    ..from.clone()
                };
                let look = look(&from, images, &mut placed, &mut scene.pictures);
                scene.looks.push(look);
                scene.shapes.push((scene.pieces.len(), shape));
                scene.pieces.push(Piece {
                    name: name.to_owned(),
                    place,
                    material: scene.looks.len() - 1,
                    ..default()
                });
                continue;
            }
        }
        let mesh = world.get::<Mesh3d>(entity).and_then(|m| meshes.get(&m.0));
        #[cfg(feature = "sculpting")]
        let sculpted = sculpted(world, entity);
        #[cfg(feature = "sculpting")]
        let mesh = sculpted.as_ref().or(mesh);
        // The copy here, and the file, which is put together in memory.
        let bytes = mesh.map_or(0, crate::surface_cache::size);
        later += bytes * 2;
        painting::memory::room_for(bytes + later)
            .map_err(|shortage| format!("{name} cannot be exported now. {shortage}"))?;
        let material = match known.get(&handle.0.id()) {
            Some(at) => *at,
            None => {
                let from = materials
                    .get(&handle.0)
                    .ok_or("A material is still loading.")?;
                let look = look(from, images, &mut placed, &mut scene.pictures);
                scene.looks.push(look);
                known.insert(handle.0.id(), scene.looks.len() - 1);
                scene.looks.len() - 1
            }
        };
        scene.pieces.push(Piece {
            name: name.to_owned(),
            place,
            material,
            ..piece(mesh.ok_or("An object is still loading.")?)
                .ok_or_else(|| format!("{name} has no triangles to export."))?
        });
    }
    Ok(scene)
}

fn exported(world: &mut World, selected_only: bool) -> Vec<Entity> {
    #[cfg(feature = "selection")]
    type Exported = (
        With<Mesh3d>,
        With<crate::Selectable>,
        Without<crate::CanvasPlane>,
    );
    #[cfg(all(not(feature = "selection"), feature = "mesh_painting"))]
    type Exported = (
        With<Mesh3d>,
        Without<crate::CanvasPlane>,
        Without<crate::painted_height::HeightPiece>,
    );
    #[cfg(not(any(feature = "selection", feature = "mesh_painting")))]
    type Exported = (With<Mesh3d>, Without<crate::CanvasPlane>);
    let mut query = world.query_filtered::<(Entity, Option<&Visibility>), Exported>();
    let mut entities: Vec<Entity> = query
        .iter(world)
        .filter(|(_, visible)| selected_only || visible != &Some(&Visibility::Hidden))
        .map(|(entity, _)| entity)
        .collect();
    #[cfg(feature = "selection")]
    entities.retain(|e| !selected_only || world.get::<crate::Selected>(*e).is_some());
    entities.sort();
    entities
}

/// The surface being sculpted, which its mesh follows only when sculpting ends.
#[cfg(feature = "sculpting")]
fn sculpted(world: &World, entity: Entity) -> Option<Mesh> {
    let state = world.get_resource::<crate::SculptState>()?;
    let active = state.active && state.target_entity == Some(entity);
    let data = world.get_resource::<crate::sculpt_mode::SculptingData>()?;
    let surface = data.chunked_mesh.as_ref().filter(|_| active)?;
    Some(surface.to_bevy_mesh())
}

fn piece(mesh: &Mesh) -> Option<Piece> {
    let floats = |attribute| match mesh.attribute(attribute) {
        Some(VertexAttributeValues::Float32x3(values)) => Some(copied(values)),
        _ => None,
    };
    let positions = floats(Mesh::ATTRIBUTE_POSITION)?;
    let count = positions.len();
    let indices: Vec<u32> = match mesh.indices() {
        Some(Indices::U32(indices)) => copied(indices),
        Some(Indices::U16(indices)) => indices.iter().map(|i| u32::from(*i)).collect(),
        None => (0..count as u32).collect(),
    };
    if indices.is_empty() || !indices.len().is_multiple_of(3) {
        return None;
    }
    Some(Piece {
        normals: floats(Mesh::ATTRIBUTE_NORMAL).filter(|n| n.len() == count)?,
        uvs: match mesh.attribute(Mesh::ATTRIBUTE_UV_0) {
            Some(VertexAttributeValues::Float32x2(uvs)) if uvs.len() == count => copied(uvs),
            _ => Vec::new(),
        },
        positions,
        indices,
        ..default()
    })
}

fn look(
    from: &StandardMaterial,
    images: &Assets<Image>,
    placed: &mut HashMap<AssetId<Image>, Option<usize>>,
    pictures: &mut Vec<Picture>,
) -> Look {
    let mut place = |texture: &Option<Handle<Image>>| {
        let id = texture.as_ref()?.id();
        *placed.entry(id).or_insert_with(|| {
            pictures.push(picture(images.get(id)?)?);
            Some(pictures.len() - 1)
        })
    };
    Look {
        color: place(&from.base_color_texture),
        surface: place(&from.metallic_roughness_texture),
        normal: place(&from.normal_map_texture),
        occlusion: place(&from.occlusion_texture),
        emissive: place(&from.emissive_texture),
        from: from.clone(),
    }
}

fn picture(image: &Image) -> Option<Picture> {
    if image.texture_descriptor.format == TextureFormat::Rgb10a2Unorm {
        return Some(Picture {
            width: image.width(),
            height: image.height(),
            rgba: eight_bits(image.data.as_ref()?),
            srgb: false,
            repeats: false,
        });
    }
    let (swapped, srgb) = match image.texture_descriptor.format {
        TextureFormat::Rgba8UnormSrgb => (false, true),
        TextureFormat::Rgba8Unorm => (false, false),
        TextureFormat::Bgra8UnormSrgb => (true, true),
        TextureFormat::Bgra8Unorm => (true, false),
        _ => return None,
    };
    let mut rgba = image.data.clone()?;
    if swapped {
        rgba.par_chunks_exact_mut(4).for_each(|p| p.swap(0, 2));
    }
    Some(Picture {
        width: image.width(),
        height: image.height(),
        rgba,
        srgb,
        repeats: matches!(&image.sampler, ImageSampler::Descriptor(d)
            if d.address_mode_u == ImageAddressMode::Repeat),
    })
}

/// Painted relief has ten bits for each direction.
fn eight_bits(texels: &[u8]) -> Vec<u8> {
    let texels = texels.as_chunks::<4>().0.par_iter();
    texels
        .flat_map_iter(|texel| {
            let bits = u32::from_le_bytes(*texel);
            let part = |at: u32| (((bits >> at & 1023) * 255 + 511) / 1023) as u8;
            [part(0), part(10), part(20), 255]
        })
        .collect()
}

impl Picture {
    fn png(&self, rgba: &[u8]) -> Result<Vec<u8>, String> {
        let mut bytes = Vec::new();
        let mut encoder = png::Encoder::new(&mut bytes, self.width, self.height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.set_compression(png::Compression::Fast);
        if self.srgb {
            encoder.set_source_srgb(png::SrgbRenderingIntent::Perceptual);
        }
        encoder
            .write_header()
            .and_then(|mut writer| {
                writer.write_image_data(rgba)?;
                writer.finish()
            })
            .map_err(|e| format!("A texture could not be written: {e}"))?;
        Ok(bytes)
    }
}

/// Write a file beside its final place and move it there once it is complete.
pub(crate) fn write_file(
    path: &Path,
    replace: bool,
    write: impl FnOnce(&mut BufWriter<File>) -> std::io::Result<()>,
) -> Result<(), String> {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let failed = |e: std::io::Error| format!("Cannot write {name}: {e}");
    let temporary = path.with_file_name(format!(".{name}.{}.tmp", std::process::id()));
    let result = (|| {
        let file = File::options()
            .write(true)
            .create_new(true)
            .open(&temporary)
            .map_err(failed)?;
        let mut writer = BufWriter::with_capacity(1 << 20, file);
        write(&mut writer).map_err(failed)?;
        let file = writer.into_inner().map_err(|e| failed(e.into_error()))?;
        file.sync_all().map_err(failed)?;
        if path.exists() && !replace {
            return Err(taken(path));
        }
        std::fs::rename(&temporary, path).map_err(failed)
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&temporary);
    }
    result
}

#[cfg(test)]
mod tests;
