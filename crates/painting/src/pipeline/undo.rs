//! Undo and redo for the painting pipeline.

use crate::blend::LayerBlend;
use crate::layer::Arrangement;
use crate::stroke_paint::ChangedBlock;

use super::PaintingPipeline;

/// Most memory kept for undoing canvas work.
const HISTORY_BYTES: usize = 512 * 1024 * 1024;

/// One undoable step, holding what the canvas looked like on the other side.
pub enum UndoEntry {
    /// Changed pixels of one layer.
    Pixels {
        layer_id: u32,
        blocks: Vec<ChangedBlock>,
    },
    /// Layers added, removed, moved or changed in their settings.
    Layers(Arrangement),
}

impl UndoEntry {
    fn bytes(&self) -> usize {
        match self {
            Self::Pixels { blocks, .. } => blocks.iter().map(|b| b.before.len() * 16).sum(),
            Self::Layers(arrangement) => arrangement.bytes(),
        }
    }
}

/// A change to the canvas layers. Every one can be undone.
#[derive(Clone, Debug, PartialEq)]
pub enum CanvasLayerOp {
    /// An empty name picks one.
    Add(String),
    Remove(u32),
    Duplicate(u32),
    MergeDown(u32),
    Rename(u32, String),
    Reorder(u32, usize),
    Visible(u32, bool),
    Opacity(u32, f32),
    Blend(u32, LayerBlend),
    Lock(u32, bool),
    AlphaLock(u32, bool),
}

impl PaintingPipeline {
    /// For a host with its own undo history, discard local history and keep
    /// only the current artwork. Each operation still commits atomically.
    pub fn without_history(mut self) -> Self {
        self.undo_stack.clear();
        self.redo_stack.clear();
        self.max_undo_levels = 0;
        self
    }

    /// Check if undo is available
    pub fn can_undo(&self) -> bool {
        !self.is_stroking() && self.undo_stack.last().is_some_and(|e| self.applies(e))
    }

    /// Get the number of undo levels available
    pub fn undo_count(&self) -> usize {
        self.undo_stack.len()
    }

    /// Redo is unavailable while a live transaction owns its pixel baseline.
    pub fn can_redo(&self) -> bool {
        !self.is_stroking() && self.redo_stack.last().is_some_and(|e| self.applies(e))
    }

    pub fn redo_count(&self) -> usize {
        self.redo_stack.len()
    }

    /// Restore a committed step's captured preimage and retain its result for Redo.
    pub fn undo(&mut self) -> bool {
        self.exchange_history(false)
    }

    /// Restore the exact committed pixels, without replaying input or emitting packets.
    pub fn redo(&mut self) -> bool {
        self.exchange_history(true)
    }

    fn applies(&self, entry: &UndoEntry) -> bool {
        match entry {
            UndoEntry::Pixels { layer_id, .. } => self.layers.layer(*layer_id).is_some(),
            UndoEntry::Layers(arrangement) => self.layers.accepts(arrangement),
        }
    }

    fn exchange_history(&mut self, redo: bool) -> bool {
        if self.is_stroking() {
            return false;
        }
        let stack = if redo {
            &self.redo_stack
        } else {
            &self.undo_stack
        };
        // Refusal leaves the cursor intact if an external layer edit removed the owner.
        if !stack.last().is_some_and(|e| self.applies(e)) {
            return false;
        }
        let entry = if redo {
            self.redo_stack.pop()
        } else {
            self.undo_stack.pop()
        }
        .expect("checked above");
        let inverse = match entry {
            UndoEntry::Pixels { layer_id, blocks } => {
                let surface = &mut self
                    .layers
                    .layer_mut_for_paint(layer_id)
                    .expect("checked above")
                    .surface;
                let blocks = blocks
                    .into_iter()
                    .map(|block| {
                        let before =
                            surface.get_region_data(block.x, block.y, block.width, block.height);
                        block.restore(surface);
                        ChangedBlock { before, ..block }
                    })
                    .collect();
                UndoEntry::Pixels { layer_id, blocks }
            }
            UndoEntry::Layers(arrangement) => {
                UndoEntry::Layers(self.layers.exchange_arrangement(arrangement))
            }
        };
        if redo {
            self.undo_stack.push(inverse);
        } else {
            self.redo_stack.push(inverse);
        }
        true
    }

    /// Keep a finished step. A step that changed nothing leaves Redo available.
    pub(super) fn record(&mut self, entry: UndoEntry) {
        if self.max_undo_levels == 0 {
            return;
        }
        self.redo_stack.clear();
        self.undo_stack.push(entry);
        let mut bytes: usize = self.undo_stack.iter().map(UndoEntry::bytes).sum();
        while self.undo_stack.len() > self.max_undo_levels
            || (bytes > HISTORY_BYTES && self.undo_stack.len() > 1)
        {
            bytes -= self.undo_stack.remove(0).bytes();
        }
    }

    /// Keep the changed blocks of a layer. Returns whether any pixel changed.
    pub(super) fn record_pixels(&mut self, layer_id: u32, mut blocks: Vec<ChangedBlock>) -> bool {
        let Some(layer) = self.layers.layer(layer_id) else {
            return false;
        };
        blocks.retain(|b| layer.surface.get_region_data(b.x, b.y, b.width, b.height) != b.before);
        let changed = !blocks.is_empty();
        if changed {
            self.record(UndoEntry::Pixels { layer_id, blocks });
        }
        changed
    }

    /// Change the layer stack as one undoable step.
    pub fn edit_layers(&mut self, op: CanvasLayerOp) -> Result<bool, String> {
        if self.is_stroking() {
            return Err("Finish the stroke before changing layers".into());
        }
        let before = self.layers.edit(op)?;
        let changed = before.is_some();
        if let Some(before) = before {
            self.record(UndoEntry::Layers(before));
        }
        Ok(changed)
    }

    /// Rework the active layer's pixels as one undoable step.
    pub fn edit_pixels(
        &mut self,
        change: impl FnOnce(&mut [[f32; 4]], u32, u32),
    ) -> Result<bool, String> {
        if self.is_stroking() {
            return Err("Finish the stroke first".into());
        }
        let layer_id = self.layers.active_layer_id();
        let layer = self
            .layers
            .layer_mut_for_paint(layer_id)
            .ok_or("Select a layer first")?;
        if layer.locked {
            return Err("The active layer is locked".into());
        }
        if !layer.visible {
            return Err("Show the active layer first".into());
        }
        let (width, height) = (
            layer.surface.surface().width,
            layer.surface.surface().height,
        );
        let before = layer.surface.surface().pixels().to_vec();
        let pixels = layer.surface.surface_mut().pixels_mut();
        change(pixels, width, height);
        crate::pixel_filter::keep_valid(pixels, layer.alpha_lock.then_some(&before[..]));
        let blocks = ChangedBlock::between(&before, pixels, width, height);
        for b in &blocks {
            layer.surface.mark_region_dirty(b.x, b.y, b.width, b.height);
        }
        Ok(self.record_pixels(layer_id, blocks))
    }
}
