//! Texture-space strokes independent of a camera, selection or pointer device.
//! The ray-projected brush and this brush share compositing and layer history.
use crate::blend::LayerBlend;
use crate::stroke_paint::{BrushEffect, BrushTexel, StrokePaint, StrokeStyle};
use crate::surface_tools::PaintChannels;
use crate::tiles::{TiledSurface, calculate_hardness_falloff};
use crate::uv_layers::{UvLayers, UvPaintTarget};
use glam::Vec2;
use serde::{Deserialize, Serialize};

/// A brush sample in normalized texture coordinates, bottom left at (0, 0).
/// Pressure scales the amount deposited, not the radius.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[cfg_attr(feature = "schema", schemars(rename = "UvSample"))]
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Sample {
    pub uv: [f32; 2],
    #[serde(default = "full")]
    pub pressure: f32,
}

fn full() -> f32 {
    1.
}

/// Radius is in texels. Height is a signed length in object-local metres.
/// Color is straight linear RGBA. The layer stores premultiplied pixels.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[cfg_attr(feature = "schema", schemars(rename = "UvStroke"))]
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Stroke {
    pub samples: Vec<Sample>,
    pub radius: f32,
    pub hardness: f32,
    pub opacity: f32,
    pub flow: f32,
    pub rgba: [f32; 4],
    pub color: bool,
    pub blend: LayerBlend,
    pub effect: BrushEffect,
    /// Source corresponding to the first brush sample when cloning.
    pub source: Option<[f32; 2]>,
    pub roughness: Option<f32>,
    pub metallic: Option<f32>,
    pub height: Option<f32>,
    pub level: bool,
}

impl Default for Stroke {
    fn default() -> Self {
        Self {
            samples: vec![],
            radius: 8.,
            hardness: 0.75,
            opacity: 1.,
            flow: 1.,
            rgba: [0., 0., 0., 1.],
            color: true,
            blend: LayerBlend::Normal,
            effect: BrushEffect::Paint,
            source: None,
            roughness: None,
            metallic: None,
            height: None,
            level: false,
        }
    }
}

fn unit(v: f32) -> bool {
    (0.0..=1.0).contains(&v)
}

impl Stroke {
    fn validate(&self, target: UvPaintTarget) -> Result<(), String> {
        if self.samples.is_empty() || !self.radius.is_finite() || self.radius <= 0. {
            return Err("Supply brush samples and a positive radius in texels".into());
        }
        if !self
            .samples
            .iter()
            .all(|s| unit(s.pressure) && s.uv.into_iter().all(unit))
            || !self
                .rgba
                .into_iter()
                .chain([self.opacity, self.flow, self.hardness])
                .chain(self.metallic)
                .chain(self.roughness)
                .all(unit)
        {
            return Err("UVs, pressure, color, opacity, flow, hardness, metalness and roughness must be in [0, 1]".into());
        }
        if self.source.is_some() != (self.effect == BrushEffect::Clone)
            || self.source.is_some_and(|uv| !uv.into_iter().all(unit))
        {
            return Err(
                "Only a clone stroke takes a source UV and it requires one in [0, 1]".into(),
            );
        }
        self.channels().validate(self.effect, target)
    }

    fn channels(&self) -> PaintChannels {
        PaintChannels {
            color: self.color,
            roughness: self.roughness,
            metallic: self.metallic,
            height: self.height,
            level: self.level,
        }
    }

    fn style(&self, alpha_lock: bool) -> StrokeStyle {
        self.channels()
            .style(self.effect, self.blend, self.opacity, alpha_lock)
    }

    /// Paint a canvas layer with the same spacing, blending, pressure and
    /// cancellation behavior as a UV stroke. The caller owns layer history.
    pub fn apply_canvas(
        &self,
        layer: &mut crate::layer::Layer,
        keep_going: impl FnMut() -> bool,
    ) -> Result<bool, String> {
        self.validate(UvPaintTarget::Color)?;
        if layer.locked || !layer.visible {
            return Err("Select an unlocked, visible canvas layer".into());
        }
        if self.height.is_some() || self.roughness.is_some() || self.metallic.is_some() {
            return Err(
                "Canvas strokes take color only. Use a UV layer for material channels.".into(),
            );
        }
        let source = layer.surface.surface();
        let style = self.style(layer.alpha_lock);
        let bytes = source.pixel_count() as u64 * 48;
        crate::memory::room_for(bytes).map_err(|e| e.to_string())?;
        let mut work = TiledSurface::with_default_tile_size(source.width, source.height);
        work.surface_mut().show(source.snapshot());
        let blocks = self.draw(&mut work, &[], style, self.rgba, keep_going)?;
        if blocks.is_empty() {
            return Ok(false);
        }
        layer
            .surface
            .surface_mut()
            .show(work.surface_mut().as_plane());
        for block in blocks {
            layer
                .surface
                .mark_region_dirty(block.x, block.y, block.width, block.height);
        }
        Ok(true)
    }

    /// Apply an entire polyline as one undo step. A cancelled or invalid stroke
    /// leaves the layer, its history and the document selection unchanged.
    pub fn apply(
        &self,
        layers: &mut UvLayers,
        keep_going: impl FnMut() -> bool,
    ) -> Result<bool, String> {
        layers.paintable()?;
        let meta = &layers.active().meta;
        self.validate(meta.paint_target)?;
        let style = self.style(meta.alpha_lock && meta.paint_target == UvPaintTarget::Color);
        crate::surface_tools::draw_stroke(layers, style, self.rgba, |work, relief, rgba| {
            self.draw(work, relief, style, rgba, keep_going)
        })
    }

    fn draw(
        &self,
        work: &mut TiledSurface,
        relief: &[f32],
        style: StrokeStyle,
        rgba: [f32; 4],
        mut keep_going: impl FnMut() -> bool,
    ) -> Result<Vec<crate::stroke_paint::ChangedBlock>, String> {
        let (width, height) = (work.surface().width, work.surface().height);
        let size = Vec2::new(width as f32, height as f32);
        let position = |uv: [f32; 2]| Vec2::new(uv[0], 1. - uv[1]) * size;
        let first = self.samples[0];
        let offset = self.source.map(|uv| position(uv) - position(first.uv));
        let mut stroke = StrokePaint::default();
        stroke.begin(style, width, height);
        let mut texels = Vec::new();
        let mut sources = Vec::new();
        let spacing = (self.radius * self.effect.widest_spacing().min(0.25)).max(0.25);
        let mut last = first;
        for sample in &self.samples {
            let a = position(last.uv);
            let b = position(sample.uv);
            let steps = (a.distance(b) / spacing).ceil().max(1.) as usize;
            for i in 1..=steps {
                if !keep_going() {
                    return Err("Stroke cancelled".into());
                }
                let t = i as f32 / steps as f32;
                let center = a.lerp(b, t);
                let flow = self.flow * (last.pressure + (sample.pressure - last.pressure) * t);
                if flow <= 0. {
                    continue;
                }
                self.cover(center, size, &mut texels)?;
                if let Some(offset) = offset {
                    self.cover(center + offset, size, &mut sources)?;
                }
                stroke.dab(work, &texels, rgba, flow, 0, &sources);
                stroke.dab_height(work, relief, &texels, flow, 0, &sources);
            }
            last = *sample;
        }
        if !keep_going() {
            return Err("Stroke cancelled".into());
        }
        Ok(stroke.finish())
    }

    fn cover(&self, center: Vec2, size: Vec2, out: &mut Vec<BrushTexel>) -> Result<(), String> {
        out.clear();
        let clip = |v: Vec2| v.clamp(Vec2::ZERO, size).as_uvec2();
        let lo = clip((center - self.radius).floor());
        let hi = clip((center + self.radius).ceil());
        let count = (hi.x - lo.x) as usize * (hi.y - lo.y) as usize;
        out.try_reserve(count)
            .map_err(|e| format!("Cannot allocate the brush footprint: {e}"))?;
        for y in lo.y..hi.y {
            for x in lo.x..hi.x {
                let position = (Vec2::new(x as f32, y as f32) + 0.5 - center) / self.radius;
                let coverage = calculate_hardness_falloff(position.length(), self.hardness);
                if coverage > 0. {
                    out.push(BrushTexel {
                        index: y * size.x as u32 + x,
                        position,
                        coverage,
                    });
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::uv_layers::UvLayerOp;
    fn sweep() -> Stroke {
        Stroke {
            samples: vec![
                Sample {
                    uv: [0.15, 0.75],
                    pressure: 1.,
                },
                Sample {
                    uv: [0.85, 0.75],
                    pressure: 1.,
                },
            ],
            radius: 2.,
            rgba: [1., 0., 0., 1.],
            roughness: Some(0.3),
            height: Some(0.01),
            ..Stroke::default()
        }
    }
    #[test]
    fn cancelled_canvas_strokes_keep_snapshots_shared_until_a_successful_write() {
        use crate::layer::LayerStack;
        use crate::pipeline::{CanvasLayerOp, PaintingPipeline};
        let mut layers = LayerStack::new(32, 32);
        let stroke = Stroke {
            height: None,
            roughness: None,
            ..sweep()
        };
        stroke
            .apply_canvas(layers.active_layer_mut().unwrap(), || true)
            .unwrap();
        let saved = layers.document();
        let mut pipe =
            PaintingPipeline::from_layers(saved.clone().restore().unwrap()).without_history();
        pipe.edit_layers(CanvasLayerOp::Duplicate(0)).unwrap();
        let green = Stroke {
            rgba: [0., 1., 0., 1.],
            ..stroke
        };
        let mut remaining = 3;
        assert!(
            green
                .apply_canvas(pipe.layers.active_layer_mut().unwrap(), || {
                    remaining -= 1;
                    remaining > 0
                })
                .is_err()
        );
        assert!(
            pipe.layers
                .document()
                .layers
                .iter()
                .all(|l| l.pixels.shares(&saved.layers[0].pixels))
        );
        assert!(
            green
                .apply_canvas(pipe.layers.active_layer_mut().unwrap(), || true)
                .unwrap()
        );
        let result = pipe.layers.document();
        assert!(result.layers[0].pixels.shares(&saved.layers[0].pixels));
        assert!(!result.layers[1].pixels.shares(&saved.layers[0].pixels));
        assert_eq!(saved.pixel(16, 8, None), Some([1., 0., 0., 1.]));
        assert_eq!(result.pixel(16, 8, None), Some([0., 1., 0., 1.]));
        assert_eq!(result.pixel(16, 8, Some(0)), saved.pixel(16, 8, None));
        assert_eq!(result.pixel(16, 32, None), None);
        assert!(!pipe.can_undo());
    }

    #[test]
    fn cancellation_is_atomic_and_a_line_is_one_edit() {
        let mut layers = UvLayers::new(32, 32).unwrap();
        let before = layers.document().clone();
        let mut calls = 0;
        assert!(
            sweep()
                .apply(&mut layers, || {
                    calls += 1;
                    calls < 9
                })
                .is_err()
        );
        assert_eq!(*layers.document(), before);
        assert!(sweep().apply(&mut layers, || true).unwrap());
        let at = 8 * 32 + 16;
        let layer = layers.active();
        assert_eq!(layer.pixels[at], [1., 0., 0., 1.]);
        assert_eq!(layer.material.as_ref().unwrap()[at], [0.3, 1., 0., 0.]);
        assert_eq!(layer.height.as_ref().unwrap()[at], 0.01);
        assert_eq!(layer.pixels[24 * 32 + 16], [0.; 4]);
        assert!(layers.exchange(false));
        assert_eq!(layers.document().layers, before.layers);
    }

    #[test]
    fn masks_accept_a_grayscale_stroke_and_protect_other_channels() {
        let mut layers = UvLayers::new(32, 32).unwrap();
        layers.edit(UvLayerOp::AddMask(0)).unwrap();
        layers
            .edit(UvLayerOp::PaintTarget(0, UvPaintTarget::Mask))
            .unwrap();
        assert!(sweep().apply(&mut layers, || true).is_err());
        let stroke = Stroke {
            height: None,
            roughness: None,
            rgba: [0., 0., 0., 1.],
            ..sweep()
        };
        assert!(stroke.apply(&mut layers, || true).unwrap());
        assert_eq!(layers.active().mask.as_ref().unwrap()[8 * 32 + 16], 0.);
        assert_eq!(layers.active().pixels[8 * 32 + 16], [0.; 4]);
    }
}
