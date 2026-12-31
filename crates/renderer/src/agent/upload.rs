//! Bounded, ordered upload of tightly packed little-endian scene buffers.
//! A failed load keeps both the old scene and the uploaded data for retry.
use super::{Code, Failure, limits};
use crate::{Mesh, Scene, Texture};
use base64::prelude::{BASE64_STANDARD, Engine as _};
use glam::Vec3;
use pentimento_color::SourceSpace;
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};

pub(super) const MAX_BYTES: usize = 512 * 1024 * 1024;
pub(super) const MAX_BUFFERS: usize = 4096;

#[derive(Default)]
pub(super) struct Uploads {
    last: u64,
    pending: HashMap<u64, Buffer>,
    reserved: usize,
}

struct Buffer {
    data: Vec<u8>,
    size: usize,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Begin {
    #[serde(rename = "op")]
    _op: String,
    byte_length: usize,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Chunk {
    #[serde(rename = "op")]
    _op: String,
    upload_id: u64,
    offset: usize,
    data_base64: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Discard {
    #[serde(rename = "op")]
    _op: String,
    upload_id: u64,
}

#[derive(Deserialize, Clone, Copy)]
#[serde(rename_all = "lowercase")]
pub(super) enum Encoding {
    Rgba8,
    Rgba32f,
}

#[derive(Deserialize)]
#[serde(tag = "target", rename_all = "snake_case", deny_unknown_fields)]
pub(super) enum Binding {
    Positions {
        upload_id: u64,
        mesh: usize,
    },
    Indices {
        upload_id: u64,
        mesh: usize,
    },
    Normals {
        upload_id: u64,
        mesh: usize,
    },
    Uvs {
        upload_id: u64,
        mesh: usize,
    },
    Colors {
        upload_id: u64,
        mesh: usize,
    },
    Texture {
        upload_id: u64,
        size: [u32; 2],
        format: Encoding,
        source_space: Option<SourceSpace>,
        #[serde(default)]
        repeats: bool,
    },
}

impl Binding {
    fn id(&self) -> u64 {
        match *self {
            Self::Positions { upload_id, .. }
            | Self::Normals { upload_id, .. }
            | Self::Uvs { upload_id, .. }
            | Self::Colors { upload_id, .. }
            | Self::Indices { upload_id, .. }
            | Self::Texture { upload_id, .. } => upload_id,
        }
    }
}

fn invalid(message: &str) -> Failure {
    Failure::new(Code::InvalidRequest, message)
}
fn expired() -> Failure {
    Failure::new(Code::InvalidHandle, "Unknown upload_id")
}

impl Uploads {
    pub(super) fn begin(&mut self, raw: &str) -> Result<Value, Failure> {
        let Begin { byte_length, .. } = serde_json::from_str(raw)?;
        if byte_length == 0 || !byte_length.is_multiple_of(4) {
            return Err(invalid(
                "Upload length must be a positive multiple of four bytes",
            ));
        }
        if self.pending.len() >= MAX_BUFFERS || byte_length > MAX_BYTES - self.reserved {
            return Err(Failure::limit());
        }
        let id = self.last.checked_add(1).ok_or_else(Failure::limit)?;
        let mut data = Vec::new();
        data.try_reserve_exact(byte_length)
            .map_err(|_| Failure::limit())?;
        self.pending.insert(
            id,
            Buffer {
                data,
                size: byte_length,
            },
        );
        self.last = id;
        self.reserved += byte_length;
        Ok(json!({"upload_id":id,"byte_length":byte_length}))
    }

    pub(super) fn append(&mut self, raw: &str) -> Result<Value, Failure> {
        let Chunk {
            upload_id,
            offset,
            data_base64,
            ..
        } = serde_json::from_str(raw)?;
        let buffer = self.pending.get_mut(&upload_id).ok_or_else(expired)?;
        if offset != buffer.data.len() {
            return Err(invalid("Append at the next byte offset"));
        }
        if data_base64.len() > limits::CHUNK_BYTES.div_ceil(3) * 4 {
            return Err(Failure::limit());
        }
        let bytes = BASE64_STANDARD
            .decode(data_base64)
            .map_err(|_| invalid("Invalid base64 upload"))?;
        if bytes.len() > limits::CHUNK_BYTES {
            return Err(Failure::limit());
        }
        if bytes.is_empty() || bytes.len() > buffer.size - offset {
            return Err(invalid("Empty or excess buffer data"));
        }
        buffer.data.extend(bytes);
        Ok(
            json!({"upload_id":upload_id,"offset":buffer.data.len(),"complete":buffer.data.len()==buffer.size}),
        )
    }

    pub(super) fn discard(&mut self, raw: &str) -> Result<Value, Failure> {
        let Discard { upload_id, .. } = serde_json::from_str(raw)?;
        let removed = self.pending.remove(&upload_id).ok_or_else(expired)?;
        self.reserved -= removed.size;
        Ok(json!({"discarded":upload_id}))
    }

    pub(super) fn clear(&mut self) {
        self.pending.clear();
        self.reserved = 0;
    }

    pub(super) fn consume(&mut self, bindings: &[Binding]) {
        for binding in bindings {
            if let Some(buffer) = self.pending.remove(&binding.id()) {
                self.reserved -= buffer.size;
            }
        }
    }

    pub(super) fn apply(&self, scene: &mut Scene, bindings: &[Binding]) -> Result<(), Failure> {
        let mut seen = HashSet::new();
        let mut expanded = 0usize;
        for binding in bindings {
            let id = binding.id();
            let buffer = self.pending.get(&id).ok_or_else(expired)?;
            if !seen.insert(id) {
                return Err(invalid("Use each uploaded buffer once"));
            }
            if buffer.size != buffer.data.len() {
                return Err(invalid("Incomplete upload"));
            }
            let bytes = buffer.data.as_slice();
            let words = bytes.as_chunks::<4>().0;

            let increase = if matches!(
                binding,
                Binding::Texture {
                    format: Encoding::Rgba8,
                    source_space: Some(_),
                    ..
                }
            ) {
                4
            } else {
                1
            };
            expanded = expanded
                .checked_add(
                    bytes
                        .len()
                        .checked_mul(increase)
                        .ok_or_else(Failure::limit)?,
                )
                .ok_or_else(Failure::limit)?;
            if expanded > MAX_BYTES {
                return Err(Failure::limit());
            }
            match *binding {
                Binding::Positions { mesh, .. } => {
                    read_attribute(&mut mesh_at(scene, mesh)?.positions, words)?
                }
                Binding::Normals { mesh, .. } => {
                    read_attribute(&mut mesh_at(scene, mesh)?.normals, words)?
                }
                Binding::Uvs { mesh, .. } => read_attribute(&mut mesh_at(scene, mesh)?.uvs, words)?,
                Binding::Colors { mesh, .. } => {
                    read_attribute(&mut mesh_at(scene, mesh)?.colors, words)?
                }
                Binding::Indices { mesh, .. } => {
                    let indices = &mut mesh_at(scene, mesh)?.indices;
                    if !indices.is_empty() || !words.len().is_multiple_of(3) {
                        return Err(invalid("Expected empty indices and triangle-aligned input"));
                    }
                    if words.len() > limits::TRIANGLES * 3 {
                        return Err(Failure::limit());
                    }
                    indices.extend(words.iter().copied().map(u32::from_le_bytes));
                }
                Binding::Texture {
                    size: [width, height],
                    format,
                    source_space,
                    repeats,
                    ..
                } => {
                    if width > super::MAX_EDGE
                        || height > super::MAX_EDGE
                        || scene.textures.len() >= limits::TEXTURES
                    {
                        return Err(Failure::limit());
                    }
                    let texels = (width as usize) * (height as usize);
                    let stride = match format {
                        Encoding::Rgba8 => 4,
                        Encoding::Rgba32f => 16,
                    };
                    if texels * stride != bytes.len() {
                        return Err(invalid("Texture size and upload length disagree"));
                    }
                    let mut texture = Texture {
                        width,
                        height,
                        repeats,
                        ..Default::default()
                    };
                    match (source_space, format) {
                        (None, Encoding::Rgba8) => texture.rgba = bytes.to_vec(),
                        (None, Encoding::Rgba32f) => {
                            return Err(invalid("Float color textures require source_space"));
                        }
                        (Some(space), format) => {
                            let convert = |[r, g, b, a]: [f32; 4]| {
                                space.to_acescg(Vec3::new(r, g, b)).extend(a).to_array()
                            };
                            texture.acescg = match format {
                                Encoding::Rgba8 => words
                                    .iter()
                                    .map(|pixel| convert(pixel.map(|x| x as f32 / 255.)))
                                    .collect(),
                                Encoding::Rgba32f => words
                                    .as_chunks::<4>()
                                    .0
                                    .iter()
                                    .map(|pixel| convert(pixel.map(f32::from_le_bytes)))
                                    .collect(),
                            };
                        }
                    }
                    scene.textures.push(texture);
                }
            }
        }
        Ok(())
    }
}

fn read_attribute<const N: usize>(
    dst: &mut Vec<[f32; N]>,
    words: &[[u8; 4]],
) -> Result<(), Failure> {
    let (rows, tail) = words.as_chunks::<N>();
    if !dst.is_empty() || !tail.is_empty() {
        return Err(invalid("Expected empty mesh attribute and whole vectors"));
    }
    if rows.len() > limits::VERTICES {
        return Err(Failure::limit());
    }
    dst.extend(rows.iter().map(|value| value.map(f32::from_le_bytes)));
    Ok(())
}

fn mesh_at(scene: &mut Scene, index: usize) -> Result<&mut Mesh, Failure> {
    scene
        .meshes
        .get_mut(index)
        .ok_or_else(|| invalid("Invalid mesh index"))
}
