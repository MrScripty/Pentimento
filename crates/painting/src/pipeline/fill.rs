//! Filling, gradients and filters on a canvas layer.

use glam::Vec2;

use super::PaintingPipeline;
use crate::blend::LayerBlend;
use crate::pixel_filter::{self, PixelFilter, likeness};

/// How a fill or gradient lands on the active layer.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct CanvasFill {
    pub opacity: f32,
    pub blend: LayerBlend,
    /// Most difference, 0 to 1, that still counts as the same colour.
    pub tolerance: f32,
    /// Fill only the connected area; otherwise every matching pixel.
    pub contiguous: bool,
    /// Judge colours by the whole picture instead of the active layer.
    pub sample_all: bool,
}

impl Default for CanvasFill {
    fn default() -> Self {
        Self {
            opacity: 1.,
            blend: LayerBlend::Normal,
            tolerance: 0.1,
            contiguous: true,
            sample_all: false,
        }
    }
}

impl PaintingPipeline {
    /// Fill the area around a pixel that looks like it. `color` is straight RGBA.
    pub fn fill_at(
        &mut self,
        x: u32,
        y: u32,
        color: [f32; 4],
        fill: &CanvasFill,
    ) -> Result<bool, String> {
        let (width, height) = (self.width(), self.height());
        if x >= width || y >= height {
            return Ok(false);
        }
        let sampled = fill
            .sample_all
            .then(|| self.layers.document_composite_pixels());
        let alpha_lock = self.layers.active_layer().is_some_and(|l| l.alpha_lock);
        self.edit_pixels(|pixels, width, height| {
            let look = sampled.as_deref().unwrap_or(pixels);
            let start = (y * width + x) as usize;
            let coverage = if fill.contiguous {
                flood(look, width, height, start, fill.tolerance)
            } else {
                look.iter()
                    .map(|p| likeness(*p, look[start], fill.tolerance))
                    .collect()
            };
            let color = [color[0], color[1], color[2], color[3] * fill.opacity];
            pixel_filter::fill(pixels, Some(&coverage), fill.blend, alpha_lock, |_| color);
        })
    }

    /// Lay a gradient from one point to another. Colours are straight RGBA.
    pub fn gradient(
        &mut self,
        from: Vec2,
        to: Vec2,
        colors: [[f32; 4]; 2],
        radial: bool,
        fill: &CanvasFill,
    ) -> Result<bool, String> {
        if !from.is_finite() || !to.is_finite() || from == to {
            return Ok(false);
        }
        let alpha_lock = self.layers.active_layer().is_some_and(|l| l.alpha_lock);
        self.edit_pixels(|pixels, width, _| {
            pixel_filter::fill(pixels, None, fill.blend, alpha_lock, |i| {
                let at = Vec2::new((i as u32 % width) as f32, (i as u32 / width) as f32) + 0.5;
                let t = gradient_position(at.extend(0.0), from.extend(0.0), to.extend(0.0), radial);
                gradient_color(colors, t, fill.opacity)
            });
        })
    }

    pub fn filter(&mut self, filter: PixelFilter) -> Result<bool, String> {
        self.edit_pixels(|pixels, width, height| {
            pixel_filter::apply(pixels, width, height, filter, None);
        })
    }
}

/// Place between the gradient's ends, 0 to 1.
pub fn gradient_position(at: glam::Vec3, from: glam::Vec3, to: glam::Vec3, radial: bool) -> f32 {
    let line = to - from;
    let t = if radial {
        at.distance(from) / line.length()
    } else {
        (at - from).dot(line) / line.length_squared()
    };
    t.clamp(0.0, 1.0)
}

/// Straight colour at a place on the gradient, mixed as it is displayed.
pub fn gradient_color(colors: [[f32; 4]; 2], t: f32, opacity: f32) -> [f32; 4] {
    let [a, b] = colors;
    let alpha = a[3] + (b[3] - a[3]) * t;
    // A transparent end lends its colour in proportion to its own alpha.
    let k = if alpha > 0.0 { b[3] * t / alpha } else { t };
    let mix = |c: usize| {
        let (x, y) = (pixel_filter::encode(a[c]), pixel_filter::encode(b[c]));
        pixel_filter::decode(x + (y - x) * k)
    };
    [mix(0), mix(1), mix(2), alpha * opacity]
}

/// Connected pixels like the one at `start`, with one soft pixel around them so
/// a fill meets antialiased edges without a halo.
fn flood(look: &[[f32; 4]], width: u32, height: u32, start: usize, tolerance: f32) -> Vec<f32> {
    let (w, h) = (width as usize, height as usize);
    let mut out = vec![0.0f32; w * h];
    let seed = look[start];
    let like = |i: usize| likeness(look[i], seed, tolerance) > 0.0;
    let mut spans = vec![start];
    while let Some(i) = spans.pop() {
        if out[i] > 0.0 {
            continue;
        }
        let row = i / w * w;
        let (mut left, mut right) = (i, i);
        while left > row && out[left - 1] == 0.0 && like(left - 1) {
            left -= 1;
        }
        while right + 1 < row + w && out[right + 1] == 0.0 && like(right + 1) {
            right += 1;
        }
        out[left..=right].fill(1.0);
        for next in [row.checked_sub(w), Some(row + w).filter(|r| *r < w * h)]
            .into_iter()
            .flatten()
        {
            let mut open = false;
            for x in left - row..=right - row {
                let fits = out[next + x] == 0.0 && like(next + x);
                if fits && !open {
                    spans.push(next + x);
                }
                open = fits;
            }
        }
    }
    let solid = out.clone();
    for y in 0..h {
        for x in 0..w {
            let i = y * w + x;
            if solid[i] == 0.0
                && ((x > 0 && solid[i - 1] > 0.0)
                    || (x + 1 < w && solid[i + 1] > 0.0)
                    || (y > 0 && solid[i - w] > 0.0)
                    || (y + 1 < h && solid[i + w] > 0.0))
            {
                out[i] = 0.5;
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pipeline::CanvasLayerOp;
    use crate::stroke_paint::BrushEffect;

    const PLAIN: CanvasFill = CanvasFill {
        opacity: 1.0,
        blend: LayerBlend::Normal,
        tolerance: 0.05,
        contiguous: true,
        sample_all: false,
    };
    const RED: [f32; 4] = [1.0, 0.0, 0.0, 1.0];

    fn pixel(p: &PaintingPipeline, x: u32, y: u32) -> [f32; 4] {
        let layer = p.layers.active_layer().unwrap();
        layer.surface.surface().get_pixel(x, y).unwrap()
    }
    /// A white picture with a black vertical wall that has no gap.
    fn walled() -> PaintingPipeline {
        let mut p = PaintingPipeline::new(64, 48);
        p.edit_pixels(|pixels, width, _| {
            for (i, p) in pixels.iter_mut().enumerate() {
                let wall = (30..34).contains(&(i as u32 % width));
                *p = if wall { [0.0, 0.0, 0.0, 1.0] } else { [1.0; 4] };
            }
        })
        .unwrap();
        p
    }

    #[test]
    fn a_fill_stops_at_edges_and_undoes_exactly() {
        let mut p = walled();
        let before = p.layers.document_composite_pixels();
        assert!(p.fill_at(5, 5, RED, &PLAIN).unwrap());
        assert_eq!(pixel(&p, 0, 47), RED);
        assert_eq!(pixel(&p, 60, 20), [1.0; 4]);
        assert_eq!(pixel(&p, 32, 20), [0.0, 0.0, 0.0, 1.0]);
        assert!(p.undo());
        assert_eq!(p.layers.document_composite_pixels(), before);
        let everywhere = CanvasFill {
            contiguous: false,
            ..PLAIN
        };
        assert!(p.fill_at(5, 5, RED, &everywhere).unwrap());
        assert_eq!(pixel(&p, 60, 20), RED);
    }

    #[test]
    fn a_fill_can_follow_the_whole_picture_and_respects_locks() {
        let mut p = walled();
        assert!(p.edit_layers(CanvasLayerOp::Add("ink".into())).unwrap());
        let all = CanvasFill {
            sample_all: true,
            ..PLAIN
        };
        assert!(p.fill_at(5, 5, RED, &all).unwrap());
        assert_eq!(pixel(&p, 5, 40), RED);
        assert_eq!(pixel(&p, 50, 40), [0.0; 4]);
        let id = p.layers.active_layer_id();
        p.edit_layers(CanvasLayerOp::AlphaLock(id, true)).unwrap();
        let whole = CanvasFill {
            contiguous: false,
            tolerance: 1.0,
            ..PLAIN
        };
        p.fill_at(5, 5, [0.0, 1.0, 0.0, 1.0], &whole).unwrap();
        assert_eq!(pixel(&p, 5, 40), [0.0, 1.0, 0.0, 1.0]);
        assert_eq!(pixel(&p, 50, 40), [0.0; 4]);
        p.edit_layers(CanvasLayerOp::Lock(id, true)).unwrap();
        assert!(p.fill_at(5, 5, RED, &whole).is_err());
    }

    #[test]
    fn gradients_run_between_their_ends() {
        let mut p = PaintingPipeline::new(101, 8);
        let colors = [[0.0, 0.0, 0.0, 1.0], [1.0, 1.0, 1.0, 1.0]];
        let (from, to) = (Vec2::new(0.5, 4.0), Vec2::new(100.5, 4.0));
        p.gradient(from, to, colors, false, &PLAIN).unwrap();
        assert_eq!(pixel(&p, 0, 4)[0], 0.0);
        assert!((pixel(&p, 100, 4)[0] - 1.0).abs() < 1e-5);
        let middle = pixel_filter::encode(pixel(&p, 50, 0)[0]);
        assert!((middle - 0.5).abs() < 0.01, "{middle}");
        // Fading to nothing keeps the first colour instead of darkening it.
        let fade = gradient_color([RED, [0.0, 0.0, 1.0, 0.0]], 0.5, 1.0);
        assert_eq!(fade, [1.0, 0.0, 0.0, 0.5]);
    }

    #[test]
    fn layer_changes_undo_in_order_with_strokes() {
        let mut p = PaintingPipeline::new(64, 64);
        let stroke = |p: &mut PaintingPipeline, x: f32| {
            p.begin_stroke(0, 1, 0);
            p.stroke_to(x, 30.0, 1.0);
            p.end_stroke();
        };
        p.set_color(RED);
        stroke(&mut p, 20.0);
        p.edit_layers(CanvasLayerOp::Add(String::new())).unwrap();
        let top = p.layers.active_layer_id();
        p.set_color([0.0, 0.0, 1.0, 1.0]);
        stroke(&mut p, 40.0);
        p.edit_layers(CanvasLayerOp::Blend(top, LayerBlend::Multiply))
            .unwrap();
        let picture = p.layers.document_composite_pixels();
        p.edit_layers(CanvasLayerOp::Duplicate(top)).unwrap();
        p.edit_layers(CanvasLayerOp::Remove(p.layers.active_layer_id()))
            .unwrap();
        p.edit_layers(CanvasLayerOp::MergeDown(top)).unwrap();
        assert_eq!(p.layers.len(), 1);
        assert_eq!(p.layers.document_composite_pixels(), picture);
        let steps = p.undo_count();
        for _ in 0..steps {
            assert!(p.undo());
        }
        assert!(
            p.layers
                .document_composite_pixels()
                .iter()
                .all(|p| *p == [0.0; 4])
        );
        for _ in 0..steps {
            assert!(p.redo());
        }
        assert_eq!(p.layers.document_composite_pixels(), picture);
        // Nothing changed, so nothing is recorded.
        assert!(
            !p.edit_layers(CanvasLayerOp::Reorder(p.layers.active_layer_id(), 0))
                .unwrap()
        );
        assert_eq!(p.undo_count(), steps);
    }

    #[test]
    fn mirrored_and_cloned_strokes_land_where_expected() {
        let mut p = PaintingPipeline::new(100, 100);
        p.set_color(RED);
        p.set_symmetry(true, false);
        p.begin_stroke(0, 1, 0);
        p.stroke_to(25.0, 50.0, 0.3);
        p.end_stroke();
        assert_eq!(pixel(&p, 25, 50), RED);
        assert_eq!(pixel(&p, 74, 50), RED);
        assert_eq!(pixel(&p, 50, 50), [0.0; 4]);
        p.set_symmetry(false, false);
        p.set_effect(BrushEffect::Clone, LayerBlend::Normal);
        p.begin_stroke(0, 2, 0);
        p.stroke_to(50.0, 20.0, 0.3);
        p.end_stroke();
        assert_eq!(pixel(&p, 50, 20), [0.0; 4], "nothing to copy yet");
        p.set_clone_source(Some(Vec2::new(25.0, 50.0)));
        p.begin_stroke(0, 3, 0);
        p.stroke_to(50.0, 20.0, 0.3);
        p.end_stroke();
        assert!(pixel(&p, 50, 20)[0] > 0.99);
    }
}
