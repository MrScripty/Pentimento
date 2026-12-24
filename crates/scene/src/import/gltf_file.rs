//! glTF 2.0 files, as text or binary.

use super::accessor::Buffers;
use super::source::{Source, decode_uri, embedded};
use super::surface::Surface;
use super::textures::{File, Texture};
use super::{Draft, MOST_TRIANGLES, MOST_VERTICES, Material, Part, too_large};
use bevy::math::Affine2;
use bevy::prelude::*;
use gltf::mesh::{Mode, Primitive, Semantic};
use gltf::texture::{Info, WrappingMode};
use gltf::{Document, Node};
use rayon::prelude::*;
use serde_json::Value;
use std::borrow::Cow;
use std::collections::HashMap;

/// Longest description of a scene, apart from its binary data.
const MOST_TEXT: usize = 256 << 20;
/// Extensions a file may demand although the reader does not list them. Quantized
/// numbers are read like all others, and materials without these are close enough.
const HARMLESS: [&str; 14] = [
    "KHR_mesh_quantization",
    "KHR_texture_transform",
    "KHR_lights_punctual",
    "KHR_materials_unlit",
    "KHR_materials_emissive_strength",
    "KHR_materials_clearcoat",
    "KHR_materials_ior",
    "KHR_materials_specular",
    "KHR_materials_transmission",
    "KHR_materials_volume",
    "KHR_materials_sheen",
    "KHR_materials_pbrSpecularGlossiness",
    "KHR_materials_variants",
    "EXT_texture_webp",
];

pub(super) fn read<'a>(bytes: &'a [u8], source: &Source) -> Result<Draft<'a>, String> {
    let (text, binary) = split(bytes)?;
    let document = parse(text)?;
    let buffers = buffers(&document, binary, source)?;
    let mut draft = Draft::default();
    let materials = Materials::read(&document, &buffers, source, &mut draft);
    let places = places(&document);
    check_size(&document, &places)?;

    let mut jobs = Vec::new();
    for (node, place) in &places {
        let Some(mesh) = node.mesh() else { continue };
        let name = node.name().or(mesh.name()).unwrap_or("Object");
        for primitive in mesh.primitives() {
            if matches!(primitive.mode(), Mode::Points | Mode::Lines)
                || matches!(primitive.mode(), Mode::LineLoop | Mode::LineStrip)
            {
                draft.note("Points and lines were left out.");
                continue;
            }
            if primitive.morph_targets().next().is_some() {
                draft.note("Shape keys were left out.");
            }
            if primitive.get(&Semantic::Colors(0)).is_some() {
                draft.note(super::VERTEX_COLORS);
            }
            jobs.push((name, node, *place, primitive));
        }
    }
    let joints: HashMap<usize, Mat4> = places.iter().map(|(n, m)| (n.index(), *m)).collect();
    let parts = jobs.into_par_iter().map(|(name, node, place, primitive)| {
        let material = primitive.material().index();
        let layout = material.map(|m| materials.layouts[m]).unwrap_or_default();
        let mut surface = triangles(&buffers, &primitive, layout)?;
        let mut place = place;
        if let Some(skin) = node.skin()
            && pose(&buffers, &primitive, &skin, &joints, &mut surface)?
        {
            // The skeleton, not the node, places such a mesh.
            place = Mat4::IDENTITY;
        }
        Ok(Part {
            name: name.to_owned(),
            place,
            surface,
            material,
        })
    });
    draft.parts = parts.collect::<Result<_, String>>()?;
    Ok(draft)
}

/// Separate the description of the scene from its binary data.
fn split(bytes: &[u8]) -> Result<(&[u8], Option<&[u8]>), String> {
    if !bytes.starts_with(b"glTF") {
        return Ok((bytes, None));
    }
    let word = |at: usize| {
        let bytes = bytes.get(at..at + 4)?;
        Some(u32::from_le_bytes(bytes.try_into().ok()?) as usize)
    };
    if word(4) == Some(1) {
        return Err("This is a glTF 1.0 file. Export it as glTF 2.0.".into());
    }
    let damaged = "This glTF file is damaged or incomplete.";
    let chunk = |at: usize, kind: &[u8]| {
        let end = at.checked_add(8)?.checked_add(word(at)?)?;
        (bytes.get(at + 4..at + 8)? == kind).then_some((bytes.get(at + 8..end)?, end))
    };
    let (text, end) = chunk(12, b"JSON").ok_or(damaged)?;
    // Padding brings the binary data to a multiple of four.
    let end = end.next_multiple_of(4);
    if end >= bytes.len() {
        return Ok((text, None));
    }
    let (binary, _) = chunk(end, b"BIN\0").ok_or(damaged)?;
    Ok((text, Some(binary)))
}

fn parse(text: &[u8]) -> Result<Document, String> {
    let damaged = |e: &dyn std::fmt::Display| format!("This glTF file is damaged: {e}");
    if text.len() > MOST_TEXT {
        return Err("The description in this glTF file is too large.".into());
    }
    let mut json: Value = serde_json::from_slice(text).map_err(|e| damaged(&e))?;
    let version = json.pointer("/asset/version").and_then(Value::as_str);
    if !version.is_some_and(|v| v.starts_with("2.")) {
        return Err("This file is no glTF 2.0 file.".into());
    }
    let demanded = json.get_mut("extensionsRequired").map(Value::take);
    for name in demanded.iter().flat_map(|v| v.as_array()).flatten() {
        let name = name.as_str().unwrap_or("unknown");
        if name.contains("draco") || name.contains("meshopt") {
            return Err(format!(
                "This model's geometry is compressed ({name}). Export it without compression."
            ));
        }
        if name != "KHR_texture_basisu" && !HARMLESS.contains(&name) {
            return Err(format!(
                "This model needs {name}, which cannot be read. Export it without that extension."
            ));
        }
    }
    if let Some(root) = json.as_object_mut() {
        root.remove("extensionsRequired");
    }
    settle_bounds(&mut json).ok_or_else(|| damaged(&"a mesh has no vertices"))?;
    // Images in newer formats are named beside the usual place.
    for texture in json
        .get_mut("textures")
        .and_then(Value::as_array_mut)
        .into_iter()
        .flatten()
    {
        if texture.get("source").is_none() {
            let other = ["EXT_texture_webp", "KHR_texture_basisu"]
                .iter()
                .find_map(|name| texture.pointer(&format!("/extensions/{name}/source")))
                .cloned();
            texture["source"] = other.unwrap_or(0.into());
        }
    }
    let root = serde_json::from_value(json).map_err(|e| damaged(&e))?;
    Document::from_json(root).map_err(|e| damaged(&e))
}

/// The library insists on the bounds of every mesh, which are not needed here, and
/// takes for granted that they exist.
fn settle_bounds(json: &mut Value) -> Option<()> {
    let meshes = json.get("meshes").and_then(Value::as_array).cloned();
    let meshes = meshes.unwrap_or_default();
    for primitive in meshes
        .iter()
        .filter_map(|mesh| mesh.get("primitives")?.as_array())
        .flatten()
    {
        let accessor = primitive.pointer("/attributes/POSITION")?.as_u64()?;
        let accessor = json.get_mut("accessors")?.get_mut(accessor as usize)?;
        for bound in ["min", "max"] {
            let given = accessor.get(bound).and_then(Value::as_array);
            if !given.is_some_and(|v| v.len() == 3 && v.iter().all(Value::is_number)) {
                accessor
                    .as_object_mut()?
                    .insert(bound.into(), vec![0; 3].into());
            }
        }
    }
    Some(())
}

fn buffers<'a>(
    document: &Document,
    binary: Option<&'a [u8]>,
    source: &Source,
) -> Result<Buffers<'a>, String> {
    use gltf::buffer::Source as From;
    let read = document.buffers().map(|buffer| {
        let bytes = match buffer.source() {
            From::Bin => Cow::Borrowed(binary.ok_or("This glTF file has no binary data.")?),
            From::Uri(uri) => Cow::Owned(match embedded(uri) {
                Some(bytes) => bytes?,
                None => source.read(&decode_uri(uri))?,
            }),
        };
        if bytes.len() < buffer.length() {
            return Err("This glTF file is damaged: its data ends too early.".to_string());
        }
        Ok(bytes)
    });
    read.collect::<Result<_, _>>().map(Buffers)
}

/// Every node of the scene with its place in the world.
fn places(document: &Document) -> Vec<(Node<'_>, Mat4)> {
    let scene = document
        .default_scene()
        .or_else(|| document.scenes().next());
    let mut seen = vec![false; document.nodes().len()];
    let mut open: Vec<(Node, Mat4)> = match scene {
        Some(scene) => scene.nodes().map(|n| (n, Mat4::IDENTITY)).collect(),
        None => {
            // Without a scene everything that has no parent is shown.
            let mut child = vec![false; seen.len()];
            for node in document.nodes().flat_map(|n| n.children()) {
                child[node.index()] = true;
            }
            let roots = document.nodes().filter(|n| !child[n.index()]);
            roots.map(|n| (n, Mat4::IDENTITY)).collect()
        }
    };
    open.reverse();
    let mut places = Vec::new();
    while let Some((node, parent)) = open.pop() {
        // A damaged file can name a node as its own ancestor.
        if std::mem::replace(&mut seen[node.index()], true) {
            continue;
        }
        let place = parent * Mat4::from_cols_array_2d(&node.transform().matrix());
        let children: Vec<_> = node.children().map(|n| (n, place)).collect();
        open.extend(children.into_iter().rev());
        places.push((node, place));
    }
    places
}

/// A texture with its layout and what it is for.
fn placed(info: Option<Info<'_>>, to: Use) -> Option<(gltf::Texture<'_>, Layout, Use)> {
    info.map(|i| (i.texture(), Layout::of(&i), to))
}

/// A mesh may be shown any number of times, so the sum is what counts.
fn check_size(document: &Document, places: &[(Node, Mat4)]) -> Result<(), String> {
    let sizes: Vec<(usize, usize)> = document
        .meshes()
        .map(|mesh| {
            let sizes = mesh.primitives().map(|p| {
                let vertices = p.get(&Semantic::Positions).map_or(0, |a| a.count());
                let corners = p.indices().map_or(vertices, |a| a.count());
                match p.mode() {
                    Mode::Triangles => (vertices, corners / 3),
                    _ => (vertices, corners),
                }
            });
            sizes.fold((0usize, 0usize), |a, b| {
                (a.0.saturating_add(b.0), a.1.saturating_add(b.1))
            })
        })
        .collect();
    let (mut vertices, mut triangles) = (0usize, 0usize);
    for mesh in places.iter().filter_map(|(n, _)| n.mesh()) {
        vertices = vertices.saturating_add(sizes[mesh.index()].0);
        triangles = triangles.saturating_add(sizes[mesh.index()].1);
    }
    if vertices > MOST_VERTICES || triangles > MOST_TRIANGLES {
        return Err(too_large());
    }
    Ok(())
}

/// Which texture coordinates a material uses, and how it moves them.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Layout {
    set: u32,
    change: Affine2,
}

impl Layout {
    fn new(set: u32, offset: [f32; 2], rotation: f32, scale: [f32; 2]) -> Self {
        let change = Affine2::from_scale_angle_translation(scale.into(), -rotation, offset.into());
        let change = if change.is_finite() {
            change
        } else {
            Affine2::IDENTITY
        };
        Self { set, change }
    }

    fn of(info: &Info) -> Self {
        match info.texture_transform() {
            None => Self::new(info.tex_coord(), [0.0; 2], 0.0, [1.0; 2]),
            Some(t) => Self::new(
                t.tex_coord().unwrap_or(info.tex_coord()),
                t.offset(),
                t.rotation(),
                t.scale(),
            ),
        }
    }

    /// The same for textures whose extensions are given as plain values.
    fn of_value(set: u32, value: Option<&Value>) -> Self {
        let number =
            |v: Option<&Value>, or: f32| v.and_then(Value::as_f64).map_or(or, |v| v as f32);
        let get = |name: &str| value.and_then(|v| v.get(name));
        let pair = |name: &str, or| [0, 1].map(|i| number(get(name).and_then(|v| v.get(i)), or));
        let own = get("texCoord").and_then(Value::as_u64);
        Self::new(
            own.map_or(set, |v| v as u32),
            pair("offset", 0.0),
            number(get("rotation"), 0.0),
            pair("scale", 1.0),
        )
    }
}

/// The materials of a file while they are added to a draft.
struct Materials<'a, 'b> {
    layouts: Vec<Layout>,
    buffers: &'b Buffers<'a>,
    source: &'b Source,
    /// Textures made already, by image and use.
    made: HashMap<(usize, [u32; 2]), Option<usize>>,
}

/// What a texture is used for, with the strength of its effect.
#[derive(Clone, Copy)]
enum Use {
    Color,
    Data,
    Normal(f32),
    Occlusion(f32),
}

impl<'a, 'b> Materials<'a, 'b> {
    fn read(
        document: &Document,
        buffers: &'b Buffers<'a>,
        source: &'b Source,
        draft: &mut Draft<'a>,
    ) -> Self {
        let mut materials = Self {
            layouts: Vec::new(),
            buffers,
            source,
            made: HashMap::new(),
        };
        for material in document.materials() {
            let (layout, material) = materials.convert(&material, draft);
            materials.layouts.push(layout);
            draft.materials.push(material);
        }
        materials
    }

    fn convert(&mut self, from: &gltf::Material, draft: &mut Draft<'a>) -> (Layout, Material) {
        let pbr = from.pbr_metallic_roughness();
        let gloss = from.pbr_specular_glossiness();
        let color = gloss
            .as_ref()
            .map_or(pbr.base_color_texture(), |g| g.diffuse_texture());
        let surface = gloss
            .is_none()
            .then(|| pbr.metallic_roughness_texture())
            .flatten();
        let emissive = from.emissive_texture();
        const MOVED: &str = "KHR_texture_transform";
        let normal = from.normal_texture().map(|t| {
            let layout = Layout::of_value(t.tex_coord(), t.extension_value(MOVED));
            (t.texture(), layout, Use::Normal(t.scale()))
        });
        let occlusion = from.occlusion_texture().map(|t| {
            let layout = Layout::of_value(t.tex_coord(), t.extension_value(MOVED));
            (t.texture(), layout, Use::Occlusion(t.strength()))
        });
        let all = [
            placed(color, Use::Color),
            placed(surface, Use::Data),
            normal,
            placed(emissive, Use::Color),
            occlusion,
        ];
        // Paint needs one layout per object, so the first texture decides.
        let layout = all
            .iter()
            .flatten()
            .next()
            .map_or(Layout::default(), |t| t.1);
        let mut clamped = true;
        let textures = all.map(|texture| {
            let (texture, own, to) = texture?;
            if own != layout {
                draft.note("Textures with a layout of their own were left out.");
                return None;
            }
            let sampler = texture.sampler();
            clamped &= sampler.wrap_s() == WrappingMode::ClampToEdge
                && sampler.wrap_t() == WrappingMode::ClampToEdge;
            self.texture(texture.source(), to, draft)
        });
        if gloss
            .as_ref()
            .is_some_and(|g| g.specular_glossiness_texture().is_some())
        {
            draft.note("Glossiness textures were left out.");
        }
        let [color, surface, normal, emissive, occlusion] = textures;
        let [r, g, b, a] = gloss
            .as_ref()
            .map_or(pbr.base_color_factor(), |g| g.diffuse_factor());
        let glow = Vec3::from(from.emissive_factor()) * from.emissive_strength().unwrap_or(1.0);
        let coat = |name: &str| {
            let coat = from.extension_value("KHR_materials_clearcoat")?;
            coat.get(name)?.as_f64().map(|v| (v as f32).clamp(0.0, 1.0))
        };
        let unit = |v: f32| {
            if v.is_finite() {
                v.clamp(0.0, 1.0)
            } else {
                1.0
            }
        };
        let normal_material = StandardMaterial::default();
        let standard = StandardMaterial {
            base_color: Color::linear_rgba(unit(r), unit(g), unit(b), unit(a)),
            perceptual_roughness: unit(
                gloss
                    .as_ref()
                    .map_or(pbr.roughness_factor(), |g| 1.0 - g.glossiness_factor()),
            ),
            metallic: match gloss {
                Some(_) => 0.0,
                None => unit(pbr.metallic_factor()),
            },
            reflectance: from.specular().map_or(normal_material.reflectance, |s| {
                unit(s.specular_factor()) * 0.5
            }),
            emissive: match glow.is_finite() {
                true => LinearRgba::rgb(glow.x, glow.y, glow.z),
                false => LinearRgba::BLACK,
            },
            clearcoat: coat("clearcoatFactor").unwrap_or(0.0),
            clearcoat_perceptual_roughness: match coat("clearcoatFactor") {
                Some(_) => coat("clearcoatRoughnessFactor").unwrap_or(0.0),
                None => normal_material.clearcoat_perceptual_roughness,
            },
            double_sided: from.double_sided(),
            cull_mode: match from.double_sided() {
                true => None,
                false => normal_material.cull_mode,
            },
            unlit: from.unlit(),
            alpha_mode: match from.alpha_mode() {
                gltf::material::AlphaMode::Opaque => AlphaMode::Opaque,
                gltf::material::AlphaMode::Mask => {
                    AlphaMode::Mask(unit(from.alpha_cutoff().unwrap_or(0.5)))
                }
                gltf::material::AlphaMode::Blend => AlphaMode::Blend,
            },
            ..default()
        };
        let material = Material {
            standard,
            color,
            surface,
            normal,
            emissive,
            occlusion,
            clamped,
        };
        (layout, material)
    }

    /// Add an image to the draft, once for each use of it.
    fn texture(&mut self, image: gltf::Image, to: Use, draft: &mut Draft<'a>) -> Option<usize> {
        let key = match to {
            Use::Color => [0, 0],
            Use::Normal(strength) if strength != 1.0 => [1, strength.to_bits()],
            Use::Occlusion(strength) if strength != 1.0 => [2, strength.to_bits()],
            // One image often holds occlusion, roughness and metalness.
            _ => [3, 0],
        };
        if let Some(made) = self.made.get(&(image.index(), key)) {
            return *made;
        }
        let file = match self.file(&image) {
            Ok(file) => Some(file),
            Err(problem) => {
                draft.note(problem);
                None
            }
        };
        let texture = file.map(|image| {
            draft.textures.push(match to {
                Use::Color => Texture::Color { image, alpha: None },
                Use::Normal(strength) if strength != 1.0 => Texture::Normal { image, strength },
                Use::Occlusion(strength) if strength != 1.0 => {
                    Texture::Occlusion { image, strength }
                }
                _ => Texture::Data(image),
            });
            draft.textures.len() - 1
        });
        self.made.insert((image.index(), key), texture);
        texture
    }

    fn file(&self, image: &gltf::Image) -> Result<File<'a>, String> {
        match image.source() {
            gltf::image::Source::View { view, .. } => {
                Ok(Cow::Owned(self.buffers.view(&view)?.to_vec()))
            }
            gltf::image::Source::Uri { uri, .. } => match embedded(uri) {
                Some(bytes) => bytes.map(Cow::Owned),
                None => self.source.read_image(&decode_uri(uri)).map(Cow::Owned),
            },
        }
    }
}

/// The triangles of one part of a mesh, in its own space.
fn triangles(buffers: &Buffers, primitive: &Primitive, layout: Layout) -> Result<Surface, String> {
    let positions = primitive
        .get(&Semantic::Positions)
        .ok_or("This glTF file has a mesh without positions.")?;
    let positions = buffers.read::<3>(&positions)?;
    let normals = match primitive.get(&Semantic::Normals) {
        Some(normals) => buffers.read::<3>(&normals)?,
        None => Vec::new(),
    };
    let uvs = match primitive.get(&Semantic::TexCoords(layout.set)) {
        Some(uvs) => buffers.read::<2>(&uvs)?,
        None => Vec::new(),
    };
    let corners = match primitive.indices() {
        Some(indices) => buffers.read_integers(&indices)?,
        None => (0..positions.len() as u32).collect(),
    };
    let triangles = match primitive.mode() {
        Mode::TriangleStrip => corners
            .windows(3)
            .enumerate()
            .map(|(i, t)| match i % 2 {
                0 => [t[0], t[1], t[2]],
                _ => [t[1], t[0], t[2]],
            })
            .collect(),
        Mode::TriangleFan => (2..corners.len())
            .map(|i| [corners[0], corners[i - 1], corners[i]])
            .collect(),
        _ => corners.as_chunks::<3>().0.to_vec(),
    };
    let mut surface = Surface {
        positions,
        normals,
        uvs,
        triangles,
    };
    if layout.change != Affine2::IDENTITY {
        let uvs = surface.uvs.par_iter_mut();
        uvs.for_each(|uv| *uv = layout.change.transform_point2((*uv).into()).to_array());
    }
    Ok(surface)
}

/// Bring a mesh that follows a skeleton into the pose of the file. Returns whether
/// the skeleton was usable.
fn pose(
    buffers: &Buffers,
    primitive: &Primitive,
    skin: &gltf::Skin,
    places: &HashMap<usize, Mat4>,
    surface: &mut Surface,
) -> Result<bool, String> {
    let (Some(joints), Some(weights)) = (
        primitive.get(&Semantic::Joints(0)),
        primitive.get(&Semantic::Weights(0)),
    ) else {
        return Ok(false);
    };
    let joints = buffers.read_joints(&joints)?;
    let weights = buffers.read::<4>(&weights)?;
    let bind = match skin.inverse_bind_matrices() {
        Some(matrices) => buffers.read::<16>(&matrices)?,
        None => Vec::new(),
    };
    let matrices: Option<Vec<Mat4>> = skin
        .joints()
        .enumerate()
        .map(|(i, joint)| {
            let bind = bind.get(i).map_or(Mat4::IDENTITY, Mat4::from_cols_array);
            Some(*places.get(&joint.index())? * bind)
        })
        .collect();
    let count = surface.positions.len();
    let Some(matrices) = matrices else {
        return Ok(false);
    };
    let known = |j: &[u32; 4]| j.iter().all(|j| (*j as usize) < matrices.len());
    if joints.len() != count || weights.len() != count || !joints.iter().all(known) {
        return Err("This glTF file has a mesh that does not fit its skeleton.".into());
    }
    let blend = |i: usize| {
        let sum: f32 = weights[i].iter().sum();
        let mut matrix = Mat4::ZERO;
        for (joint, weight) in joints[i].iter().zip(weights[i]) {
            matrix += matrices[*joint as usize] * (weight / sum);
        }
        // Without weights the first joint holds the vertex.
        if sum > 0.0 {
            matrix
        } else {
            matrices[joints[i][0] as usize]
        }
    };
    if surface.normals.len() == count {
        let normals = surface.normals.par_iter_mut().enumerate();
        normals.for_each(|(i, n)| {
            let linear = Mat3::from_mat4(blend(i));
            *n = (linear * Vec3::from(*n)).normalize_or_zero().to_array();
        });
    }
    let positions = surface.positions.par_iter_mut().enumerate();
    positions.for_each(|(i, p)| *p = blend(i).transform_point3((*p).into()).to_array());
    if matrices.iter().all(|m| m.determinant() < 0.0) {
        surface.triangles.par_iter_mut().for_each(|t| t.swap(1, 2));
    }
    Ok(true)
}

#[cfg(test)]
#[path = "gltf_tests.rs"]
mod tests;
