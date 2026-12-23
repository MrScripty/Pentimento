//! Bounded local DirectUV pixel transactions. No geometry writes or replay packets.
use std::collections::VecDeque;

pub(crate) const MAX_HISTORY_BYTES: usize = painting::uv_layers::UV_HISTORY_BYTES;

struct UvPatch {
    region: (u32, u32, u32, u32),
    before: Vec<[f32; 4]>,
    after: Vec<[f32; 4]>,
}
/// One stroke, holding only the atlas tiles it changed.
pub(crate) struct UvEntry {
    pub mesh_id: u32,
    pub before_bound: bool,
    pub after_bound: bool,
    dimensions: (u32, u32),
    patches: Vec<UvPatch>,
}
impl UvEntry {
    /// Keep what a stroke changed. `blocks` hold the texels from before it.
    pub fn capture(
        mesh_id: u32,
        dimensions: (u32, u32),
        blocks: Vec<painting::ChangedBlock>,
        after: &[[f32; 4]],
        before_bound: bool,
    ) -> Self {
        let patches = blocks
            .into_iter()
            .filter_map(|b| {
                let region = (b.x, b.y, b.width, b.height);
                let after = read(after, dimensions.0, region);
                (!same_pixels(&b.before, &after)).then_some(UvPatch {
                    region,
                    before: b.before,
                    after,
                })
            })
            .collect();
        Self {
            mesh_id,
            before_bound,
            after_bound: true,
            dimensions,
            patches,
        }
    }
    pub fn is_empty(&self) -> bool {
        self.patches.is_empty()
    }
    pub fn bytes(&self) -> usize {
        self.patches
            .iter()
            .map(|p| (p.before.len() + p.after.len()) * 16)
            .sum()
    }
    /// Swap this stroke in or out. Refuses, changing nothing, when the pixels it
    /// would replace are not the ones it left behind.
    pub fn exchange(&self, atlas: &mut painting::TiledSurface, redo: bool) -> bool {
        let (width, height) = self.dimensions;
        if (atlas.surface().width, atlas.surface().height) != (width, height) {
            return false;
        }
        let pixels = atlas.surface().pixels();
        if !self.patches.iter().all(|p| {
            let expected = if redo { &p.before } else { &p.after };
            same_pixels(&read(pixels, width, p.region), expected)
        }) {
            return false;
        }
        for patch in &self.patches {
            let (x, y, w, h) = patch.region;
            let source = if redo { &patch.after } else { &patch.before };
            let pixels = atlas.surface_mut().pixels_mut();
            for (row, source) in source.chunks_exact(w as usize).enumerate() {
                let start = (y as usize + row) * width as usize + x as usize;
                pixels[start..start + w as usize].copy_from_slice(source);
            }
            atlas.mark_region_dirty(x, y, w, h);
        }
        true
    }
}
fn read(pixels: &[[f32; 4]], width: u32, (x, y, w, h): (u32, u32, u32, u32)) -> Vec<[f32; 4]> {
    (y..y + h)
        .flat_map(|y| {
            let start = y as usize * width as usize + x as usize;
            pixels[start..start + w as usize].iter().copied()
        })
        .collect()
}
#[derive(Default)]
pub(crate) struct UvHistory {
    pub undo: VecDeque<UvEntry>,
    pub redo: VecDeque<UvEntry>,
    pub evicted_strokes: usize,
}
impl UvHistory {
    pub fn bytes(&self) -> usize {
        self.undo.iter().chain(&self.redo).map(UvEntry::bytes).sum()
    }
    pub fn reserve(&mut self, bytes: usize, limit: usize) -> bool {
        if bytes > limit {
            return false;
        }
        while self.bytes() > limit - bytes || self.undo.len() + self.redo.len() >= 128 {
            if self.undo.pop_front().is_none() {
                self.redo.pop_front();
            }
            self.evicted_strokes += 1;
        }
        true
    }
    pub fn clear_mesh(&mut self, id: u32) {
        self.undo.retain(|e| e.mesh_id != id);
        self.redo.retain(|e| e.mesh_id != id);
    }
}
pub(crate) fn same_pixels(a: &[[f32; 4]], b: &[[f32; 4]]) -> bool {
    a.len() == b.len()
        && a.iter()
            .flatten()
            .zip(b.iter().flatten())
            .all(|(a, b)| a.to_bits() == b.to_bits())
}
