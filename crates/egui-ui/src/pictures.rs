//! Pictures and brush samples on the graphics card. Each is sent once and freed soon
//! after nothing shows it any more.
use crate::egui::{self, Color32, ColorImage, TextureHandle, TextureId, TextureOptions};
use pentimento_frontend_core::pictures::Picture;
use std::{collections::HashMap, sync::Arc};

/// Passes after which a texture that was not shown is freed.
const KEPT: u64 = 120;

struct Kept {
    /// Holds the pixels, so that their address stays theirs.
    _pixels: Arc<[u8]>,
    texture: TextureHandle,
    shown: u64,
}
#[derive(Default)]
pub(crate) struct Pictures {
    kept: HashMap<usize, Kept>,
    pass: u64,
}

impl Pictures {
    fn texture(
        &mut self,
        ctx: &egui::Context,
        pixels: &Arc<[u8]>,
        image: impl FnOnce() -> ColorImage,
    ) -> TextureId {
        let address = Arc::as_ptr(pixels).cast::<u8>() as usize;
        let kept = self.kept.entry(address).or_insert_with(|| Kept {
            _pixels: pixels.clone(),
            texture: ctx.load_texture("picture", image(), TextureOptions::LINEAR),
            shown: 0,
        });
        kept.shown = self.pass;
        kept.texture.id()
    }
    pub(crate) fn picture(&mut self, ctx: &egui::Context, picture: &Picture) -> TextureId {
        let size = picture.size.map(|n| n as usize);
        let image = || ColorImage::from_rgba_unmultiplied(size, &picture.rgba);
        self.texture(ctx, &picture.rgba, image)
    }
    /// A sample stroke, white where the brush covers.
    pub(crate) fn sample(
        &mut self,
        ctx: &egui::Context,
        size: [u32; 2],
        coverage: &Arc<[u8]>,
    ) -> TextureId {
        let pixels = || coverage.iter().map(|c| Color32::from_white_alpha(*c));
        let image = || ColorImage::new(size.map(|n| n as usize), pixels().collect());
        self.texture(ctx, coverage, image)
    }
    /// Counts a frame and frees what has not been shown for a while.
    pub(crate) fn next_pass(&mut self) {
        self.pass += 1;
        if self.pass.is_multiple_of(KEPT) {
            let pass = self.pass;
            self.kept.retain(|_, kept| pass - kept.shown < KEPT);
        }
    }
    #[cfg(test)]
    pub(crate) fn count(&self) -> usize {
        self.kept.len()
    }
}

/// Draws a whole texture into an area.
pub(crate) fn draw(painter: &egui::Painter, texture: TextureId, area: egui::Rect, tint: Color32) {
    let whole = egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0));
    painter.image(texture, area, whole, tint);
}
