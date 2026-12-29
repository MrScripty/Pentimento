//! Camera-independent painting on mesh triangles. Distances along the surface
//! are in world metres, regardless of the UV scale or the number of seams.
mod operations;
pub use operations::{FillRegion, FillStyle, HeightEdit, SurfaceTools, clear};

use crate::{
    BrushDynamics, BrushEffect, BrushPreset, ChangedBlock, HeightPaint, LayerBlend, MaterialPaint,
    SURFACE_BRUSH_UNIT, StrokePaint, StrokeStyle, SurfaceAtlas, SurfaceBrush, SurfaceDab,
    SurfaceMesh, SurfacePoint, SurfaceStroke, SurfaceTracker, TiledSurface, mirrored_dabs,
    uv_layers::{UvLayers, UvPaintTarget, uv_luminance},
};
use glam::{Mat3, Vec3};
use serde::{Deserialize, Serialize};

fn unit(v: f32) -> bool {
    (0.0..=1.).contains(&v)
}
fn full() -> f32 {
    1.
}

/// A point on a mesh triangle. The corner weights follow the mesh's index order.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[cfg_attr(feature = "schema", schemars(rename = "SurfaceSample"))]
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Sample {
    /// Zero-based triangle number.
    pub face: u32,
    /// Three non-negative weights summing to one.
    pub barycentric: [f32; 3],
    #[serde(default = "full")]
    pub pressure: f32,
}

impl Sample {
    pub fn point(self, mesh: &SurfaceMesh) -> Result<SurfacePoint, String> {
        let w = Vec3::from(self.barycentric);
        let sum = w.element_sum();
        if self.face as usize >= mesh.face_count() {
            return Err(format!(
                "Triangle {} is outside this mesh of {} faces",
                self.face,
                mesh.face_count()
            ));
        }
        if !unit(self.pressure)
            || !self.barycentric.into_iter().all(unit)
            || (sum - 1.).abs() > 1.0e-5
        {
            return Err(
                "Supply pressure in [0, 1] and three non-negative triangle weights summing to one"
                    .into(),
            );
        }
        let face = self.face;
        let [a, b, c] = mesh.face_positions(face);
        let w = w / sum;
        let position = a * w.x + b * w.y + c * w.z;
        if !position.is_finite() || (b - a).cross(c - a).try_normalize().is_none() {
            return Err(format!("Triangle {face} has no paintable area"));
        }
        Ok(SurfacePoint {
            face,
            barycentric: w,
            position,
        })
    }
}

/// Channels deposited by the brush or fill. Surface tools take signed height in
/// world metres, converted once to local metres when recording the layer.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct PaintChannels {
    pub color: bool,
    pub roughness: Option<f32>,
    pub metallic: Option<f32>,
    pub height: Option<f32>,
    /// Bring existing relief to the chosen height instead of adding to it.
    pub level: bool,
}

impl Default for PaintChannels {
    fn default() -> Self {
        Self {
            color: true,
            roughness: None,
            metallic: None,
            height: None,
            level: false,
        }
    }
}

impl PaintChannels {
    pub fn on_object(mut self, linear: Mat3) -> Self {
        let scale = linear.determinant().abs().cbrt();
        self.height = self.height.map(|h| h / scale);
        self
    }

    pub fn material(self) -> MaterialPaint {
        MaterialPaint {
            roughness: self.roughness,
            metallic: self.metallic,
        }
    }
    pub fn relief(self) -> Option<HeightPaint> {
        self.height.map(|height| HeightPaint {
            height,
            level: self.level,
        })
    }

    pub(super) fn style(
        self,
        effect: BrushEffect,
        blend: LayerBlend,
        opacity: f32,
        alpha_lock: bool,
    ) -> StrokeStyle {
        StrokeStyle {
            color: self.color,
            material: self.material(),
            height: self.relief(),
            effect,
            blend,
            opacity,
            alpha_lock,
        }
    }

    pub(super) fn validate(self, effect: BrushEffect, target: UvPaintTarget) -> Result<(), String> {
        if !self.roughness.into_iter().chain(self.metallic).all(unit) {
            return Err("Roughness and metallic must be in [0, 1]".into());
        }
        if self.height.is_some_and(|v| !crate::relief::is_valid(&[v])) {
            return Err("Height lies outside the range of painted relief".into());
        }
        let material = !self.material().is_empty();
        if material && effect != BrushEffect::Paint {
            return Err("Use the Paint effect to set roughness and metalness".into());
        }
        if target == UvPaintTarget::Mask && (material || self.height.is_some() || !self.color) {
            return Err("A mask takes color only".into());
        }
        if self.level && self.height.is_none() {
            return Err("Supply a height to level the surface".into());
        }
        if !self.color && self.height.is_none() && !material && effect != BrushEffect::Erase {
            return Err("Enable at least one brush channel".into());
        }
        Ok(())
    }
}

/// Draw privately and publish just the changed blocks after the last dab.
/// Cancelling or failing in the middle leaves layer data and history alone.
pub(super) fn draw_stroke(
    layers: &mut UvLayers,
    style: StrokeStyle,
    rgba: [f32; 4],
    draw: impl FnOnce(&mut TiledSurface, &[f32], [f32; 4]) -> Result<Vec<ChangedBlock>, String>,
) -> Result<bool, String> {
    let meta = &layers.active().meta;
    let (id, target) = (meta.id, meta.paint_target);
    layers.admits(&style)?;
    let (width, height) = (layers.document().width, layers.document().height);
    let count = u64::from(width) * u64::from(height);
    crate::memory::room_for(count.saturating_mul(32)).map_err(|e| e.to_string())?;
    let rgba = if target == UvPaintTarget::Mask {
        let gray = uv_luminance(rgba);
        [gray, gray, gray, rgba[3]]
    } else {
        rgba
    };
    let mut work = TiledSurface::with_default_tile_size(width, height);
    layers.active().show_on(work.surface_mut());
    let relief = layers.active().height.as_deref().unwrap_or_default();
    let blocks = draw(&mut work, relief, rgba)?;
    layers.paint_blocks(id, target, work.surface().pixels(), &blocks, &style)
}

/// Lay one dab and its mirrored copies.
#[allow(clippy::too_many_arguments)]
pub fn stamp(
    brush: &mut SurfaceBrush,
    paint: &mut StrokePaint,
    surface: &mut TiledSurface,
    height: &[f32],
    atlas: &SurfaceAtlas,
    linear: Mat3,
    dab: &SurfaceDab,
    source: Option<SurfaceDab>,
    symmetry: [bool; 3],
    color: [f32; 4],
) {
    let color = dab.variation.color(color);
    let dabs = mirrored_dabs(atlas.mesh(), linear, dab, symmetry);
    let sources = source.map(|s| mirrored_dabs(atlas.mesh(), linear, &s, symmetry));
    for (copy, dab) in dabs.iter().enumerate() {
        let Some(dab) = dab else {
            continue;
        };
        let from = match &sources {
            Some(sources) => match &sources[copy] {
                Some(source) => brush.cover(atlas, linear, source).to_vec(),
                None => continue,
            },
            None => Vec::new(),
        };
        let texels = brush.cover(atlas, linear, dab);
        let flow = dab.variation.flow;
        paint.dab(surface, texels, color, flow, copy, &from);
        paint.dab_height(surface, height, texels, flow, copy, &from);
    }
}

/// One continuous path. Pressure interpolates the radius from `min_radius` to
/// `radius`. With pressure flow enabled it also scales the amount laid down.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[cfg_attr(feature = "schema", schemars(rename = "SurfaceStroke"))]
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Stroke {
    pub samples: Vec<Sample>,
    /// World metres at full pressure.
    pub radius: f32,
    /// World metres at zero pressure.
    pub min_radius: f32,
    /// Fraction of brush diameter between successive dabs.
    pub spacing: f32,
    pub hardness: f32,
    pub opacity: f32,
    pub rgba: [f32; 4],
    pub channels: PaintChannels,
    pub blend: LayerBlend,
    pub effect: BrushEffect,
    pub dynamics: BrushDynamics,
    /// Initial tip direction in world space.
    pub axis: [f32; 3],
    /// Reflect across object-local X, Y and Z planes.
    pub symmetry: [bool; 3],
    pub seed: u32,
    /// Where to pick up paint when cloning.
    pub source: Option<Sample>,
}

impl Default for Stroke {
    fn default() -> Self {
        Self {
            samples: Vec::new(),
            radius: 0.1,
            min_radius: 0.,
            spacing: 0.25,
            hardness: 0.75,
            opacity: 1.,
            rgba: [0., 0., 0., 1.],
            channels: PaintChannels::default(),
            blend: LayerBlend::Normal,
            effect: BrushEffect::Paint,
            dynamics: BrushDynamics::default(),
            axis: Vec3::X.to_array(),
            symmetry: [false; 3],
            seed: 0,
            source: None,
        }
    }
}

fn check_atlas(layers: &UvLayers, atlas: &SurfaceAtlas, linear: Mat3) -> Result<(), String> {
    if atlas.dimensions() != (layers.document().width, layers.document().height) {
        return Err("Use a surface atlas with the same dimensions as the layers".into());
    }
    let det = linear.determinant();
    if !linear.is_finite() || !det.is_finite() || det == 0. || !linear.inverse().is_finite() {
        return Err("Supply a finite, invertible object transform".into());
    }
    Ok(())
}

impl Stroke {
    fn preset(&self) -> Result<BrushPreset, String> {
        let diameter = 2. * self.radius / SURFACE_BRUSH_UNIT;
        if self.samples.is_empty()
            || !diameter.is_finite()
            || diameter <= 0.
            || !(0.0..=self.radius).contains(&self.min_radius)
            || !self.spacing.is_finite()
            || self.spacing <= 0.
        {
            return Err("Supply samples, a positive spacing and radius in metres, and min_radius from zero to radius".into());
        }
        if !self
            .rgba
            .into_iter()
            .chain([self.hardness, self.opacity])
            .all(unit)
        {
            return Err("Color, hardness and opacity must be in [0, 1]".into());
        }
        if self.source.is_some() != (self.effect == BrushEffect::Clone) {
            return Err(
                "Only a clone stroke takes a source triangle sample and it requires one".into(),
            );
        }
        let dynamics = BrushDynamics {
            angle: self.dynamics.angle.rem_euclid(360.),
            ..self.dynamics
        };
        if dynamics.sanitized() != dynamics {
            return Err("Brush dynamics outside their supported range".into());
        }
        Ok(BrushPreset {
            base_size: diameter,
            max_size: diameter,
            min_size: 2. * self.min_radius / SURFACE_BRUSH_UNIT,
            hardness: self.hardness,
            opacity: self.opacity,
            spacing: self.spacing.min(self.effect.widest_spacing()),
            dynamics,
            ..BrushPreset::default()
        })
    }

    /// Apply one undoable stroke. `linear` maps mesh-local distances to world
    /// distances. `keep_going` can cancel even between two widely spaced samples.
    pub fn apply(
        &self,
        layers: &mut UvLayers,
        atlas: &SurfaceAtlas,
        linear: Mat3,
        mut keep_going: impl FnMut() -> bool,
    ) -> Result<bool, String> {
        layers.paintable()?;
        check_atlas(layers, atlas, linear)?;
        let axis = Vec3::from(self.axis)
            .try_normalize()
            .ok_or("Choose a nonzero brush axis")?;
        let preset = self.preset()?;
        let meta = &layers.active().meta;
        let channels = self.channels.on_object(linear);
        channels.validate(self.effect, meta.paint_target)?;
        let style = channels.style(
            self.effect,
            self.blend,
            self.opacity,
            meta.alpha_lock && meta.paint_target == UvPaintTarget::Color,
        );
        let mesh = atlas.mesh();
        let mut path = SurfaceStroke::with_seed(axis, self.seed);
        let mut source = self
            .source
            .map(|s| s.point(mesh))
            .transpose()?
            .map(|p| SurfaceTracker::new(p, axis));
        let mut check = || {
            keep_going()
                .then_some(())
                .ok_or_else(|| String::from("Brush stroke cancelled"))
        };
        check()?;
        draw_stroke(layers, style, self.rgba, |work, height, rgba| {
            let mut paint = StrokePaint::default();
            let mut brush = SurfaceBrush::default();
            let (w, h) = atlas.dimensions();
            paint.begin(style, w, h);
            let mut put = |dab: SurfaceDab| {
                let from = source.as_mut().map(|s| s.follow(mesh, linear, &dab));
                stamp(
                    &mut brush,
                    &mut paint,
                    work,
                    height,
                    atlas,
                    linear,
                    &dab,
                    from,
                    self.symmetry,
                    rgba,
                );
            };
            for (i, sample) in self.samples.iter().enumerate() {
                check()?;
                let point = sample.point(mesh).map_err(|e| format!("Sample {i}. {e}"))?;
                path.try_extend(mesh, linear, &preset, point, sample.pressure, |dab| {
                    check()?;
                    put(dab);
                    Ok(())
                })?;
            }
            if let Some(dab) = path.settle(mesh, linear, &preset) {
                put(dab);
            }
            check()?;
            Ok(paint.finish())
        })
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    fn seam() -> (SurfaceAtlas, Stroke) {
        let mesh = SurfaceMesh::new(
            &[
                [-1., -1., 0.],
                [0., -1., 0.],
                [0., 1., 0.],
                [-1., 1., 0.],
                [0., -1., 0.],
                [1., -1., 0.],
                [1., 1., 0.],
                [0., 1., 0.],
            ],
            &[
                [0., 0.],
                [0.4, 0.],
                [0.4, 1.],
                [0., 1.],
                [0.6, 0.],
                [1., 0.],
                [1., 1.],
                [0.6, 1.],
            ],
            [0, 1, 2, 0, 2, 3, 4, 5, 6, 4, 6, 7].into_iter(),
        )
        .unwrap();
        let atlas = SurfaceAtlas::new(mesh.into(), 100, 100).unwrap();
        let stroke = Stroke {
            samples: vec![
                Sample {
                    face: 1,
                    barycentric: [0.5, 0.2, 0.3],
                    pressure: 1.,
                },
                Sample {
                    face: 2,
                    barycentric: [0.2, 0.3, 0.5],
                    pressure: 1.,
                },
            ],
            radius: 0.12,
            spacing: 0.1,
            hardness: 1.,
            rgba: [1., 0., 0., 1.],
            ..Default::default()
        };
        (atlas, stroke)
    }

    #[test]
    fn traverses_a_seam_in_one_undoable_step() {
        let (atlas, mut stroke) = seam();
        let mut layers = UvLayers::new(100, 100).unwrap();
        stroke.channels.height = Some(0.02);
        stroke.channels.roughness = Some(0.25);
        let linear = Mat3::from_diagonal(Vec3::splat(2.));
        assert!(stroke.apply(&mut layers, &atlas, linear, || true).unwrap());
        assert_eq!(layers.undo_count(), 1);
        let layer = layers.active();
        for x in (8..40).chain(60..90) {
            let i = 5000 + x;
            assert_eq!(layer.pixels[i], stroke.rgba, "x = {x}");
            assert_eq!(layer.height.as_ref().unwrap()[i], 0.01);
            assert_eq!(layer.material.as_ref().unwrap()[i][0], 0.25);
        }
        assert_eq!(layer.pixels[5050], [0.; 4]);
        assert!(layers.exchange(false));
        assert!(layers.active().height.is_none());
        assert!(layers.active().material.is_none());
        assert!(layers.active().pixels.iter().all(|p| *p == [0.; 4]));
        assert!(layers.exchange(true));
        assert_eq!(layers.active().height.as_ref().unwrap()[5039], 0.01);
    }

    #[test]
    fn invalid_sample_or_cancellation_during_interpolation_does_not_commit_any_dabs() {
        let (atlas, mut stroke) = seam();
        let mut layers = UvLayers::new(100, 100).unwrap();
        let mut polls = 0;
        let err = stroke
            .apply(&mut layers, &atlas, Mat3::IDENTITY, || {
                polls += 1;
                polls < 45
            })
            .unwrap_err();
        assert_eq!(polls, 45);
        assert!(err.contains("cancelled"));
        stroke.samples[1].barycentric = [0.5; 3];
        assert!(
            stroke
                .apply(&mut layers, &atlas, Mat3::IDENTITY, || true)
                .unwrap_err()
                .contains("Sample 1")
        );
        stroke.samples[1].face = u32::MAX;
        assert!(
            stroke
                .apply(&mut layers, &atlas, Mat3::IDENTITY, || true)
                .is_err()
        );
        assert_eq!(layers.undo_count(), 0);
        assert!(layers.active().pixels.iter().all(|p| *p == [0.; 4]));
    }

    #[test]
    fn textured_strokes_are_reproducible_and_support_a_tap() {
        let (atlas, mut stroke) = seam();
        stroke.dynamics = BrushDynamics {
            tip: crate::BrushTip::Chalk,
            scatter: 0.5,
            color_jitter: 0.5,
            follow_path: true,
            ..Default::default()
        };
        let draw = |stroke: &Stroke| {
            let mut layers = UvLayers::new(100, 100).unwrap();
            assert!(
                stroke
                    .apply(&mut layers, &atlas, Mat3::IDENTITY, || true)
                    .unwrap()
            );
            layers.active().pixels.to_vec()
        };
        let first = draw(&stroke);
        assert_eq!(draw(&stroke), first);
        stroke.seed = 7321;
        assert_ne!(draw(&stroke), first);
        stroke.samples.truncate(1);
        assert!(draw(&stroke).iter().any(|p| p[3] > 0.));
    }
}
