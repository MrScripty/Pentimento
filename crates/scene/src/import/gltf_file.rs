//! glTF 2.0 files, as text or binary.

use super::accessor::Buffers;
use super::source::{Source, decode_uri, embedded};
use super::surface::Surface;
use super::textures::{File, Texture};
use super::{Draft, Material, Part};
use crate::waves::Waves;
use bevy::math::Affine2;
use bevy::prelude::*;
use gltf::mesh::{Mode, Primitive, Semantic};
use gltf::texture::{Info, WrappingMode};
use gltf::{Document, Node};
use pentimento_ipc::Optics;
use rayon::prelude::*;
use serde_json::Value;
use std::borrow::Cow;
use std::collections::HashMap;

#[path = "gltf_motion.rs"]
mod motion;

/// Memory for each letter of the description of a scene, once it is taken apart.
const TEXT_BYTES: u64 = 10;
/// Extensions a file may demand although the reader does not list them. Quantized
/// numbers are read like all others, and materials without these are close enough.
const HARMLESS: [&str; 17] = [
    "KHR_mesh_quantization",
    "KHR_texture_transform",
    "KHR_lights_punctual",
    "KHR_materials_unlit",
    "KHR_materials_emissive_strength",
    "KHR_materials_clearcoat",
    "KHR_materials_anisotropy",
    "KHR_materials_dispersion",
    "KHR_materials_iridescence",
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
    super::check_memory(placed_bytes(&document, &places)?)?;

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
            if primitive
                .morph_targets()
                .any(|target| target.tangents().is_some())
            {
                draft.note("Tangents will be regenerated for shape keys.");
            }
            if primitive
                .attributes()
                .any(|(s, _)| matches!(s,Semantic::Colors(index) if index>0))
            {
                draft.note("Only the first vertex color set was imported.");
            }
            jobs.push((name, node, *place, primitive));
        }
    }
    let hierarchy = motion::Hierarchy::new(&document, &places);
    let parts = jobs.into_par_iter().map(|(name, node, place, primitive)| {
        let material = primitive.material().index();
        let layout = material.map(|m| materials.layouts[m]).unwrap_or_default();
        let mut surface = triangles(&buffers, &primitive, layout)?;
        let place = hierarchy.attach(&document, &buffers, node, &primitive, &mut surface, place)?;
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
    painting::memory::room_for(text.len() as u64 * TEXT_BYTES)
        .map_err(|e| format!("The description in this glTF file is too large. {e}"))?;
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

/// Each glTF primitive becomes an independently indexed object. Multiple
/// nodes sharing a mesh need memory for each copy they place in the scene.
fn placed_bytes(document: &Document, places: &[(Node, Mat4)]) -> Result<u64, &'static str> {
    let sizes: Vec<Result<u64, &'static str>> = document
        .meshes()
        .map(|mesh| {
            mesh.primitives().try_fold(0u64, |bytes, p| {
                let vertices = p.get(&Semantic::Positions).map_or(0, |a| a.count());
                let corners = p.indices().map_or(vertices, |a| a.count());
                let triangles = match p.mode() {
                    Mode::Triangles => corners / 3,
                    Mode::TriangleStrip | Mode::TriangleFan => corners.saturating_sub(2),
                    _ => return Ok(bytes),
                };
                super::check_indices(vertices, triangles)?;
                Ok(bytes.saturating_add(super::geometry_bytes(vertices, triangles)))
            })
        })
        .collect();
    places
        .iter()
        .filter_map(|(node, _)| node.mesh())
        .try_fold(0u64, |bytes, mesh| {
            Ok(bytes.saturating_add(sizes[mesh.index()]?))
        })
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
            let (layout, material) = materials.convert(document, &material, draft);
            materials.layouts.push(layout);
            draft.materials.push(material);
        }
        materials
    }

    fn convert<'c>(
        &mut self,
        document: &'c Document,
        from: &gltf::Material<'c>,
        draft: &mut Draft<'a>,
    ) -> (Layout, Material) {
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
        // The desktop renderer also enables the typed glTF transmission
        // extension. It then disappears from the untyped extension map.
        let glass = from.transmission();
        let varnish = from.extension_value("KHR_materials_clearcoat");
        let sheen = from.extension_value("KHR_materials_sheen");
        let [grain, film, spread] = ["anisotropy", "iridescence", "dispersion"]
            .map(|name| from.extension_value(&format!("KHR_materials_{name}")));
        if [
            (grain, "anisotropyTexture"),
            (film, "iridescenceTexture"),
            (film, "iridescenceThicknessTexture"),
        ]
        .iter()
        .any(|(extension, name)| extension.is_some_and(|e| e.get(name).is_some()))
        {
            draft.note("Maps of brushed directions and thin films were left out.");
        }
        let mut map = |extension: Option<&Value>, name: &str, usage| {
            let info = extension?.get(name)?;
            let index = info.get("index")?.as_u64()?;
            let texture = document.textures().nth(usize::try_from(index).ok()?);
            let Some(texture) = texture else {
                draft.note("A finish refers to a missing texture.");
                return None;
            };
            let set = info.get("texCoord").and_then(Value::as_u64).unwrap_or(0);
            let layout = Layout::of_value(
                u32::try_from(set).ok()?,
                info.get("extensions").and_then(|e| e.get(MOVED)),
            );
            Some((texture, layout, usage))
        };
        let all = [
            placed(color, Use::Color),
            placed(surface, Use::Data),
            normal,
            placed(emissive, Use::Color),
            occlusion,
            placed(
                glass.as_ref().and_then(|t| t.transmission_texture()),
                Use::Data,
            ),
            map(varnish, "clearcoatTexture", Use::Data),
            map(sheen, "sheenColorTexture", Use::Color),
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
        let [
            color,
            surface,
            normal,
            emissive,
            occlusion,
            glass_map,
            coat_map,
            sheen_map,
        ] = textures;
        let [r, g, b, a] = gloss
            .as_ref()
            .map_or(pbr.base_color_factor(), |g| g.diffuse_factor());
        let glow = Vec3::from(from.emissive_factor()) * from.emissive_strength().unwrap_or(1.0);
        let coat = |name: &str| {
            varnish?
                .get(name)?
                .as_f64()
                .map(|v| (v as f32).clamp(0.0, 1.0))
        };
        let unit = |v: f32| {
            if v.is_finite() {
                v.clamp(0.0, 1.0)
            } else {
                1.0
            }
        };
        let factor = |v: Option<&Value>| unit(v.and_then(Value::as_f64).unwrap_or_default() as f32);
        let sheen_color = sheen.and_then(|s| s.get("sheenColorFactor"));
        let finish = super::finish::Inputs {
            maps: [glass_map, coat_map, sheen_map],
            glass: glass.map_or(0., |t| unit(t.transmission_factor())),
            coat: if coat_map.is_some() {
                coat("clearcoatFactor").unwrap_or_default()
            } else {
                0.
            },
            sheen: Vec3::from_array(std::array::from_fn(|i| {
                factor(sheen_color.and_then(|v| v.get(i)))
            })),
        };
        let normal_material = StandardMaterial::default();
        let usual = Optics::default();
        let number = |extension: Option<&Value>, name: &str, usual: f32| {
            let value = extension.and_then(|e| e.get(name)).and_then(Value::as_f64);
            value.map_or(usual, |v| v as f32)
        };
        let mut optics = Optics {
            stretch: unit(number(grain, "anisotropyStrength", 0.)),
            stretch_angle: number(grain, "anisotropyRotation", 0.).to_degrees() % 360.,
            film: if number(film, "iridescenceFactor", 0.) > 0. {
                number(film, "iridescenceThicknessMaximum", 400.).clamp(0., Optics::THICKEST_FILM)
            } else {
                0.
            },
            film_ior: number(film, "iridescenceIor", 1.3).clamp(1., Optics::MOST_IOR),
            ior: from.ior().unwrap_or(usual.ior).clamp(1., Optics::MOST_IOR),
            dispersion: number(spread, "dispersion", 0.).clamp(0., Optics::MOST_DISPERSION),
            smoke: None,
            hair: None,
        };
        if optics.film == 0. {
            optics.film_ior = usual.film_ior;
        }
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
            clearcoat: if coat_map.is_some() {
                0.
            } else {
                coat("clearcoatFactor").unwrap_or(0.0)
            },
            clearcoat_perceptual_roughness: match coat("clearcoatFactor") {
                Some(_) => coat("clearcoatRoughnessFactor").unwrap_or(0.0),
                None => normal_material.clearcoat_perceptual_roughness,
            },
            anisotropy_strength: optics.stretch,
            anisotropy_rotation: optics.stretch_angle.to_radians(),
            ior: optics.ior,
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
            finish,
            standard,
            waves: Waves::of(&optics),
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
    // A material's selected layout is always primary in the editor. Keep
    // the other standard layout as secondary data when both are present.
    let other = if layout.set == 0 { 1 } else { 0 };
    let uv1 = match primitive.get(&Semantic::TexCoords(other)) {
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
    let colors = match primitive.get(&Semantic::Colors(0)) {
        Some(c) if c.dimensions() == gltf::accessor::Dimensions::Vec3 => buffers
            .read::<3>(&c)?
            .into_iter()
            .map(|[r, g, b]| [r, g, b, 1.])
            .collect(),
        Some(c) => buffers.read::<4>(&c)?,
        None => Vec::new(),
    };
    let mut surface = Surface {
        animation: None,
        colors,
        positions,
        normals,
        uvs,
        uv1,
        triangles,
    };
    if layout.change != Affine2::IDENTITY {
        let uvs = surface.uvs.par_iter_mut();
        uvs.for_each(|uv| *uv = layout.change.transform_point2((*uv).into()).to_array());
    }
    Ok(surface)
}

#[cfg(test)]
#[path = "gltf_tests.rs"]
mod tests;
