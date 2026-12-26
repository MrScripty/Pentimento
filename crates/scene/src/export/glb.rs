//! Writes one binary glTF 2.0 file that holds everything.

use super::{Look, Picture, Piece, Scene};
use bevy::prelude::*;
use rayon::prelude::*;
use serde_json::{Value, json};
use std::io::Write;
use std::path::Path;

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

    fn mesh(&mut self, piece: &Piece) -> Value {
        let count = piece.positions.len();
        let floats = bytemuck::cast_slice::<[f32; 3], u8>;
        let position = self.accessor(floats(&piece.positions), FLOAT, "VEC3", count);
        let (mut low, mut high) = (Vec3::INFINITY, Vec3::NEG_INFINITY);
        for p in &piece.positions {
            (low, high) = (low.min((*p).into()), high.max((*p).into()));
        }
        self.accessors[position]["min"] = json!(low.to_array());
        self.accessors[position]["max"] = json!(high.to_array());
        let mut attributes = json!({
            "POSITION": position,
            "NORMAL": self.accessor(floats(&piece.normals), FLOAT, "VEC3", count),
        });
        if !piece.tangents.is_empty() {
            let tangents = bytemuck::cast_slice(&piece.tangents);
            attributes["TANGENT"] = self.accessor(tangents, FLOAT, "VEC4", count).into();
        }
        if !piece.uvs.is_empty() {
            let uvs = bytemuck::cast_slice(&piece.uvs);
            attributes["TEXCOORD_0"] = self.accessor(uvs, FLOAT, "VEC2", count).into();
        }
        let indices = bytemuck::cast_slice(&piece.indices);
        let indices = self.accessor(indices, UNSIGNED, "SCALAR", piece.indices.len());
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

fn material(look: &Look) -> Value {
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
    let light = Vec3::new(from.emissive.red, from.emissive.green, from.emissive.blue);
    if light != Vec3::ZERO {
        // The factor ends at one; brighter light needs an extension.
        let strength = light.max_element().max(1.0);
        material["emissiveFactor"] = json!((light / strength).to_array());
        if strength > 1.0 {
            extensions["KHR_materials_emissive_strength"] = json!({ "emissiveStrength": strength });
        }
    }
    if from.clearcoat > 0.0 {
        extensions["KHR_materials_clearcoat"] = json!({
            "clearcoatFactor": from.clearcoat,
            "clearcoatRoughnessFactor": from.clearcoat_perceptual_roughness,
        });
    }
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

pub(super) fn write(scene: &Scene, path: &Path, replace: bool) -> Result<(), String> {
    let mut data = Data::default();
    let meshes: Vec<Value> = scene.pieces.iter().map(|p| data.mesh(p)).collect();
    let pictures = scene
        .pictures
        .par_iter()
        .map(|picture| picture.png(&picture.rgba))
        .collect::<Result<Vec<_>, _>>()?;
    let images: Vec<Value> = pictures
        .iter()
        .map(|png| json!({ "bufferView": data.view(png), "mimeType": "image/png" }))
        .collect();
    let wrap = |p: &Picture| usize::from(p.repeats);
    let textures: Vec<Value> = scene
        .pictures
        .iter()
        .enumerate()
        .map(|(i, p)| json!({ "source": i, "sampler": wrap(p) }))
        .collect();
    let sampler =
        |mode: u32| json!({ "magFilter": 9729, "minFilter": 9729, "wrapS": mode, "wrapT": mode });
    let nodes = scene.pieces.iter().enumerate().map(|(i, piece)| {
        json!({
            "name": piece.name,
            "mesh": i,
            "translation": piece.place.translation.to_array(),
            "rotation": piece.place.rotation.normalize().to_array(),
            "scale": piece.place.scale.to_array(),
        })
    });
    let materials: Vec<Value> = scene.looks.iter().map(material).collect();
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
        "scenes": [{ "nodes": (0..scene.pieces.len()).collect::<Vec<_>>() }],
        "nodes": nodes.collect::<Vec<_>>(),
        "meshes": meshes,
        "materials": materials,
        "buffers": [{ "byteLength": data.bytes.len() }],
        "bufferViews": data.views,
        "accessors": data.accessors,
    });
    // Empty lists are not allowed.
    if !textures.is_empty() {
        root["images"] = images.into();
        root["textures"] = textures.into();
        root["samplers"] = json!([sampler(33071), sampler(10497)]);
    }
    if !used.is_empty() {
        root["extensionsUsed"] = json!(used);
    }
    let mut text = serde_json::to_vec(&root).map_err(|e| e.to_string())?;
    text.resize(text.len().next_multiple_of(4), b' ');
    let length = 12 + 8 + text.len() as u64 + 8 + data.bytes.len() as u64;
    let length = u32::try_from(length)
        .map_err(|_| "This is too large for one .glb file. Export fewer objects, or .obj.")?;
    super::write_file(path, replace, |file| {
        file.write_all(b"glTF")?;
        file.write_all(&2u32.to_le_bytes())?;
        file.write_all(&length.to_le_bytes())?;
        for (kind, bytes) in [(b"JSON", &text), (b"BIN\0", &data.bytes)] {
            file.write_all(&(bytes.len() as u32).to_le_bytes())?;
            file.write_all(kind)?;
            file.write_all(bytes)?;
        }
        Ok(())
    })
}
