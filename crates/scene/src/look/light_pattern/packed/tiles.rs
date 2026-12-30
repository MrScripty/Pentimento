//! Cache by picture identity or water sharpness, independently of placement.
//! Changing the lamp's position or the probe grid doesn't retrace the water.
use super::super::{STEPS, Source, caustics};
use bevy::prelude::*;
use exr::prelude::f16;
use web_time::{Duration, Instant};

pub(super) struct Tile {
    pub size: UVec2,
    pub pixels: Vec<u8>,
}

impl Tile {
    // Row-major half floats. Each mip starts immediately after the last.
    // Small versions are averaged in linear light, as in the native sampler.
    fn buffer(size: UVec2) -> Result<Vec<u8>, String> {
        let texels = |s: UVec2| (s.x * s.y) as usize;
        let half = |s: UVec2| (s / 2).max(UVec2::ONE);
        let mut total = 1;
        let mut level = size;
        while level != UVec2::ONE {
            total += texels(level);
            level = half(level);
        }
        let mut pixels = Vec::new();
        pixels
            .try_reserve_exact(total * 8)
            .map_err(|e| format!("Cannot allocate a light pattern. {e}"))?;
        Ok(pixels)
    }

    fn new(size: UVec2, colors: impl Iterator<Item = Vec3>) -> Result<Self, String> {
        let half = |s: UVec2| (s / 2).max(UVec2::ONE);
        let texels = |s: UVec2| (s.x * s.y) as usize;
        let mut pixels = Self::buffer(size)?;
        for color in colors {
            pixels.extend_from_slice(&encode(color));
        }
        let mut level = size;
        let mut first = 0;
        while level != UVec2::ONE {
            let next = half(level);
            for y in 0..next.y {
                for x in 0..next.x {
                    let read = |dx: u32, dy: u32| {
                        let i =
                            (2 * x + dx).min(level.x - 1) + (2 * y + dy).min(level.y - 1) * level.x;
                        decode(&pixels[(first + i as usize) * 8..])
                    };
                    let mean = (read(0u32, 0u32) + read(1, 0) + read(0, 1) + read(1, 1)) * 0.25;
                    pixels.extend_from_slice(&encode(mean));
                }
            }
            first += texels(level);
            level = next;
        }
        Ok(Self { size, pixels })
    }
}

fn encode(color: Vec3) -> [u8; 8] {
    let mut bytes = [0; 8];
    for (pair, value) in bytes.chunks_exact_mut(2).zip(color.to_array()) {
        pair.copy_from_slice(&f16::from_f32(value.clamp(-65504., 65504.)).to_le_bytes());
    }
    bytes
}

fn decode(bytes: &[u8]) -> Vec3 {
    Vec3::from_array(std::array::from_fn(|i| {
        f16::from_le_bytes([bytes[i * 2], bytes[i * 2 + 1]]).to_f32()
    }))
}

#[derive(Default)]
pub(super) struct Tiles {
    pub ready: Vec<(Source, Tile)>,
    making: Option<(u8, caustics::Progressive)>,
}

impl Tiles {
    /// At most one in-flight net. Leave the prior atlas visible until all of
    /// the sources for the replacement are present.
    pub fn prepare(&mut self, sources: &[Source], budget: Duration) -> Result<bool, String> {
        self.ready.retain(|(source, _)| sources.contains(source));
        if self
            .making
            .as_ref()
            .is_some_and(|(s, _)| !sources.contains(&Source::Net(*s)))
        {
            self.making = None;
        }
        let until = Instant::now() + budget;
        for source in sources {
            if self.ready.iter().any(|(s, _)| s == source) {
                continue;
            }
            let tile = match source {
                Source::Net(step) => {
                    if self.making.is_none() {
                        self.making =
                            Some((*step, caustics::Progressive::new(f32::from(*step) / STEPS)?));
                    }
                    let (_, work) = self.making.as_mut().unwrap();
                    if !work.advance(|| Instant::now() >= until) {
                        return Ok(false);
                    }
                    let (step, work) = self.making.take().unwrap();
                    let tile = Tile::new(
                        UVec2::splat(caustics::EDGE as u32),
                        work.finish().into_iter().map(Vec3::splat),
                    )?;
                    self.ready.push((Source::Net(step), tile));
                    return Ok(false);
                }
                Source::Slide(slide) if slide.managed() => {
                    let size = UVec2::new(slide.width, slide.height);
                    let mut pixels = Tile::buffer(size)?;
                    slide.write_managed_levels(&mut pixels);
                    Tile { size, pixels }
                }
                Source::Slide(slide) => {
                    Tile::new(UVec2::new(slide.width, slide.height), slide.linear_pixels())?
                }
            };
            self.ready.push((source.clone(), tile));
            if Instant::now() >= until {
                return Ok(false);
            }
        }
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packed_mip_chain_reaches_one_texel_for_thin_images() {
        for (w, h) in [(1, 4), (4, 1), (2, 2), (3, 5)] {
            let size = UVec2::new(w, h);
            let image = Tile::new(size, (0..w * h).map(|i| Vec3::splat(i as f32))).unwrap();
            let last = decode(&image.pixels[image.pixels.len() - 8..]);
            if w * h == 4 {
                assert_eq!(last, Vec3::splat(1.5));
            } else {
                assert_eq!(image.pixels.len(), (15 + 2 + 1) * 8);
                assert_eq!(last, Vec3::splat(5.));
            }
        }
    }
}
