//! Bilinear sampling at texel centres. Decode sRGB before filtering.
use bevy::prelude::*;

#[derive(Clone, Copy)]
pub(crate) struct Pixels<'a> {
    pub width: u32,
    pub height: u32,
    pub rgba: &'a [u8],
    pub srgb: bool,
    pub half: bool,
    pub repeats: bool,
}

impl Pixels<'_> {
    pub(crate) fn sample(&self, uv: Vec2) -> Vec4 {
        let at = if self.repeats {
            uv - uv.floor()
        } else {
            uv.clamp(Vec2::ZERO, Vec2::ONE)
        };
        let pixel = at * Vec2::new(self.width as f32, self.height as f32) - 0.5;
        let base = pixel.floor().as_i64vec2();
        let weight = pixel - pixel.floor();
        let index = |i: i64, n: u32| {
            if self.repeats {
                i.rem_euclid(n as i64) as usize
            } else {
                i.clamp(0, n as i64 - 1) as usize
            }
        };
        let read = |x, y| {
            let pixel = index(y, self.height) * self.width as usize + index(x, self.width);
            if self.half {
                return Vec4::from_array(crate::paint_pixels::decode(
                    self.rgba.as_chunks::<8>().0[pixel],
                ));
            }
            let i = 4 * pixel;
            let value = Vec4::from_array(std::array::from_fn(|c| self.rgba[i + c] as f32 / 255.));
            if self.srgb {
                value.truncate().map(Srgba::gamma_function).extend(value.w)
            } else {
                value
            }
        };
        let row = |y| read(base.x, y).lerp(read(base.x + 1, y), weight.x);
        row(base.y).lerp(row(base.y + 1), weight.y)
    }
}
