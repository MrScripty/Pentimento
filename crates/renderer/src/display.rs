//! Display transforms apply to an independent copy of the beauty.
use crate::{DisplayLut, Frame, FrameLightmap, LightMix, RenderReport, encoding};

fn png(
    report: &RenderReport,
    pixels: impl ExactSizeIterator<Item = [f32; 4]>,
    view: &DisplayLut,
    exposure_stops: f32,
) -> Result<Vec<u8>, String> {
    let mut rgba = Vec::with_capacity(pixels.len() * 4);
    for pixel in pixels {
        rgba.extend(view.rgba8(pixel, report.output_space, exposure_stops)?);
    }
    let [width, height] = report.size;
    encoding::png_file(&rgba, width, height)
}

impl Frame {
    /// Preview a scene-linear frame using a caller-supplied ACEScg to sRGB display view.
    pub fn display_png(&self, view: &DisplayLut, exposure_stops: f32) -> Result<Vec<u8>, String> {
        png(&self.report, self.pixels(), view, exposure_stops)
    }
}

impl FrameLightmap {
    /// Preview a light mix without changing the retained contributions.
    pub fn display_png(
        &self,
        mix: &LightMix,
        view: &DisplayLut,
        exposure_stops: f32,
    ) -> Result<Vec<u8>, String> {
        png(
            &self.report,
            self.pixels(mix)?.into_iter(),
            view,
            exposure_stops,
        )
    }
}
