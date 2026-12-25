//! Brings models of other programs into the scene.
//!
//! The formats only fill a [`Draft`]. Everything they have in common, such as missing
//! normals, sizes and placement, happens here, away from the scene and its thread.
//! `place` then adds the finished objects in one step.

mod accessor;
mod gltf_file;
mod mtl;
mod obj;
mod place;
mod ply;
mod polygon;
mod source;
mod stl;
mod surface;
mod text;
mod textures;

use bevy::asset::RenderAssetUsages;
use bevy::camera::primitives::Aabb;
use bevy::mesh::{Indices, PrimitiveTopology};
use bevy::prelude::*;
use rayon::prelude::*;
use std::collections::HashMap;
use std::path::Path;
use surface::Surface;
use textures::Texture;

pub(crate) use place::import;
#[cfg(feature = "atmosphere")]
pub(crate) use textures::read_picture;
#[cfg(all(test, feature = "atmosphere"))]
pub(crate) use textures::tests::png;

/// Most triangles, and most vertices, of a model. More could not be numbered with 32
/// bits. Long before that the memory decides, see [`room_for`].
const MOST: usize = 1 << 30;
/// Memory for each vertex and triangle of a model until it is in the scene.
const VERTEX_BYTES: usize = 130;
const TRIANGLE_BYTES: usize = 100;
/// Models with a longest side outside these limits are hard to see and to paint.
const SENSIBLE_SIZES: std::ops::RangeInclusive<f32> = 0.05..=50.0;
/// The longest side that other models are brought near to.
const COMFORTABLE_SIZE: f32 = 2.0;

const VERTEX_COLORS: &str = "Colours stored in vertices were left out.";

fn too_large() -> String {
    format!(
        "The model has more than {} million triangles, which is the most that can be numbered. Reduce it and import it again.",
        MOST / 1_000_000
    )
}

/// Refuse a model for which there is not enough memory, before anything is allocated
/// for it. The numbers come from the file and may be wrong.
fn room_for(vertices: usize, triangles: usize) -> Result<(), String> {
    if vertices > MOST || triangles > MOST {
        return Err(too_large());
    }
    let bytes = vertices * VERTEX_BYTES + triangles * TRIANGLE_BYTES;
    painting::memory::room_for(bytes as u64)
        .map_err(|shortage| format!("The model is too large for now. {shortage}"))
}

/// Turns models of formats whose upward axis is Z.
fn upright() -> Mat4 {
    Mat4::from_cols(Vec4::X, Vec4::NEG_Z, Vec4::Y, Vec4::W)
}

/// A model as its file describes it.
#[derive(Default)]
#[cfg_attr(test, derive(Debug))]
struct Draft<'a> {
    parts: Vec<Part>,
    materials: Vec<Material>,
    textures: Vec<Texture<'a>>,
    /// What the user should know about data that was not used.
    notes: Vec<String>,
}

impl Draft<'_> {
    fn note(&mut self, note: impl Into<String>) {
        let note = note.into();
        if !self.notes.contains(&note) {
            self.notes.push(note);
        }
    }
}

#[cfg_attr(test, derive(Debug))]
struct Part {
    name: String,
    place: Mat4,
    surface: Surface,
    material: Option<usize>,
}

/// A material, with its textures as places in the draft's list.
#[derive(Clone, Default)]
#[cfg_attr(test, derive(Debug))]
struct Material {
    standard: StandardMaterial,
    color: Option<usize>,
    /// Roughness and metalness.
    surface: Option<usize>,
    normal: Option<usize>,
    emissive: Option<usize>,
    occlusion: Option<usize>,
    /// Whether the file asks for textures that end at their border.
    clamped: bool,
}

impl Material {
    fn textures(&self) -> impl Iterator<Item = usize> {
        [
            self.color,
            self.surface,
            self.normal,
            self.emissive,
            self.occlusion,
        ]
        .into_iter()
        .flatten()
    }
}

/// An object ready to be added to the scene.
struct Object {
    name: String,
    transform: Transform,
    mesh: Mesh,
    bounds: Aabb,
    material: Option<usize>,
}

/// A model ready to be added to the scene. It rests on the ground, centred on the
/// world's axis.
pub(crate) struct Model {
    name: String,
    objects: Vec<Object>,
    materials: Vec<Material>,
    textures: Vec<Option<Image>>,
    triangles: usize,
    size: Vec3,
    notes: Vec<String>,
}

/// Read a model file. The scene has room for `room` more objects.
fn read(path: &Path, room: usize) -> Result<Model, String> {
    let extension = path.extension().unwrap_or_default();
    let extension = extension.to_string_lossy().to_lowercase();
    if !["glb", "gltf", "obj", "stl", "ply"].contains(&&extension[..]) {
        return Err("Choose a .glb, .gltf, .obj, .stl or .ply file.".into());
    }
    let (source, bytes) = source::Source::open(path)?;
    let name = path.file_stem().unwrap_or_default().to_string_lossy();
    let draft = match &extension[..] {
        "obj" => obj::read(&bytes, &source, &name),
        "stl" => stl::read(&bytes, &name),
        "ply" => ply::read(&bytes, &name),
        _ => gltf_file::read(&bytes, &source),
    }?;
    prepare(draft, name.into_owned(), room)
}

fn prepare(mut draft: Draft, name: String, room: usize) -> Result<Model, String> {
    let parts = std::mem::take(&mut draft.parts);
    let count = parts.len();
    let mut parts: Vec<Part> = parts
        .into_par_iter()
        .map(|part| {
            let surface = part.surface.finish()?;
            Ok(Part { surface, ..part })
        })
        .filter(|part: &Result<Part, String>| {
            !part.as_ref().is_ok_and(|p| p.surface.triangles.is_empty())
        })
        .collect::<Result<_, _>>()?;
    if parts.len() < count && !parts.is_empty() {
        draft.note("Parts without any surface were left out.");
    }
    let repeats: Vec<bool> = parts
        .par_iter_mut()
        .map(|part| part.surface.settle_uvs())
        .collect();
    let mut repeated = vec![false; draft.textures.len()];
    for (part, _) in parts.iter().zip(repeats).filter(|(_, repeats)| *repeats) {
        let material = part.material.map(|m| &draft.materials[m]);
        for texture in material
            .filter(|m| !m.clamped)
            .into_iter()
            .flat_map(|m| m.textures())
        {
            repeated[texture] = true;
        }
    }
    if parts.len() > room {
        parts = join(parts);
        draft.note("Parts with the same material were joined, because a scene holds 256 objects.");
    }
    if parts.len() > room {
        return Err(format!(
            "The model has {} separate parts, but the scene has room for {room} more objects. \
             Join some of them in the program that made the model.",
            parts.len()
        ));
    }
    parts.par_iter_mut().for_each(center_origin);
    let (scale, size) = arrange(&mut parts)?;
    if scale != 1.0 {
        draft.note(format!(
            "The model was scaled by {scale} to a workable size."
        ));
    }
    let materials = &draft.materials;
    let made: Vec<_> = parts
        .into_par_iter()
        .filter_map(|part| object(part, materials))
        .collect();
    if made.iter().any(|(_, shaded)| !shaded) {
        draft.note("A normal map was left out, because it does not fit the surface.");
    }
    let objects: Vec<Object> = made.into_iter().map(|(object, _)| object).collect();
    if objects.is_empty() {
        return Err("There are no surfaces in this model.".into());
    }
    let mut textures = textures::make_all(&draft.textures)?;
    if textures.iter().any(Option::is_none) {
        draft.note("Some images could not be read. Use PNG, JPEG, WebP, TGA or BMP.");
    }
    for (texture, repeated) in textures.iter_mut().zip(repeated) {
        if let Some(texture) = texture.as_mut().filter(|_| repeated) {
            texture.sampler = crate::project_assets::repeating();
        }
    }
    Ok(Model {
        name,
        triangles: objects
            .iter()
            .map(|o| o.mesh.indices().map_or(0, Indices::len) / 3)
            .sum(),
        objects,
        materials: draft.materials,
        textures,
        size,
        notes: draft.notes,
    })
}

/// Join all parts of one material into one part in the space of the model.
fn join(parts: Vec<Part>) -> Vec<Part> {
    let mut joined: Vec<Part> = Vec::new();
    let mut known: HashMap<Option<usize>, usize> = HashMap::new();
    for mut part in parts {
        part.surface.bake(&part.place);
        part.place = Mat4::IDENTITY;
        match known.get(&part.material) {
            Some(at) => joined[*at].surface.append(part.surface),
            None => {
                known.insert(part.material, joined.len());
                joined.push(part);
            }
        }
    }
    joined.retain(|part| !part.surface.triangles.is_empty());
    joined
}

/// The box around points brought to their place.
fn bounds(positions: &[[f32; 3]], place: &Mat4) -> (Vec3, Vec3) {
    let empty = || (Vec3::INFINITY, Vec3::NEG_INFINITY);
    positions
        .par_iter()
        .fold(empty, |(low, high), p| {
            let p = place.transform_point3((*p).into());
            (low.min(p), high.max(p))
        })
        .reduce(empty, |a, b| (a.0.min(b.0), a.1.max(b.1)))
}

/// Move the origin of an object into it if the file has it elsewhere. An object is
/// turned about its origin, and the handles for moving it appear there.
fn center_origin(part: &mut Part) {
    let (low, high) = bounds(&part.surface.positions, &Mat4::IDENTITY);
    let margin = (high - low) * 0.05;
    if low.cmple(margin).all() && high.cmpge(-margin).all() {
        return;
    }
    let center = (low + high) * 0.5;
    let positions = part.surface.positions.par_iter_mut();
    positions.for_each(|p| *p = (Vec3::from(*p) - center).to_array());
    part.place *= Mat4::from_translation(center);
}

/// Stand the model on the ground, centred, at a workable size. Returns its scale and
/// size.
fn arrange(parts: &mut [Part]) -> Result<(f32, Vec3), String> {
    let (mut low, mut high) = (Vec3::INFINITY, Vec3::NEG_INFINITY);
    for part in &*parts {
        let (l, h) = bounds(&part.surface.positions, &part.place);
        (low, high) = (low.min(l), high.max(h));
    }
    let size = high - low;
    let longest = size.max_element();
    if parts.is_empty() || longest == 0.0 {
        return Err("There are no surfaces in this model.".into());
    }
    if !longest.is_finite() {
        return Err("The model has vertices at impossible places.".into());
    }
    // Powers of ten keep the numbers of the file readable.
    let scale = match SENSIBLE_SIZES.contains(&longest) {
        true => 1.0,
        false => 10.0f32.powf((COMFORTABLE_SIZE / longest).log10().round()),
    };
    let foot = Vec3::new((low.x + high.x) * 0.5, low.y, (low.z + high.z) * 0.5);
    let place = Mat4::from_scale(Vec3::splat(scale)) * Mat4::from_translation(-foot);
    for part in parts {
        part.place = place * part.place;
    }
    Ok((scale, size * scale))
}

/// The transform of an object, if one can express this place. Mirrored and sheared
/// objects cannot.
fn transform(place: &Mat4) -> Option<Transform> {
    let transform = Transform::from_matrix(*place);
    let again = transform.to_matrix();
    let close = (0..3).all(|i| {
        let (wanted, column) = (place.col(i), again.col(i));
        wanted.distance(column) <= 1.0e-4 * wanted.length()
    });
    let determinant = place.determinant();
    (close && determinant.is_finite() && determinant > 1.0e-24).then_some(transform)
}

/// Finish an object. The flag tells whether its normal map can be shown.
fn object(mut part: Part, materials: &[Material]) -> Option<(Object, bool)> {
    let transform = transform(&part.place).unwrap_or_else(|| {
        let origin = part.place.w_axis.truncate();
        let mut linear = part.place;
        linear.w_axis = Vec4::W;
        part.surface.bake(&linear);
        Transform::from_translation(origin)
    });
    if part.surface.triangles.is_empty() {
        return None;
    }
    let (low, high) = bounds(&part.surface.positions, &Mat4::IDENTITY);
    let Surface {
        positions,
        normals,
        uvs,
        triangles,
    } = part.surface;
    let mut mesh = Mesh::new(
        PrimitiveTopology::TriangleList,
        RenderAssetUsages::default(),
    );
    mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, positions);
    mesh.insert_attribute(Mesh::ATTRIBUTE_NORMAL, normals);
    let textured = !uvs.is_empty();
    if textured {
        mesh.insert_attribute(Mesh::ATTRIBUTE_UV_0, uvs);
    }
    mesh.insert_indices(Indices::U32(triangles.into_flattened()));
    let bumpy = part.material.is_some_and(|m| materials[m].normal.is_some());
    let shaded = !(bumpy && textured) || mesh.generate_tangents().is_ok();
    let object = Object {
        name: clean_name(&part.name),
        transform,
        mesh,
        bounds: Aabb::from_min_max(low, high),
        material: part.material,
    };
    Some((object, shaded))
}

/// A name that a project can hold.
fn clean_name(name: &str) -> String {
    let mut clean: String = name.chars().filter(|c| !c.is_control()).collect();
    let end = clean.floor_char_boundary(200);
    clean.truncate(end);
    match clean.trim() {
        "" => "Object".into(),
        name => name.into(),
    }
}

#[cfg(test)]
pub(crate) mod tests;
