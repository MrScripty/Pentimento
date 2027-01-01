use super::{Arc, DynamicImage, Images, Vec2, Vec3, Vec4};
use super::{ColorSpace, Encoding, convert_color};
use image::GenericImageView;
use std::collections::HashMap;

type Bound = (Arc<DynamicImage>, Encoding);

pub(super) enum Source {
    Single(Bound),
    Tiles(HashMap<(u32, u32), Bound>),
}

impl Source {
    pub(super) fn bind(
        images: &Images,
        key: &str,
        explicit: Option<Encoding>,
    ) -> Result<Self, String> {
        let Some((prefix, suffix)) = key.split_once("<UDIM>") else {
            return images
                .get(key)
                .ok_or("missing or empty image")?
                .bind(explicit)
                .map(Self::Single);
        };
        if suffix.contains("<UDIM>") {
            return Err("multiple UDIM tokens in".into());
        }
        let mut tiles = HashMap::new();
        for (name, image) in images {
            let Some(id) = name
                .strip_prefix(prefix)
                .and_then(|s| s.strip_suffix(suffix))
            else {
                continue;
            };
            if id.len() != 4 || !id.bytes().all(|c| c.is_ascii_digit()) {
                continue;
            }
            let Some(tile) = id.parse::<u32>().ok().and_then(|n| n.checked_sub(1001)) else {
                continue;
            };
            tiles.insert((tile % 10, tile / 10), image.bind(explicit)?);
        }
        if tiles.is_empty() {
            return Err("no bound UDIM tiles for".into());
        }
        Ok(Self::Tiles(tiles))
    }

    fn resolve(&self, uv: Vec2) -> Option<(&Bound, Vec2)> {
        match self {
            Self::Single(image) => Some((image, uv)),
            Self::Tiles(tiles) => {
                let cell = uv.floor();
                // Bound each axis before conversion. Column ten must not
                // alias the first tile on the next row.
                if !(0.0..10.0).contains(&cell.x) || !(0.0..900.0).contains(&cell.y) {
                    return None;
                }
                let image = tiles.get(&(cell.x as u32, cell.y as u32))?;
                Some((image, uv - cell))
            }
        }
    }
}

pub(super) struct Texture {
    pub(super) image: Source,
    pub(super) nearest: bool,
    pub(super) address: [Address; 2],
}

pub(super) enum Address {
    Periodic,
    Constant,
    Clamp,
    Mirror,
}

impl Address {
    pub(super) fn parse(value: &str) -> Result<Self, String> {
        match value {
            "constant" => Ok(Self::Constant),
            "periodic" => Ok(Self::Periodic),
            "clamp" => Ok(Self::Clamp),
            "mirror" => Ok(Self::Mirror),
            _ => Err("unsupported texture address mode".into()),
        }
    }

    fn coordinate(&self, i: i64, size: u32) -> Option<u32> {
        let size = i64::from(size);
        // All branches address an existing texel. Images were checked nonempty.
        Some(match self {
            Self::Constant if !(0..size).contains(&i) => return None,
            Self::Constant => i,
            Self::Periodic => i.rem_euclid(size),
            Self::Clamp => i.clamp(0, size - 1),
            Self::Mirror => {
                let p = i.rem_euclid(2 * size);
                p.min(2 * size - 1 - p)
            }
        } as u32)
    }
}

impl Texture {
    /// The UV footprint of a texel on the tile containing this sample.
    pub(super) fn texel_size(&self, uv: Vec2) -> Option<Vec2> {
        let ((image, _), _) = self.image.resolve(uv)?;
        Some(Vec2::new(image.width() as f32, image.height() as f32).recip())
    }

    // DynamicImage::get_pixel converts to RGBA8. Read high precision storage
    // directly so height maps retain detail and emission can exceed white.
    pub(super) fn linear_texel(
        encoding: Encoding,
        image: &DynamicImage,
        x: u32,
        y: u32,
        working_space: ColorSpace,
    ) -> Vec4 {
        use DynamicImage::*;
        let raw = match image {
            ImageRgb32F(i) => Vec3::from_array(i.get_pixel(x, y).0).extend(1.),
            ImageRgba32F(i) => Vec4::from_array(i.get_pixel(x, y).0),
            ImageRgb16(i) => {
                (Vec3::from_array(i.get_pixel(x, y).0.map(f32::from)) / 65535.).extend(1.)
            }
            ImageRgba16(i) => Vec4::from_array(i.get_pixel(x, y).0.map(f32::from)) / 65535.,
            ImageLuma16(i) => Vec3::splat(f32::from(i.get_pixel(x, y)[0]) / 65535.).extend(1.),
            ImageLumaA16(i) => {
                let [l, a] = i.get_pixel(x, y).0.map(f32::from);
                Vec3::splat(l).extend(a) / 65535.
            }
            i if matches!(encoding, Encoding::Srgb) => {
                let [r, g, b, a] = i.get_pixel(x, y).0;
                let linear = Vec3::from_array([r, g, b].map(painting::srgb::srgb_to_linear));
                return convert_color(
                    linear.extend(f32::from(a) / 255.),
                    ColorSpace::Rec709,
                    working_space,
                );
            }
            i => Vec4::from_array(i.get_pixel(x, y).0.map(f32::from)) / 255.,
        };
        let (linear, source) = encoding.linearize(raw);
        source.map_or(linear, |src| convert_color(linear, src, working_space))
    }

    pub(super) fn sample(&self, uv: Vec2, default: Vec4, working_space: ColorSpace) -> Vec4 {
        let Some(((image, encoding), uv)) = self.image.resolve(uv) else {
            return default;
        };
        let (w, h) = image.dimensions();
        let p = uv * Vec2::new(w as f32, h as f32);
        let texel = |x, y| {
            let Some(x) = self.address[0].coordinate(x, w) else {
                return default;
            };
            let Some(y) = self.address[1].coordinate(y, h) else {
                return default;
            };
            Self::linear_texel(*encoding, image, x, y, working_space)
        };
        if self.nearest {
            return texel(p.x.floor() as i64, p.y.floor() as i64);
        }
        let p = p - 0.5;
        let (x, y) = (p.x.floor() as i64, p.y.floor() as i64);
        let f = p - p.floor();
        let row = |v| texel(x, v).lerp(texel(x.saturating_add(1), v), f.x);
        row(y).lerp(row(y.saturating_add(1)), f.y)
    }
}
