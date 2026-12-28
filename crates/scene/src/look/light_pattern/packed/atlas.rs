//! One GPU image for the diffuse grid and all light patterns. Only the
//! requested renderer must fit this allocation. Projects store the inputs.
use super::{Lamp, shadow::SunMap, tiles::Tiles};
use crate::look::bounce::Volume;
use bevy::asset::RenderAssetUsages;
use bevy::image::ImageSampler;
use bevy::prelude::*;
use bevy::render::render_resource::{Extent3d, TextureDimension, TextureFormat};
use exr::prelude::f16;

// Each numerical field uses a texel. Its channels carry the four bytes
// exactly, including the low bits of large addresses and world coordinates.
const HEADER: usize = 12;
const SUN: usize = 20;
const ENTRY: usize = 20;
const OVERFLOW: &str = "Light atlas size exceeds the device address space";

fn word(bytes: &mut Vec<u8>, value: u32) {
    for v in value.to_le_bytes() {
        bytes.extend_from_slice(&f16::from_f32(f32::from(v)).to_le_bytes());
    }
}

fn numbers(bytes: &mut Vec<u8>, values: impl IntoIterator<Item = f32>) {
    for value in values {
        word(bytes, value.to_bits());
    }
}

pub(super) fn pack(
    volume: Option<&Volume>,
    lamps: &[Lamp],
    tiles: &Tiles,
    suns: &[SunMap],
    limit: u32,
) -> Result<Image, String> {
    let mut header = [0.; 8];
    let mut cells: &[u8] = &[];
    if let Some(Volume {
        image,
        place,
        intensity,
    }) = volume
    {
        let size = image.texture_descriptor.size;
        let [w, h, d] =
            [size.width, size.height / 2, size.depth_or_array_layers / 3].map(|n| n as f32);
        let [x, y, z] = place.translation.to_array();
        header = [w, h, d, x, y, z, place.scale.x / w, *intensity];
        cells = image.data.as_deref().ok_or("Missing light cells")?;
    }
    let table = HEADER.checked_add(cells.len() / 8).ok_or(OVERFLOW)?;
    let mut count = table
        .checked_add(lamps.len().checked_mul(ENTRY).ok_or(OVERFLOW)?)
        .ok_or(OVERFLOW)?;
    let direct = count;
    count = count
        .checked_add(suns.len().checked_mul(SUN).ok_or(OVERFLOW)?)
        .ok_or(OVERFLOW)?;
    let mut shadow_offsets = Vec::new();
    for sun in suns {
        shadow_offsets.push(if sun.depth.is_empty() { 0 } else { count });
        count = count.checked_add(sun.depth.len() / 4).ok_or(OVERFLOW)?;
    }
    let mut offsets = Vec::new();
    for (_, tile) in &tiles.ready {
        offsets.push(count);
        count = count.checked_add(tile.pixels.len() / 8).ok_or(OVERFLOW)?;
    }
    i32::try_from(count).map_err(|_| OVERFLOW)?;
    let width = (count as f64).sqrt().ceil() as usize;
    let height = count.div_ceil(width);
    if width > limit as usize || height > limit as usize {
        return Err(format!(
            "The light atlas needs {width} × {height} pixels. This device supports {limit} per side."
        ));
    }
    let bytes = width
        .checked_mul(height)
        .and_then(|n| n.checked_mul(8))
        .ok_or(OVERFLOW)?;
    painting::memory::room_for(bytes as u64).map_err(|e| e.to_string())?;
    let mut data = Vec::new();
    data.try_reserve_exact(bytes)
        .map_err(|e| format!("Cannot allocate a light atlas. {e}"))?;
    numbers(&mut data, header);
    word(&mut data, lamps.len() as u32);
    word(&mut data, table as u32);
    word(&mut data, suns.len() as u32);
    word(&mut data, direct as u32);
    data.extend_from_slice(cells);
    for lamp in lamps {
        let i = tiles
            .ready
            .iter()
            .position(|(s, _)| *s == lamp.source)
            .ok_or("Missing pattern")?;
        let tile = &tiles.ready[i].1;
        let [width, height] = tile.size.to_array();
        numbers(&mut data, lamp.rows.to_cols_array().into_iter().take(12));
        for value in [width, height, offsets[i] as u32, lamp.flags] {
            word(&mut data, value);
        }
        numbers(
            &mut data,
            [lamp.strength, lamp.drift, lamp.start, lamp.elapsed],
        );
    }
    for (sun, shadow) in suns.iter().zip(shadow_offsets) {
        numbers(&mut data, sun.direction.to_array());
        numbers(&mut data, sun.power.to_array());
        let pattern = lamps
            .iter()
            .position(|l| l.id == sun.id)
            .map_or(u32::MAX, |i| i as u32);
        word(&mut data, pattern);
        word(&mut data, shadow as u32);
        numbers(
            &mut data,
            sun.matrix.transpose().to_cols_array().into_iter().take(12),
        );
    }
    for sun in suns {
        for &value in &sun.depth {
            data.extend_from_slice(&f16::from_f32(value).to_le_bytes());
        }
    }
    for (_, tile) in &tiles.ready {
        data.extend_from_slice(&tile.pixels);
    }
    debug_assert_eq!(data.len(), count * 8);
    data.resize(bytes, 0);
    let mut image = Image::new(
        Extent3d {
            width: width as u32,
            height: height as u32,
            depth_or_array_layers: 1,
        },
        TextureDimension::D2,
        data,
        TextureFormat::Rgba16Float,
        RenderAssetUsages::RENDER_WORLD,
    );
    image.sampler = ImageSampler::linear();
    Ok(image)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::export::tracer::indirect::Field;

    fn example() -> Volume {
        let field = Field {
            place: Transform::from_xyz(-120.7456, 1e-6, 170_001.0)
                .with_scale(Vec3::new(1., 2., 3.)),
            size: UVec3::new(2, 4, 6),
            cells: (0..48).map(|i| [Vec3::new(i as f32, 1., 0.5); 6]).collect(),
            reflected: Vec::new(),
            clearance: vec![[0.2, 0.4, 0.6, 0.8, 1., f32::INFINITY]; 48],
        };
        Volume::encode(&field, 1.).unwrap()
    }

    #[test]
    fn web_atlas_keeps_the_native_lobes_clearances_and_world_coordinates() {
        assert!(pack(Some(&example()), &[], &Tiles::default(), &[], 17).is_err());
        let volume = example();
        let data = volume.image.data.unwrap();
        let image = pack(Some(&example()), &[], &Tiles::default(), &[], 18).unwrap();
        assert_eq!(image.texture_descriptor.dimension, TextureDimension::D2);
        assert_eq!((image.width(), image.height()), (18, 17));
        let bytes = image.data.unwrap();
        assert_eq!(data, bytes[HEADER * 8..HEADER * 8 + data.len()]);
        let read = |i: usize| {
            let channels = &bytes[i * 8..][..8];
            f32::from_le_bytes(std::array::from_fn(|i| {
                f16::from_le_bytes([channels[i * 2], channels[i * 2 + 1]]).to_f32() as u8
            }))
        };
        assert_eq!(
            std::array::from_fn(read),
            [2., 4., 6., -120.7456, 1e-6, 170001., 0.5, 1.]
        );
    }
}
