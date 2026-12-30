//! The viewport uses the same encoders as native and headless renders.
use exr::prelude::f16;
use pentimento_renderer::ColorSpace;
pub(crate) use pentimento_renderer::encoding::png_file;

pub(crate) fn exr_file(pixels: &[[f16; 4]], width: u32, height: u32) -> Result<Vec<u8>, String> {
    pentimento_renderer::encoding::exr_file(ColorSpace::Rec709, pixels, width, height)
}
