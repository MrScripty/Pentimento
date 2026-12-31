//! A single storage binding holds the referenced images and per-face UVs.
//! Texels enter the tracing gamut before filtering. Signed and HDR values
//! remain intact until the shader forms the final bounded reflectance.
use super::*;
use crate::{ColorSpace, Texture};

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub(super) struct Map {
    texels: u32,
    coordinates: u32,
    size: [u32; 2],
    u: [f32; 3],
    repeats: u32,
    v: [f32; 3],
    padding: u32,
}

pub(super) struct Maps {
    first: Vec<Option<u32>>,
    pub(super) data: Vec<[f32; 4]>,
}

impl Maps {
    pub(super) fn new(
        studio: &Studio,
        limits: &Limits,
        scene_bytes: u64,
        model: Model,
    ) -> Result<Self, String> {
        let count = studio.textures.len();
        let directory = count
            .checked_mul(size_of::<Option<u32>>())
            .ok_or("GPU texture count overflow")? as u64;
        painting::memory::room_for(directory).map_err(|e| e.to_string())?;
        let mut first = Vec::new();
        first.try_reserve_exact(count).map_err(|e| e.to_string())?;
        first.resize(count, None);
        let energy = (model == Model::Ggx).then(crate::bsdf::gpu_ggx_energy);
        let mut slots = energy.as_ref().map_or(0, |table| table.len());
        for object in &studio.objects {
            let Some(index) = studio.materials[object.material].base_texture else {
                continue;
            };
            let faces = object.surface.face_count();
            slots = faces
                .checked_mul(2)
                .and_then(|n| slots.checked_add(n))
                .ok_or("Resident GPU UV count overflow")?;
            if first[index].is_none() {
                let t = &studio.textures[index];
                // The shader addresses texels with a floating point center
                // and two signed neighbor coordinates along each axis.
                if t.width.max(t.height) > 1 << 23 {
                    return Err("Resident texture dimensions exceed GPU subpixel precision".into());
                }
                slots = (t.width as usize)
                    .checked_mul(t.height as usize)
                    .and_then(|n| slots.checked_add(n))
                    .ok_or("Resident GPU texel count overflow")?;
                first[index] = Some(0);
            }
        }
        first.fill(None);
        let total = bytes::<[f32; 4]>(slots, limits)? + scene_bytes;
        painting::memory::room_for(3 * total).map_err(|e| e.to_string())?;
        let mut data = pack(slots)?;
        if let Some(table) = energy {
            data.extend_from_slice(&table);
        }
        Ok(Self { first, data })
    }

    pub(super) fn bind(&mut self, studio: &Studio, object: &Geometry) -> Result<Map, String> {
        let material = &studio.materials[object.material];
        let Some(index) = material.base_texture else {
            return Ok(Map::zeroed());
        };
        let texture = &studio.textures[index];
        let texels = match self.first[index] {
            Some(offset) => offset,
            None => {
                let offset = self.data.len() as u32;
                self.append(texture, studio.working_space)?;
                self.first[index] = Some(offset);
                offset
            }
        };
        let coordinates = self.data.len() as u32;
        for face in 0..object.surface.face_count() as u32 {
            let [a, b, c] = object
                .surface
                .face_uvs(face)
                .ok_or("Missing UVs for resident base texture")?;
            self.data.extend([[a.x, b.x, c.x, 0.], [a.y, b.y, c.y, 0.]]);
        }
        let [a, b, c, d, x, y] = material.uv_transform.to_cols_array();
        Ok(Map {
            texels,
            coordinates,
            size: [texture.width, texture.height],
            u: [a, c, x],
            repeats: u32::from(texture.repeats),
            v: [b, d, y],
            padding: 0,
        })
    }

    fn append(&mut self, texture: &Texture, working: ColorSpace) -> Result<(), String> {
        let matrix = if texture.acescg.is_empty() {
            working.from_rec709()
        } else {
            ColorSpace::AcesCg.transform_to(working)
        };
        let mut push = |v: Vec4| {
            let value = matrix * v.truncate();
            if !value.is_finite() {
                return Err("Non-finite resident GPU color texture".to_string());
            }
            self.data.push(value.extend(v.w).to_array());
            Ok(())
        };
        for pixel in texture.rgba.as_chunks::<4>().0 {
            let mut value = Vec4::from_array(pixel.map(|v| f32::from(v) / 255.));
            if texture.srgb {
                value = value
                    .truncate()
                    .map(crate::color::srgb_to_linear)
                    .extend(value.w);
            }
            push(value)?;
        }
        for &pixel in &texture.acescg {
            push(Vec4::from_array(pixel))?;
        }
        Ok(())
    }
}
