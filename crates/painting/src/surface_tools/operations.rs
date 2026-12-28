//! Layer operations that use welded surface connectivity and chart borders.
use super::{PaintChannels, Sample, check_atlas, unit};
use crate::{
    BrushEffect, FillArea, LayerBlend, PixelFilter, SurfaceAtlas, SurfaceMask, SurfacePoint,
    pixel_filter, relief, surface_fill,
    uv_layers::{UvLayerOp, UvLayers, UvPaintTarget, uv_luminance},
};
use glam::{Mat3, Vec3};
use serde::{Deserialize, Serialize};

/// The same atlas serves a run of operations at one resolution.
pub struct SurfaceTools<'a> {
    pub atlas: &'a SurfaceAtlas,
    /// Transforms object-local distances to world distances.
    pub linear: Mat3,
}

/// Where a fill can go. A layer includes uncharted pixels. An object follows its charts.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum FillRegion {
    #[default]
    Layer,
    Object,
    Part {
        at: Sample,
    },
    Island {
        at: Sample,
    },
    FlatSide {
        at: Sample,
    },
    Similar {
        at: Sample,
        tolerance: f32,
        #[serde(default)]
        sample_all: bool,
    },
    Mask {
        mask: SurfaceMask,
    },
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum HeightEdit {
    /// Signed relief in world metres for white paint.
    FromColor {
        height: f32,
    },
    Scale {
        factor: f32,
    },
    /// Blur radius in texels.
    Smooth {
        radius: f32,
    },
    FromSculpt,
    Clear,
}

/// Constant settings shared by solid and gradient fills.
#[derive(Clone, Copy, Debug, Default)]
pub struct FillStyle {
    pub channels: PaintChannels,
    pub blend: LayerBlend,
}

impl FillStyle {
    /// Apply coverage to material, height and colour in one layer history entry.
    fn lay(
        self,
        layers: &mut UvLayers,
        linear: Mat3,
        coverage: Option<&[f32]>,
        color: impl Fn(usize) -> [f32; 4],
    ) -> Result<bool, String> {
        let meta = &layers.active().meta;
        let locked = meta.alpha_lock && meta.paint_target == UvPaintTarget::Color;
        let channels = self.channels.on_object(linear);
        channels.validate(BrushEffect::Paint, meta.paint_target)?;
        let style = channels.style(BrushEffect::Paint, self.blend, 1., locked);
        layers.fill(
            &style,
            |i| coverage.map_or(1., |c| c[i]) * color(i)[3],
            |pixels, _, _| pixel_filter::fill(pixels, coverage, self.blend, locked, &color),
        )
    }
}

/// Clear color, material and height, or restore a mask to fully visible.
pub fn clear(layers: &mut UvLayers) -> Result<bool, String> {
    let meta = &layers.active().meta;
    let on_mask = meta.paint_target == UvPaintTarget::Mask;
    let empty = if on_mask { [1.; 4] } else { [0.; 4] };
    let style = PaintChannels::default().style(
        BrushEffect::Erase,
        LayerBlend::Normal,
        1.,
        meta.alpha_lock && !on_mask,
    );
    layers.fill(&style, |_| 1., |pixels, _, _| pixels.fill(empty))
}

fn valid_colors(colors: &[[f32; 4]]) -> Result<(), String> {
    colors
        .iter()
        .flatten()
        .copied()
        .all(unit)
        .then_some(())
        .ok_or_else(|| "Supply straight linear RGBA in [0, 1]".into())
}

impl SurfaceTools<'_> {
    fn check(&self, layers: &UvLayers) -> Result<(), String> {
        check_atlas(layers, self.atlas, self.linear)?;
        layers.paintable()
    }

    fn mask(&self, mask: SurfaceMask) -> Result<Vec<f32>, String> {
        if !mask.size.is_finite()
            || mask.size <= 0.
            || ![mask.amount, mask.contrast, mask.breakup]
                .into_iter()
                .all(unit)
        {
            return Err("A surface mask needs a positive size in metres and amount, contrast and breakup in [0, 1]".into());
        }
        Ok(surface_fill::mask_coverage(self.atlas, self.linear, &mask))
    }

    /// Apply a generated mask even to a live, unbaked material layer.
    pub fn mask_surface(&self, layers: &mut UvLayers, mask: SurfaceMask) -> Result<bool, String> {
        check_atlas(layers, self.atlas, self.linear)?;
        let id = layers.active().meta.id;
        layers.edit(UvLayerOp::SetMask(id, self.mask(mask)?))
    }

    /// Fill solid colour and material, optionally through a shape mask.
    pub fn fill(
        &self,
        layers: &mut UvLayers,
        region: FillRegion,
        rgba: [f32; 4],
        style: FillStyle,
    ) -> Result<bool, String> {
        self.check(layers)?;
        valid_colors(&[rgba])?;
        let at = |sample: Sample| sample.point(self.atlas.mesh());
        let area = match region {
            FillRegion::Layer => return style.lay(layers, self.linear, None, |_| rgba),
            FillRegion::Mask { mask } => {
                return style.lay(layers, self.linear, Some(&self.mask(mask)?), |_| rgba);
            }
            FillRegion::Object => {
                let coverage = surface_fill::object_coverage(self.atlas);
                return style.lay(layers, self.linear, Some(&coverage), |_| rgba);
            }
            FillRegion::Island { at: p } => (FillArea::Island, at(p)?, false),
            FillRegion::FlatSide { at: p } => (FillArea::FlatSide, at(p)?, false),
            FillRegion::Part { at: p } => (FillArea::Part, at(p)?, false),
            FillRegion::Similar {
                at: p,
                tolerance,
                sample_all,
            } => (FillArea::Similar(tolerance), at(p)?, sample_all),
        };
        self.fill_at(layers, area.0, &area.1, area.2, rgba, style)
    }

    /// An editor that already knows the hit point can use it directly.
    pub fn fill_at(
        &self,
        layers: &mut UvLayers,
        area: FillArea,
        point: &SurfacePoint,
        sample_all: bool,
        rgba: [f32; 4],
        style: FillStyle,
    ) -> Result<bool, String> {
        self.check(layers)?;
        valid_colors(&[rgba])?;
        if matches!(area, FillArea::Similar(t) if !unit(t)) {
            return Err("Set fill tolerance in [0, 1]".into());
        }
        let on_mask = layers.active().meta.paint_target == UvPaintTarget::Mask;
        let look = match area {
            FillArea::Similar(_) if sample_all && !on_mask => layers.document().composite(),
            FillArea::Similar(_) => layers.active().working_pixels(),
            _ => Vec::new(),
        };
        let coverage = surface_fill::fill_coverage(self.atlas, self.linear, area, point, &look);
        style.lay(layers, self.linear, Some(&coverage), |_| rgba)
    }

    /// A linear or radial gradient through the object. Both endpoints and the
    /// object's origin are in world metres.
    pub fn gradient(
        &self,
        layers: &mut UvLayers,
        origin: Vec3,
        endpoints: [Vec3; 2],
        colors: [[f32; 4]; 2],
        radial: bool,
        style: FillStyle,
    ) -> Result<bool, String> {
        self.check(layers)?;
        valid_colors(&colors)?;
        let [from, to] = endpoints;
        let distance = from.distance(to);
        if !origin.is_finite() || !distance.is_finite() || distance <= 0. {
            return Err("Supply two distinct finite gradient points in world metres".into());
        }
        let mesh = self.atlas.mesh();
        let faces: Vec<u32> = (0..mesh.face_count() as u32).collect();
        let place = surface_fill::map_texels(self.atlas, &faces, |face, w| {
            let [a, b, c] = mesh.face_positions(face);
            let at = origin + self.linear * (a * w.x + b * w.y + c * w.z);
            crate::gradient_position(at, from, to, radial)
        });
        let coverage: Vec<f32> = place.iter().map(|t| f32::from(t.is_finite())).collect();
        style.lay(layers, self.linear, Some(&coverage), |i| {
            if coverage[i] == 0. {
                return [0.; 4];
            }
            crate::gradient_color(colors, place[i], 1.)
        })
    }

    /// Keep filters that spread pixels inside the charts, then repeat their
    /// borders for sampling at fractional UVs.
    pub fn filter(&self, layers: &mut UvLayers, filter: PixelFilter) -> Result<bool, String> {
        self.check(layers)?;
        filter.validate()?;
        let spreads = matches!(
            filter,
            PixelFilter::Blur { .. } | PixelFilter::Sharpen { .. } | PixelFilter::Noise { .. }
        );
        let within = spreads.then(|| surface_fill::chart_coverage(self.atlas));
        layers.edit_pixels(|pixels, w, h| {
            pixel_filter::apply(pixels, w, h, filter, within.as_deref());
            if spreads {
                surface_fill::refresh_gutters(self.atlas, pixels);
            }
        })
    }

    /// The optional sculpt bake must have one object-local height per texel.
    pub fn height(
        &self,
        layers: &mut UvLayers,
        edit: HeightEdit,
        sculpted: &[f32],
    ) -> Result<bool, String> {
        self.check(layers)?;
        if layers.active().meta.paint_target == UvPaintTarget::Mask {
            return Err("Choose the color target before editing height".into());
        }
        let scale = self.linear.determinant().abs().cbrt();
        match edit {
            HeightEdit::FromColor { height } if !relief::is_valid(&[height / scale]) => {
                return Err("Height lies outside the range of painted relief".into());
            }
            HeightEdit::Scale { factor } if !factor.is_finite() => {
                return Err("Choose a finite height scale".into());
            }
            HeightEdit::Smooth { radius } if !(0.0..=256.).contains(&radius) => {
                return Err("Choose a smoothing radius from 0 to 256 texels".into());
            }
            HeightEdit::FromSculpt
                if sculpted.len() != layers.active().pixels.len()
                    || !relief::is_valid(sculpted) =>
            {
                return Err(
                    "Supply one finite sculpted height per layer texel within the relief range"
                        .into(),
                );
            }
            _ => {}
        }
        layers.edit_height(|heights, layer| match edit {
            HeightEdit::FromColor { height } => {
                let most = height / scale;
                for (h, p) in heights.iter_mut().zip(&layer.pixels) {
                    *h = pixel_filter::encode(uv_luminance(*p)) * most;
                }
            }
            HeightEdit::Scale { factor } => heights.iter_mut().for_each(|h| *h *= factor),
            HeightEdit::Smooth { radius } => relief::smooth(self.atlas, heights, radius),
            HeightEdit::FromSculpt => heights.copy_from_slice(sculpted),
            HeightEdit::Clear => heights.fill(0.),
        })
    }
}
