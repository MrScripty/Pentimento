//! The painted height of an object as one plane that can be read anywhere.

use crate::relief::{Heights, Rectangle};
use crate::slopes::Slopes;
use crate::stroke_paint::StrokePaint;
use crate::threads;
use crate::uv_layers::UvLayersDocument;
use glam::Vec2;

/// Rows added up by one task.
const BAND: u32 = 64;

/// Height of every texel in the object's units, over all visible layers.
#[derive(Clone, Debug, PartialEq)]
pub struct HeightMap {
    size: (u32, u32),
    /// All texels.
    heights: Heights,
    /// No height is farther from zero.
    most: f32,
}

impl HeightMap {
    pub fn new(size: (u32, u32), values: Vec<f32>) -> Self {
        assert_eq!(values.len(), size.0 as usize * size.1 as usize);
        let most = furthest(&values);
        let region = (0, 0, size.0, size.1);
        Self {
            size,
            heights: Heights { region, values },
            most,
        }
    }

    /// Add up the layers. `active` and `stroke` are as in
    /// [`UvLayersDocument::height_region`].
    pub fn of(
        document: &UvLayersDocument,
        active: Option<&[[f32; 4]]>,
        stroke: Option<&StrokePaint>,
    ) -> Self {
        let (width, height) = (document.width, document.height);
        let jobs = height.div_ceil(BAND) as usize;
        let threads = threads::for_work(width as usize * height as usize, 1 << 16);
        let bands = threads::in_order(threads, jobs, |band| {
            let y = band as u32 * BAND;
            let region = (0, y, width, BAND.min(height - y));
            let values = document.height_region(active, stroke, region).values;
            let most = furthest(&values);
            (values, most)
        });
        let most = bands.iter().fold(0.0, |most: f32, band| most.max(band.1));
        let bands: Vec<_> = bands.into_iter().map(|band| band.0).collect();
        Self {
            size: (width, height),
            heights: Heights {
                region: (0, 0, width, height),
                values: bands.concat(),
            },
            most,
        }
    }

    /// Heights of a rectangle inside the texture.
    pub fn region(&self, region: Rectangle) -> Heights {
        let (x, y, width, height) = region;
        let across = self.size.0 as usize;
        let rows = (y as usize..(y + height) as usize).flat_map(|row| {
            let start = row * across + x as usize;
            &self.heights.values[start..start + width as usize]
        });
        Heights {
            region,
            values: rows.copied().collect(),
        }
    }

    pub fn size(&self) -> (u32, u32) {
        self.size
    }
    pub fn values(&self) -> &[f32] {
        &self.heights.values
    }
    /// All heights as they are shown.
    pub fn times(&self, amount: f32) -> Heights {
        Heights {
            region: self.heights.region,
            values: self.values().iter().map(|h| h * amount).collect(),
        }
    }
    /// A bound of all heights on both sides of zero.
    pub fn most(&self) -> f32 {
        self.most
    }

    /// Change of height from texel to texel along u and v, for a texture to be filtered,
    /// and the greatest of them.
    pub fn slopes(&self, slopes: &Slopes) -> (Vec<[f32; 2]>, f32) {
        assert_eq!(slopes.size(), self.size);
        let (width, height) = self.size;
        let jobs = height.div_ceil(BAND) as usize;
        let threads = threads::for_work(self.values().len(), 1 << 16);
        let bands = threads::in_order(threads, jobs, |band| {
            let y = band as u32 * BAND;
            let part = slopes.region(&self.heights, (0, y, width, BAND.min(height - y)));
            let steepest = furthest(part.as_flattened());
            (part, steepest)
        });
        let steepest = bands.iter().fold(0.0, |most: f32, band| most.max(band.1));
        let bands: Vec<_> = bands.into_iter().map(|band| band.0).collect();
        (bands.concat(), steepest)
    }

    /// Replace a rectangle. The bound only grows, so it stays one.
    pub fn update(&mut self, heights: &Heights) {
        let (x, y, width, _) = heights.region;
        for (row, part) in heights.values.chunks(width.max(1) as usize).enumerate() {
            let start = (y as usize + row) * self.size.0 as usize + x as usize;
            self.heights.values[start..start + part.len()].copy_from_slice(part);
        }
        self.most = self.most.max(furthest(&heights.values));
    }

    /// Height at a place of the texture, as the renderer filters it.
    pub fn sample(&self, uv: Vec2) -> f32 {
        let (width, height) = self.size;
        let last = Vec2::new(width as f32 - 1.0, height as f32 - 1.0);
        // Whole numbers are the centres of texels.
        let at = (uv * (last + 1.0) - 0.5).clamp(Vec2::ZERO, last);
        if at.is_nan() {
            return 0.0;
        }
        let low = at.floor();
        let part = at - low;
        let (x, y) = (low.x as usize, low.y as usize);
        let right = usize::from(x + 1 < width as usize);
        let below = width as usize * usize::from(y + 1 < height as usize);
        let i = y * width as usize + x;
        let values = &self.heights.values;
        let mix = |a: f32, b: f32, t: f32| a + (b - a) * t;
        mix(
            mix(values[i], values[i + right], part.x),
            mix(values[i + below], values[i + below + right], part.x),
            part.y,
        )
    }

    /// The texels that [`Self::sample`] reads.
    pub(crate) fn footprint(&self, uv: Vec2) -> Rectangle {
        let last = Vec2::new(self.size.0 as f32 - 1.0, self.size.1 as f32 - 1.0);
        let at = (uv * (last + 1.0) - 0.5).max(Vec2::ZERO).min(last);
        let (x, y) = (at.x as u32, at.y as u32);
        let right = u32::from(x + 1 < self.size.0);
        let below = u32::from(y + 1 < self.size.1);
        (x, y, 1 + right, 1 + below)
    }
}

fn furthest(values: &[f32]) -> f32 {
    values.iter().fold(0.0, |most, h| most.max(h.abs()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn heights_are_read_between_the_centres_of_texels() {
        let slope = |x: usize, y: usize| x as f32 + y as f32 * 10.0;
        let values = (0..12).map(|i| slope(i % 4, i / 4)).collect();
        let map = HeightMap::new((4, 3), values);
        let at = |x: f32, y: f32| map.sample(Vec2::new(x / 4.0, y / 3.0));
        assert_eq!(at(0.5, 0.5), 0.0);
        assert!((at(2.0, 1.5) - 11.5).abs() < 1e-5);
        assert!((at(1.75, 2.25) - (1.25 + 17.5)).abs() < 1e-5);
        // Beyond the outermost centres the border goes on.
        assert_eq!(at(0.0, 0.0), 0.0);
        assert_eq!(at(9.0, 9.0), 23.0);
        assert_eq!(map.sample(Vec2::NAN), 0.0);
        assert_eq!(map.most(), 23.0);
        assert_eq!(map.footprint(Vec2::new(0.5, 0.5)), (1, 1, 2, 2));
        assert_eq!(map.footprint(Vec2::splat(5.0)), (3, 2, 1, 1));
    }

    #[test]
    fn a_changed_rectangle_replaces_only_itself() {
        let mut map = HeightMap::new((4, 4), vec![1.0; 16]);
        map.update(&Heights {
            region: (1, 2, 2, 1),
            values: vec![-3.0, 2.0],
        });
        let changed: Vec<_> = (0..16).filter(|i| map.values()[*i] != 1.0).collect();
        assert_eq!(changed, [9, 10]);
        assert_eq!(map.most(), 3.0);
    }
}
