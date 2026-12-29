//! Pictures that lights shine through, like slides in a projector.

#[cfg(not(target_arch = "wasm32"))]
use bevy::asset::RenderAssetUsages;
use bevy::color::Srgba;
use bevy::prelude::*;
#[cfg(not(target_arch = "wasm32"))]
use bevy::render::render_resource::{Extent3d, TextureDimension, TextureFormat};
use serde::{Deserialize, Serialize};
#[cfg(not(target_arch = "wasm32"))]
use std::io::Read;
#[cfg(not(target_arch = "wasm32"))]
use std::path::Path;

/// Longest edge of a picture in a project. Larger ones are made smaller.
const MOST_EDGE: u32 = 1024;
/// Largest file that is read.
const MOST_BYTES: u64 = 1 << 28;
const LONGEST_NAME: usize = 256;

/// A picture from a file, which the project carries along.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Slide {
    pub name: String,
    pub width: u32,
    pub height: u32,
    /// Red, green, blue and one unused byte of each pixel, as sRGB.
    #[serde(with = "painting::pixel_codec")]
    pub(super) pixels: Vec<u32>,
}

impl Slide {
    /// Read a picture. Light passes freely where it is transparent.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn read(path: &Path) -> Result<Self, String> {
        if !path.is_absolute() {
            return Err("Enter the full path of the file, starting with /.".into());
        }
        let mut file = crate::project_file::open_regular(path)?;
        let length = file.metadata().map_err(|e| e.to_string())?.len();
        if length > MOST_BYTES {
            return Err("This picture is larger than 256 MB. Use a smaller version of it.".into());
        }
        let mut bytes = Vec::with_capacity(length as usize);
        (&mut file)
            .take(MOST_BYTES)
            .read_to_end(&mut bytes)
            .map_err(|e| format!("Cannot read the picture: {e}"))?;
        Self::decode(
            path.file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned(),
            &bytes,
        )
    }

    pub fn decode(name: String, bytes: &[u8]) -> Result<Self, String> {
        if bytes.len() as u64 > MOST_BYTES {
            return Err("This picture is larger than 256 MB. Use a smaller version of it.".into());
        }
        let picture = crate::import::read_picture(bytes, MOST_EDGE)
            .ok_or("This is not a picture that can be read. Use a PNG, JPEG or WebP file.")?;
        let (width, height) = picture.dimensions();
        let pixels = picture.pixels().map(|pixel| clear(pixel.0)).collect();
        let slide = Self {
            name,
            width,
            height,
            pixels,
        };
        slide.validate()?;
        Ok(slide)
    }

    /// Slides are stored in display space. Average transmitted power in linear light.
    pub(in crate::look) fn mean(&self) -> Vec3 {
        let sum: Vec3 = self
            .pixels
            .iter()
            .map(|p| {
                let [r, g, b, _] = p.to_le_bytes();
                Vec3::from_array([r, g, b].map(|c| Srgba::gamma_function(c as f32 / 255.)))
            })
            .sum();
        sum / self.pixels.len() as f32
    }

    pub fn validate(&self) -> Result<(), String> {
        let fits = |edge: u32| (1..=MOST_EDGE).contains(&edge);
        let valid = fits(self.width)
            && fits(self.height)
            && self.pixels.len() == self.width as usize * self.height as usize
            && self.name.len() <= LONGEST_NAME;
        valid
            .then_some(())
            .ok_or("A picture of the project's lights is damaged.".into())
    }

    /// Memory that it takes.
    pub fn bytes(&self) -> usize {
        self.pixels.len() * 4
    }

    /// The picture as a texture, with smaller versions for where it is far away.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn image(&self) -> Image {
        let (mut width, mut height) = (self.width as usize, self.height as usize);
        let mut data: Vec<u8> = bytemuck::cast_slice(&self.pixels).to_vec();
        let linear: Vec<f32> = (0..=255)
            .map(|v| Srgba::gamma_function(v as f32 / 255.0))
            .collect();
        let pixels = bytemuck::cast_slice::<u32, [u8; 4]>(&self.pixels).iter();
        let mut level: Vec<Vec3> = pixels
            .map(|p| Vec3::from_array([0, 1, 2].map(|c| linear[p[c] as usize])))
            .collect();
        let mut levels = 1;
        while width.max(height) > 1 {
            let (half_width, half_height) = ((width / 2).max(1), (height / 2).max(1));
            let next = |i: usize| {
                let (x, y) = (i % half_width * 2, i / half_width * 2);
                let (right, below) = ((x + 1).min(width - 1), (y + 1).min(height - 1));
                let corners = [(x, y), (right, y), (x, below), (right, below)];
                corners
                    .map(|(x, y)| level[y * width + x])
                    .iter()
                    .sum::<Vec3>()
                    * 0.25
            };
            level = (0..half_width * half_height).map(next).collect();
            data.extend(level.iter().flat_map(coded));
            (width, height) = (half_width, half_height);
            levels += 1;
        }
        let mut image = Image::new_uninit(
            Extent3d {
                width: self.width,
                height: self.height,
                depth_or_array_layers: 1,
            },
            TextureDimension::D2,
            TextureFormat::Rgba8UnormSrgb,
            RenderAssetUsages::RENDER_WORLD,
        );
        image.sampler = super::sampler();
        image.texture_descriptor.mip_level_count = levels;
        image.data = Some(data);
        image
    }
}

/// A pixel over white, by how much it covers.
fn clear([r, g, b, a]: [u8; 4]) -> u32 {
    let over = |v: u8| 255 - (u32::from(255 - v) * u32::from(a) / 255) as u8;
    u32::from_le_bytes([over(r), over(g), over(b), 255])
}

#[cfg(not(target_arch = "wasm32"))]
fn coded(light: &Vec3) -> [u8; 4] {
    use painting::srgb::linear_to_srgb as byte;
    [byte(light.x), byte(light.y), byte(light.z), 255]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn light_passes_where_a_picture_is_transparent() {
        assert_eq!(clear([10, 20, 30, 255]).to_le_bytes(), [10, 20, 30, 255]);
        assert_eq!(clear([10, 20, 30, 0]).to_le_bytes(), [255; 4]);
        let half = clear([0, 0, 0, 128]).to_le_bytes();
        assert_eq!(half[..3], [127; 3]);
    }

    #[test]
    fn smaller_versions_keep_the_average_light() {
        let (black, white) = (clear([0, 0, 0, 255]), clear([255; 4]));
        let slide = Slide {
            name: "bars.png".into(),
            width: 4,
            height: 2,
            pixels: [black, white].repeat(4),
        };
        slide.validate().unwrap();
        let image = slide.image();
        assert_eq!(image.texture_descriptor.mip_level_count, 3);
        let data = image.data.unwrap();
        assert_eq!(data.len(), 4 * (8 + 2 + 1));
        assert_eq!(data[data.len() - 4..], [188, 188, 188, 255]);
        let cut = Slide { height: 3, ..slide };
        assert!(cut.validate().is_err());
    }
}
