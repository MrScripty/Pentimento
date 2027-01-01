//! Writes one binary glTF 2.0 file that holds everything.

use super::{Look, Picture, Piece, Scene};
use bevy::prelude::*;
use rayon::prelude::*;
use serde_json::{Value, json};
use std::io::Write;
#[cfg(not(target_arch = "wasm32"))]
use std::path::Path;

#[path = "glb_finishes.rs"]
mod finishes;
#[path = "glb_motion.rs"]
mod motion;

const FLOAT: u32 = 5126;
const UNSIGNED: u32 = 5125;

/// The binary part of the file and its description.
#[derive(Default)]
struct Data {
    bytes: Vec<u8>,
    views: Vec<Value>,
    accessors: Vec<Value>,
}

impl Data {
    fn view(&mut self, bytes: &[u8]) -> usize {
        self.bytes.resize(self.bytes.len().next_multiple_of(4), 0);
        self.views.push(json!({
            "buffer": 0,
            "byteOffset": self.bytes.len(),
            "byteLength": bytes.len(),
        }));
        self.bytes.extend_from_slice(bytes);
        self.views.len() - 1
    }

    fn accessor(&mut self, bytes: &[u8], kind: u32, shape: &str, count: usize) -> usize {
        let view = self.view(bytes);
        self.accessors.push(json!({
            "bufferView": view,
            "componentType": kind,
            "count": count,
            "type": shape,
        }));
        self.accessors.len() - 1
    }

    fn attribute(&mut self, bytes: &[u8], kind: u32, shape: &str, count: usize) -> usize {
        let at = self.accessor(bytes, kind, shape, count);
        self.views.last_mut().unwrap()["target"] = 34962u32.into();
        at
    }
    fn mesh(&mut self, piece: &Piece, needs_tangents: bool) -> Value {
        let count = piece.positions.len();
        let floats = bytemuck::cast_slice::<[f32; 3], u8>;
        let positions = piece
            .animation
            .as_ref()
            .map_or(piece.positions.as_slice(), |a| a.bind.as_slice());
        let normals = piece
            .animation
            .as_ref()
            .and_then(|a| a.normals.as_deref())
            .unwrap_or(&piece.normals);
        let mut attributes = json!({
            "POSITION": self.position(positions),
            "NORMAL": self.attribute(floats(normals), FLOAT, "VEC3", count),
        });
        if !piece.colors.is_empty() {
            let colors = bytemuck::cast_slice(&piece.colors);
            attributes["COLOR_0"] = self.attribute(colors, FLOAT, "VEC4", count).into();
        }
        if needs_tangents && !piece.uvs.is_empty() {
            // Rigged geometry is exported in its bind pose. Its displayed
            // tangents would refer to the current animation frame.
            let generated;
            let tangents = if piece.animation.is_some() || piece.tangents.is_empty() {
                generated = painting::relief::tangents(
                    positions,
                    normals,
                    &piece.uvs,
                    piece.indices.as_chunks::<3>().0.iter().copied(),
                );
                &generated
            } else {
                &piece.tangents
            };
            attributes["TANGENT"] = self
                .attribute(bytemuck::cast_slice(tangents), FLOAT, "VEC4", count)
                .into();
        }
        if !piece.uv1.is_empty() {
            let uv1 = bytemuck::cast_slice(&piece.uv1);
            attributes["TEXCOORD_1"] = self.attribute(uv1, FLOAT, "VEC2", count).into();
        }
        if !piece.uvs.is_empty() {
            let uvs = bytemuck::cast_slice(&piece.uvs);
            attributes["TEXCOORD_0"] = self.attribute(uvs, FLOAT, "VEC2", count).into();
        }
        let indices = bytemuck::cast_slice(&piece.indices);
        let indices = self.accessor(indices, UNSIGNED, "SCALAR", piece.indices.len());
        self.views.last_mut().unwrap()["target"] = 34963u32.into();
        json!({
            "name": piece.name,
            "primitives": [{
                "attributes": attributes,
                "indices": indices,
                "material": piece.material,
            }],
        })
    }
}

fn material(look: &Look, pictures: &[Picture], extra: &mut Vec<Picture>) -> Value {
    let from = &look.from;
    let texture = |at: usize| json!({ "index": at });
    let mut surface = json!({
        "baseColorFactor": from.base_color.to_linear().to_f32_array(),
        "metallicFactor": from.metallic,
        "roughnessFactor": from.perceptual_roughness,
    });
    if let Some(at) = look.color {
        surface["baseColorTexture"] = texture(at);
    }
    if let Some(at) = look.surface {
        surface["metallicRoughnessTexture"] = texture(at);
    }
    let mut material = json!({
        "pbrMetallicRoughness": surface,
        "doubleSided": from.double_sided || from.cull_mode.is_none(),
    });
    let slots = [
        ("normalTexture", look.normal),
        ("occlusionTexture", look.occlusion),
        ("emissiveTexture", look.emissive),
    ];
    for (name, at) in slots {
        if let Some(at) = at {
            material[name] = texture(at);
        }
    }
    match from.alpha_mode {
        AlphaMode::Opaque => {}
        AlphaMode::Mask(cutoff) => {
            material["alphaMode"] = "MASK".into();
            material["alphaCutoff"] = cutoff.into();
        }
        _ => material["alphaMode"] = "BLEND".into(),
    }
    let mut extensions = json!({});
    let [glass, coat, emission, sheen] = if look.finish.map.is_some() {
        [0.; 4]
    } else {
        look.finish.amounts
    };
    let tint = Vec3::from_array(from.base_color.to_linear().to_f32_array_no_alpha());
    if glass > 0.0 {
        extensions["KHR_materials_transmission"] = json!({"transmissionFactor": glass});
    }
    if sheen > 0.0 {
        extensions["KHR_materials_sheen"] = json!({
            "sheenColorFactor": (tint.map(f32::sqrt) * sheen).to_array(),
            "sheenRoughnessFactor": from.perceptual_roughness
        });
    }
    let light = Vec3::new(from.emissive.red, from.emissive.green, from.emissive.blue)
        + tint * (4.0 * emission);
    if light != Vec3::ZERO {
        // The factor ends at one; brighter light needs an extension.
        let strength = light.max_element().max(1.0);
        material["emissiveFactor"] = json!((light / strength).to_array());
        if strength > 1.0 {
            extensions["KHR_materials_emissive_strength"] = json!({ "emissiveStrength": strength });
        }
    }
    if from.clearcoat.max(coat) > 0.0 {
        extensions["KHR_materials_clearcoat"] = json!({
            "clearcoatFactor": from.clearcoat.max(coat),
            "clearcoatRoughnessFactor": if coat > from.clearcoat {0.12} else {from.clearcoat_perceptual_roughness},
        });
    }
    if from.anisotropy_strength > 0.0 {
        extensions["KHR_materials_anisotropy"] = json!({
            "anisotropyStrength": from.anisotropy_strength,
            "anisotropyRotation": from.anisotropy_rotation,
        });
    }
    if from.ior != StandardMaterial::default().ior {
        extensions["KHR_materials_ior"] = json!({ "ior": from.ior });
    }
    let waves = look.finish.waves;
    if waves.film > 0.0 {
        extensions["KHR_materials_iridescence"] = json!({
            "iridescenceFactor": 1.0,
            "iridescenceIor": waves.film_ior,
            "iridescenceThicknessMinimum": waves.film,
            "iridescenceThicknessMaximum": waves.film,
        });
    }
    if waves.dispersion > 0.0 {
        extensions["KHR_materials_dispersion"] = json!({ "dispersion": waves.dispersion });
    }
    finishes::textures(look, pictures, extra, &mut material, &mut extensions);
    // Nothing says yet how light spreads below a surface, only how it goes through.
    #[cfg(feature = "mesh_painting")]
    if let Some((amount, color)) = crate::surface_shading::sheet(from) {
        extensions["KHR_materials_diffuse_transmission"] = json!({
            "diffuseTransmissionFactor": amount,
            "diffuseTransmissionColorFactor": color,
        });
    }
    if from.unlit {
        extensions["KHR_materials_unlit"] = json!({});
    }
    if extensions.as_object().is_some_and(|e| !e.is_empty()) {
        material["extensions"] = extensions;
    }
    material
}

#[cfg(not(target_arch = "wasm32"))]
pub(super) fn write(
    scene: &Scene,
    path: &Path,
    replace: bool,
) -> Result<(), super::PublicationError> {
    let container = build(scene)?;
    super::write_file(path, replace, |file| container.write(file))
}

pub(super) struct Container {
    length: u32,
    text: Vec<u8>,
    bytes: Vec<u8>,
}

pub(super) fn build(scene: &Scene) -> Result<Container, String> {
    let mut data = Data::default();
    let mut motion = motion::Motion::default();
    let mut meshes = Vec::with_capacity(scene.pieces.len());
    for (i, piece) in scene.pieces.iter().enumerate() {
        if let Some(animation) = &piece.animation {
            animation.check_mesh(&piece.positions)?;
        }
        let mut mesh = data.mesh(piece, scene.looks[piece.material].normal.is_some());
        motion.add(&mut data, i, piece, &mut mesh)?;
        meshes.push(mesh);
    }
    let mut extra = Vec::new();
    let materials: Vec<_> = scene
        .looks
        .iter()
        .map(|look| material(look, &scene.pictures, &mut extra))
        .collect();
    let all: Vec<_> = scene.pictures.iter().chain(&extra).collect();
    let pictures = all
        .par_iter()
        .map(|picture| picture.png(&picture.rgba))
        .collect::<Result<Vec<_>, _>>()?;
    let images: Vec<Value> = pictures
        .iter()
        .map(|png| json!({ "bufferView": data.view(png), "mimeType": "image/png" }))
        .collect();
    let clamped = all.iter().any(|p| !p.repeats);
    let repeated = all.iter().any(|p| p.repeats);
    let wrap = |p: &Picture| usize::from(clamped && p.repeats);
    let textures: Vec<Value> = all
        .iter()
        .enumerate()
        .map(|(i, p)| json!({ "source": i, "sampler": wrap(p) }))
        .collect();
    let sampler =
        |mode: u32| json!({ "magFilter": 9729, "minFilter": 9729, "wrapS": mode, "wrapT": mode });
    let mut used: Vec<&str> = materials
        .iter()
        .filter_map(|m| m["extensions"].as_object())
        .flat_map(|e| e.keys().map(String::as_str))
        .collect();
    used.sort_unstable();
    used.dedup();
    data.bytes.resize(data.bytes.len().next_multiple_of(4), 0);
    let mut root = json!({
        "asset": { "version": "2.0", "generator": "Pentimento" },
        "scene": 0,
        "scenes": [{ "nodes": motion.roots }],
        "nodes": motion.nodes,
        "meshes": meshes,
        "materials": materials,
        "buffers": [{ "byteLength": data.bytes.len() }],
        "bufferViews": data.views,
        "accessors": data.accessors,
    });
    motion.finish(&mut root);
    // Empty lists are not allowed.
    if !textures.is_empty() {
        root["images"] = images.into();
        root["textures"] = textures.into();
        root["samplers"] = Value::Array(
            clamped
                .then(|| sampler(33071))
                .into_iter()
                .chain(repeated.then(|| sampler(10497)))
                .collect(),
        );
    }
    if !used.is_empty() {
        root["extensionsUsed"] = json!(used);
    }
    let mut text = serde_json::to_vec(&root).map_err(|e| e.to_string())?;
    text.resize(text.len().next_multiple_of(4), b' ');
    let length = 12 + 8 + text.len() as u64 + 8 + data.bytes.len() as u64;
    let length = u32::try_from(length)
        .map_err(|_| "This is too large for one .glb file. Export fewer objects, or .obj.")?;
    Ok(Container {
        length,
        text,
        bytes: data.bytes,
    })
}

impl Container {
    pub(super) fn write(self, mut file: impl Write) -> std::io::Result<()> {
        let Self {
            length,
            text,
            bytes,
        } = self;
        file.write_all(b"glTF")?;
        file.write_all(&2u32.to_le_bytes())?;
        file.write_all(&length.to_le_bytes())?;
        for (kind, bytes) in [(b"JSON", &text), (b"BIN\0", &bytes)] {
            file.write_all(&(bytes.len() as u32).to_le_bytes())?;
            file.write_all(kind)?;
            file.write_all(bytes)?;
        }
        Ok(())
    }
}
