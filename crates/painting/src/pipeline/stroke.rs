//! Stroke handling for the painting pipeline

use glam::{Vec2, Vec3};
use tracing::debug;

use crate::brush::DabOutput;
use crate::log::{DabParams, StrokeConfig, StrokeRecorder};
use crate::stroke_paint::{BrushEffect, BrushTexel, StrokeStyle};
use crate::tip::{DabShape, grain};
use crate::types::{BlendMode, Quantization, SpaceKind};
use crate::validation::to_size_field;

use super::PaintingPipeline;

/// Texels in a dab above which rows are shared between threads.
const PARALLEL_TEXELS: f32 = 40_000.0;

impl PaintingPipeline {
    /// Begin a stroke
    ///
    /// - `space_id`: The canvas plane ID this stroke targets
    /// - `stroke_id`: Unique stroke identifier
    /// - `tool_id`: Brush preset ID (for libmypaint compatibility)
    pub fn begin_stroke(&mut self, space_id: u32, stroke_id: u64, _tool_id: u32) {
        // Reset brush engine state
        self.brush.begin_stroke();
        self.effect = match self.blend_mode {
            BlendMode::Erase => BrushEffect::Erase,
            BlendMode::Normal => self.style.effect,
        };
        self.brush.widest_spacing = self.effect.widest_spacing();
        self.stroke_start = None;

        // Store current stroke info
        self.current_stroke_id = Some(stroke_id);
        self.current_space_id = Some(space_id);
        self.current_layer_id = Some(self.layers.active_layer_id());

        // Recorder will be initialized on first dab (we need initial position)
        self.recorder = None;

        let style = StrokeStyle {
            effect: self.effect,
            opacity: self.brush.preset().opacity,
            alpha_lock: self.layers.active_layer().is_some_and(|l| l.alpha_lock),
            blend: self.style.blend,
            ..Default::default()
        };
        self.paint.begin(style, self.width(), self.height());
    }

    /// Continue a stroke with new input
    ///
    /// x, y are in surface pixel coordinates (0 to width/height)
    pub fn stroke_to(&mut self, x: f32, y: f32, pressure: f32) {
        if self.current_stroke_id.is_none() || !x.is_finite() || !y.is_finite() {
            debug!("stroke_to: no active stroke, ignoring");
            return;
        }
        self.stroke_start.get_or_insert(Vec2::new(x, y));
        // Generate dabs from brush engine
        for dab in self.brush.stroke_to(x, y, pressure) {
            self.apply_dab(&dab);
            self.record_dab(&dab, pressure);
        }
    }

    /// Apply a dab, with its mirrored copies, to the active layer's surface
    fn apply_dab(&mut self, dab: &DabOutput) {
        let color = dab.variation.color(self.color);
        let size = Vec2::new(self.width() as f32, self.height() as f32);
        let center = Vec2::new(dab.x, dab.y);
        let source = self
            .clone_source
            .filter(|_| self.effect == BrushEffect::Clone)
            .zip(self.stroke_start)
            .map(|(source, start)| center + source - start);
        if self.effect == BrushEffect::Clone && source.is_none() {
            return;
        }
        let Some(layer) = self
            .current_layer_id
            .and_then(|id| self.layers.layer_mut_for_paint(id))
        else {
            return;
        };
        if layer.locked {
            return;
        }
        let dynamics = &self.brush.preset().dynamics;
        let texture = (dynamics.grain, dynamics.grain_scale);
        let mut copy = 0;
        for my in [false, true] {
            for mx in [false, true] {
                if (mx && !self.symmetry[0]) || (my && !self.symmetry[1]) {
                    continue;
                }
                let sign = Vec2::new(if mx { -1.0 } else { 1.0 }, if my { -1.0 } else { 1.0 });
                let place = |p: Vec2| (p - size * 0.5) * sign + size * 0.5;
                canvas_texels(
                    size.as_uvec2().into(),
                    place(center),
                    dab.size * 0.5,
                    &dab.shape,
                    sign,
                    texture,
                    &mut self.texels,
                );
                if let Some(source) = source {
                    canvas_texels(
                        size.as_uvec2().into(),
                        place(source),
                        dab.size * 0.5,
                        &DabShape::round(1.0),
                        sign,
                        (0.0, 1.0),
                        &mut self.source_texels,
                    );
                }
                self.paint.dab(
                    &mut layer.surface,
                    &self.texels,
                    color,
                    dab.variation.flow,
                    copy,
                    &self.source_texels,
                );
                copy += 1;
            }
        }
    }

    /// Record a dab to the stroke recorder
    fn record_dab(&mut self, dab: &DabOutput, pressure: f32) {
        // The recorder starts with the first dab, whose position it needs.
        if self.recorder.is_none() {
            let mut recorder = StrokeRecorder::new();
            let config = StrokeConfig {
                space_kind: SpaceKind::CanvasPlane,
                space_id: self.current_space_id.unwrap_or(0),
                stroke_id: self.current_stroke_id.unwrap_or(0),
                timestamp_ms: web_time::SystemTime::now()
                    .duration_since(web_time::UNIX_EPOCH)
                    .map(|d| d.as_millis() as u64)
                    .unwrap_or(0),
                tool_id: self.brush.preset().id,
                blend_mode: self.blend_mode,
                color: self.color,
                flags: 0,
                face_id: 0,
                ptex_tile: 0,
                pressure_quant: Quantization::U8,
                speed_quant: Quantization::U8,
            };
            if recorder.start(config, dab.x, dab.y).is_ok() {
                self.recorder = Some(recorder);
            }
        }
        if let Some(ref mut recorder) = self.recorder {
            let turn = dab.shape.angle.rem_euclid(std::f32::consts::TAU) / std::f32::consts::TAU;
            let params = DabParams {
                size: to_size_field(dab.size),
                pressure: (pressure.clamp(0.0, 1.0) * 65535.0) as u16,
                speed: 0, // TODO: Calculate from input
                hardness: (dab.hardness * 255.0) as u8,
                opacity: (dab.opacity * 255.0) as u8,
                angle: (turn * 256.0) as u8,
                aspect_ratio: (dab.shape.roundness * 255.0) as u8,
            };

            let _ = recorder.add_dab(dab.x, dab.y, params);
        }
    }

    /// End the current stroke
    pub fn end_stroke(&mut self) {
        if let Some(dab) = self.brush.settle() {
            self.apply_dab(&dab);
            self.record_dab(&dab, 1.0);
        }
        if let Some(mut recorder) = self.recorder.take() {
            if let Ok(packets) = recorder.finish() {
                for packet in packets {
                    self.log.append(packet);
                }
            }
        }
        let mut blocks = self.paint.finish();
        for block in &mut blocks {
            // Only material needs it, which canvases do not have.
            block.coverage = Vec::new();
        }
        if let Some(layer) = self.current_layer_id {
            self.record_pixels(layer, blocks);
        }
        self.reset_stroke();
    }

    fn reset_stroke(&mut self) {
        self.brush.end_stroke();
        self.stroke_start = None;
        self.current_stroke_id = None;
        self.current_space_id = None;
        self.current_layer_id = None;
    }

    /// Cancel the current stroke
    ///
    /// Restore captured pixels without saving a completion packet or undo entry.
    /// Existing undo entries remain available.
    pub fn cancel_stroke(&mut self) {
        if let Some(mut recorder) = self.recorder.take() {
            let _ = recorder.abort("Cancelled".to_string());
        }
        if let Some(layer) = self
            .current_layer_id
            .and_then(|id| self.layers.layer_mut_for_paint(id))
        {
            self.paint.cancel(&mut layer.surface);
        } else {
            self.paint.finish();
        }
        self.reset_stroke();
    }

    /// Check if a stroke is currently in progress
    pub fn is_stroking(&self) -> bool {
        self.current_stroke_id.is_some()
    }
}

/// Canvas texels under a dab. `sign` mirrors the tip; `texture` is the strength
/// and size of the canvas grain.
fn canvas_texels(
    (width, height): (u32, u32),
    center: Vec2,
    radius: f32,
    shape: &DabShape,
    sign: Vec2,
    texture: (f32, f32),
    out: &mut Vec<BrushTexel>,
) {
    out.clear();
    if !(radius > 0.0) || !center.is_finite() {
        return;
    }
    // Half a pixel more on each side holds the antialiased rim.
    let extent = Vec2::splat(radius * shape.reach() + 0.5);
    let limit = Vec2::new(width as f32, height as f32);
    let low = (center - extent)
        .floor()
        .clamp(Vec2::ZERO, limit)
        .as_uvec2();
    let high = (center + extent).ceil().clamp(Vec2::ZERO, limit).as_uvec2();
    if low.x >= high.x || low.y >= high.y {
        return;
    }
    let edge = 1.0 / radius;
    let rows = |from: u32, to: u32, out: &mut Vec<BrushTexel>| {
        for y in from..to {
            for x in low.x..high.x {
                let at = Vec2::new(x as f32 + 0.5, y as f32 + 0.5);
                let position = (at - center) * edge * sign;
                let mut coverage = shape.coverage(position, position.length(), edge);
                if coverage > 0.0 {
                    if texture.0 > 0.0 {
                        coverage *=
                            grain((at / texture.1).extend(0.5) + Vec3::splat(3.0), texture.0);
                    }
                    out.push(BrushTexel {
                        index: y * width + x,
                        coverage,
                        position,
                    });
                }
            }
        }
    };
    let area = (high - low).as_vec2();
    if cfg!(target_arch = "wasm32") || area.x * area.y < PARALLEL_TEXELS {
        rows(low.y, high.y, out);
        return;
    }
    let threads = std::thread::available_parallelism()
        .map_or(1, |n| n.get())
        .min(8) as u32;
    let share = (high.y - low.y).div_ceil(threads).max(1);
    let rows = &rows;
    let parts: Vec<Vec<BrushTexel>> = std::thread::scope(|scope| {
        let workers: Vec<_> = (low.y..high.y)
            .step_by(share as usize)
            .map(|from| {
                scope.spawn(move || {
                    let mut part = Vec::new();
                    rows(from, (from + share).min(high.y), &mut part);
                    part
                })
            })
            .collect();
        workers
            .into_iter()
            .map(|w| w.join().expect("brush rasterizer panicked"))
            .collect()
    });
    for part in parts {
        out.extend(part);
    }
}
