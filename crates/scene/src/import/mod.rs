//! Brings models of other programs into the scene.
//!
//! The formats only fill a [`Draft`]. Everything they have in common, such as missing
//! normals, sizes and placement, happens here, away from the scene and its thread.
//! `place` then adds the finished objects in one step.

mod accessor;
mod finish;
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
use std::path::Path;
use surface::Surface;
use textures::Texture;

#[cfg(not(target_arch = "wasm32"))]
pub(crate) use place::{import, import_at_source};
#[cfg(feature = "atmosphere")]
pub(crate) use textures::read_picture;
#[cfg(all(test, feature = "atmosphere"))]
pub(crate) use textures::tests::png;

/// Memory for each vertex and triangle of a model until it is in the scene.
const VERTEX_BYTES: usize = 130;
const TRIANGLE_BYTES: usize = 100;
/// Models with a longest side outside these limits are hard to see and to paint.
const SENSIBLE_SIZES: std::ops::RangeInclusive<f32> = 0.05..=50.0;
/// The longest side that other models are brought near to.
const COMFORTABLE_SIZE: f32 = 2.0;

const VERTEX_COLORS: &str = "Colours stored in vertices were left out.";

/// Index buffers number the vertices and corners of one mesh. Splitting
/// a model into independent objects gives each its own index space.
fn check_indices(vertices: usize, triangles: usize) -> Result<(), &'static str> {
    if vertices > u32::MAX as usize || triangles > u32::MAX as usize / 3 {
        return Err(
            "One mesh exceeds the 32-bit vertex or corner index range. Split it into separate objects and import it again.",
        );
    }
    Ok(())
}

/// The total memory estimate can cover any number of independently indexed parts.
fn geometry_bytes(vertices: usize, triangles: usize) -> u64 {
    (vertices as u64)
        .saturating_mul(VERTEX_BYTES as u64)
        .saturating_add((triangles as u64).saturating_mul(TRIANGLE_BYTES as u64))
}

fn check_memory(bytes: u64) -> Result<(), String> {
    painting::memory::room_for(bytes)
        .map_err(|shortage| format!("The model is too large for now. {shortage}"))
}

fn room_for(vertices: usize, triangles: usize) -> Result<(), String> {
    check_memory(geometry_bytes(vertices, triangles))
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
    waves: crate::waves::Waves,
    finish: finish::Inputs,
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
        .chain(self.finish.maps)
        .flatten()
    }
}

/// An object ready to be added to the scene.
struct Object {
    animation: Option<crate::animation::Animation>,
    name: String,
    transform: Transform,
    mesh: Mesh,
    bounds: Aabb,
    material: Option<usize>,
}

/// Choose whether an imported assembly should keep its file coordinate system.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ImportPlacement {
    /// Center the model, scale extreme dimensions and look for free space.
    #[default]
    Arrange,
    /// Keep file units, local origins and node placement.
    Source,
}

/// A model ready to be added to the scene.
pub(crate) struct Model {
    placement: ImportPlacement,
    name: String,
    objects: Vec<Object>,
    materials: Vec<Material>,
    textures: Vec<Option<Image>>,
    #[cfg(feature = "mesh_painting")]
    finishes: Vec<Option<finish::Finish>>,
    triangles: usize,
    size: Vec3,
    notes: Vec<String>,
}

/// Read a model file, preserving its separate parts.
#[cfg(all(test, not(target_arch = "wasm32")))]
fn read(path: &Path) -> Result<Model, String> {
    read_at(path, ImportPlacement::Arrange)
}

#[cfg(not(target_arch = "wasm32"))]
fn read_at(path: &Path, placement: ImportPlacement) -> Result<Model, String> {
    let extension = model_format(path)?;
    let (source, bytes) = source::Source::open(path)?;
    read_bytes(path, &extension, &source, &bytes, placement)
}

fn model_format(path: &Path) -> Result<String, String> {
    let extension = path
        .extension()
        .unwrap_or_default()
        .to_string_lossy()
        .to_ascii_lowercase();
    if !matches!(extension.as_str(), "glb" | "gltf" | "obj" | "stl" | "ply") {
        return Err("Choose a .glb, .gltf, .obj, .stl or .ply file.".into());
    }
    Ok(extension)
}

/// Import a self-contained file without granting access to the host filesystem.
pub fn import_model_bytes(world: &mut World, name: &str, bytes: &[u8]) -> Result<String, String> {
    import_model_files(world, name, bytes, [])
}

/// Import a model and its selected dependencies. Relative file names such as
/// `textures/cover.png` and flat browser selections both work. Reads are
/// confined to the supplied bytes, with no network or filesystem fallback.
pub fn import_model_files(
    world: &mut World,
    name: &str,
    bytes: &[u8],
    companions: impl IntoIterator<Item = (String, Vec<u8>)>,
) -> Result<String, String> {
    import_model_files_with_placement(world, name, bytes, companions, ImportPlacement::Arrange)
}

/// As `import_model_files`, with explicit placement for files in a shared coordinate system.
pub fn import_model_files_with_placement(
    world: &mut World,
    name: &str,
    bytes: &[u8],
    companions: impl IntoIterator<Item = (String, Vec<u8>)>,
    placement: ImportPlacement,
) -> Result<String, String> {
    let path = Path::new(name);
    let extension = model_format(path)?;
    let source = source::Source::selected(companions)?;
    let model = read_bytes(path, &extension, &source, bytes, placement)?;
    let most = crate::graphics_limits::largest_buffer(world);
    for object in &model.objects {
        crate::graphics_limits::check(&object.mesh, most)?;
    }
    place::add(world, model)
}

fn read_bytes(
    path: &Path,
    extension: &str,
    source: &source::Source,
    bytes: &[u8],
    placement: ImportPlacement,
) -> Result<Model, String> {
    let name = path.file_stem().unwrap_or_default().to_string_lossy();
    let draft = match extension {
        "obj" => obj::read(bytes, source, &name),
        "stl" => stl::read(bytes, &name),
        "ply" => ply::read(bytes, &name),
        _ => gltf_file::read(bytes, source),
    }?;
    source.check_space()?;
    prepare(draft, name.into_owned(), placement)
}

fn prepare(mut draft: Draft, name: String, placement: ImportPlacement) -> Result<Model, String> {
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
        .map(|part| match placement {
            ImportPlacement::Arrange => part.surface.settle_uvs(),
            ImportPlacement::Source => part
                .surface
                .uvs
                .iter()
                .flatten()
                .any(|v| !(0.0..=1.).contains(v)),
        })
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
    if placement == ImportPlacement::Arrange {
        parts.par_iter_mut().for_each(center_origin);
    }
    let (scale, size) = arrange(&mut parts, placement)?;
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
    #[cfg(feature = "mesh_painting")]
    let finishes = finish::prepare(&objects, &draft.materials, &textures, &mut draft.notes)?;
    #[cfg(not(feature = "mesh_painting"))]
    if draft.materials.iter().any(|m| m.finish.present()) {
        draft.note("This build cannot display the model's glass, sheen or painted coat.");
    }
    Ok(Model {
        placement,
        #[cfg(feature = "mesh_painting")]
        finishes,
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
    // Bind positions and joint transforms share this origin.
    if part.surface.animation.is_some() {
        return;
    }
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
fn arrange(parts: &mut [Part], placement: ImportPlacement) -> Result<(f32, Vec3), String> {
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
    if placement == ImportPlacement::Source {
        return Ok((1., size));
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
        animation,
        colors,
        positions,
        normals,
        uvs,
        uv1,
        triangles,
    } = part.surface;
    let mut mesh = Mesh::new(
        PrimitiveTopology::TriangleList,
        RenderAssetUsages::default(),
    );
    mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, positions);
    mesh.insert_attribute(Mesh::ATTRIBUTE_NORMAL, normals);
    if !colors.is_empty() {
        mesh.insert_attribute(Mesh::ATTRIBUTE_COLOR, colors);
    }
    if !uv1.is_empty() {
        mesh.insert_attribute(Mesh::ATTRIBUTE_UV_1, uv1);
    }
    let textured = !uvs.is_empty();
    if textured {
        mesh.insert_attribute(Mesh::ATTRIBUTE_UV_0, uvs);
    }
    mesh.insert_indices(Indices::U32(triangles.into_flattened()));
    let bumpy = part.material.is_some_and(|m| materials[m].normal.is_some());
    let shaded = !(bumpy && textured) || mesh.generate_tangents().is_ok();
    let object = Object {
        animation,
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

/// Decode a standalone material map using the same memory checks and color
/// conversion as textures embedded in a model.
#[cfg(all(feature = "agent", not(target_arch = "wasm32")))]
pub(crate) fn read_map(
    path: &Path,
    color: bool,
    source_space: Option<pentimento_color::SourceSpace>,
) -> Result<Image, String> {
    let (_, data) = source::Source::open(path)?;
    let texture = if color {
        Texture::Color {
            image: data.into(),
            alpha: None,
        }
    } else {
        Texture::Data(data.into())
    };
    textures::make_one(&texture, source_space)?.ok_or_else(|| {
        format!(
            "Cannot decode texture {}. Use a supported image format.",
            path.display()
        )
    })
}

#[cfg(feature = "agent")]
pub(crate) fn import_now(
    world: &mut World,
    path: &Path,
    placement: ImportPlacement,
    existing: impl Iterator<Item = (bevy::camera::primitives::Aabb, GlobalTransform)>,
) -> Result<String, String> {
    place::add_among(world, read_at(path, placement)?, existing)
}
