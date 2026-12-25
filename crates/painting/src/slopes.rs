//! How height changes from texel to texel, without crossing the borders of charts.
//!
//! Neighbouring texels of different charts lie at different places of the object, so
//! their heights must not be compared. [`Slopes`] remembers which ones belong
//! together. It needs no geometry, so it stays right however the surface is
//! sculpted, as long as its texture layout stays.

use crate::relief::{Heights, Rectangle};
use crate::surface_mesh::NO_FACE;

/// Whether height can be compared with the texel on each side.
const LEFT: u8 = 1;
const RIGHT: u8 = 2;
const ABOVE: u8 = 4;
const BELOW: u8 = 8;

/// Where the charts of a texture layout end.
pub struct Slopes {
    size: (u32, u32),
    /// The neighbours of each texel that belong to its chart.
    joined: Vec<u8>,
    /// Texels just outside a chart and the texel inside that each repeats, sorted.
    gutter: Vec<(u32, u32)>,
}

impl Slopes {
    /// Texels around a rectangle whose height its slopes depend on.
    const MARGIN: u32 = 5;

    /// `owner` is the triangle at each texel and `chart` the number of each triangle's
    /// chart.
    pub(crate) fn new(
        size: (u32, u32),
        owner: &[u32],
        chart: &[u32],
        gutter: Vec<(u32, u32)>,
    ) -> Self {
        let width = size.0 as usize;
        let chart_at = |texel: usize| match owner[texel] {
            NO_FACE => None,
            face => Some(chart[face as usize]),
        };
        let mut joined = vec![0; owner.len()];
        for texel in 0..owner.len() {
            let Some(own) = chart_at(texel) else {
                continue;
            };
            let same = |other: usize| chart_at(other) == Some(own);
            if !(texel + 1).is_multiple_of(width) && same(texel + 1) {
                joined[texel] |= RIGHT;
                joined[texel + 1] |= LEFT;
            }
            if texel + width < owner.len() && same(texel + width) {
                joined[texel] |= BELOW;
                joined[texel + width] |= ABOVE;
            }
        }
        Self {
            size,
            joined,
            gutter,
        }
    }

    pub fn size(&self) -> (u32, u32) {
        self.size
    }

    /// The rectangle of heights that the slopes of `region` depend on.
    pub fn reach(&self, (x, y, width, height): Rectangle) -> Rectangle {
        let left = x.saturating_sub(Self::MARGIN);
        let top = y.saturating_sub(Self::MARGIN);
        let right = (x + width + Self::MARGIN).min(self.size.0);
        let bottom = (y + height + Self::MARGIN).min(self.size.1);
        (left, top, right - left, bottom - top)
    }

    /// Every texel of a rectangle, or the one inside a chart that it repeats.
    pub(crate) fn visit(&self, (x, y, width, height): Rectangle, mut visit: impl FnMut(u32)) {
        for y in y..y + height {
            let row = y * self.size.0 + x;
            let start = self.gutter.partition_point(|g| g.0 < row);
            let mut outside = self.gutter[start..].iter().peekable();
            for texel in row..row + width {
                while outside.next_if(|g| g.0 < texel).is_some() {}
                let inside = outside.next_if(|g| g.0 == texel);
                visit(inside.map_or(texel, |g| g.1));
            }
        }
    }

    /// Change of height for one texel along u and v. `heights` covers the texels
    /// around it.
    #[inline]
    pub(crate) fn at(&self, heights: &Heights, texel: u32) -> [f32; 2] {
        let joined = self.joined[texel as usize];
        let (x, y) = (texel % self.size.0, texel / self.size.0);
        let here = heights.at(x, y);
        let change = |before: Option<f32>, after: Option<f32>| match (before, after) {
            (Some(a), Some(b)) => (b - a) * 0.5,
            (Some(a), None) => here - a,
            (None, Some(b)) => b - here,
            (None, None) => 0.0,
        };
        let read = |side: u8, x: u32, y: u32| (joined & side != 0).then(|| heights.at(x, y));
        [
            change(
                read(LEFT, x.wrapping_sub(1), y),
                read(RIGHT, x.wrapping_add(1), y),
            ),
            change(
                read(ABOVE, x, y.wrapping_sub(1)),
                read(BELOW, x, y.wrapping_add(1)),
            ),
        ]
    }

    /// The changes for a rectangle of texels, as a texture to be filtered. `heights`
    /// covers at least [`Self::reach`] of it.
    pub fn region(&self, heights: &Heights, region: Rectangle) -> Vec<[f32; 2]> {
        let mut out = Vec::with_capacity(region.2 as usize * region.3 as usize);
        self.visit(region, |texel| out.push(self.at(heights, texel)));
        out
    }
}
