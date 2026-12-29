//! Layer system for multi-layer painting
//!
//! Provides a traditional layer stack where each layer has its own surface,
//! visibility, and opacity. Layers are composited bottom-to-top into a
//! flattened output surface for GPU upload.

use crate::blend::{LayerBlend, blend_over};
use crate::constants::DEFAULT_TILE_SIZE;
use crate::pipeline::CanvasLayerOp;
use crate::tiles::TiledSurface;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

fn is_false(value: &bool) -> bool {
    !*value
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LayerDocument {
    pub id: u32,
    pub name: String,
    pub visible: bool,
    pub opacity: f32,
    #[serde(default, skip_serializing_if = "LayerBlend::is_normal")]
    pub blend: LayerBlend,
    #[serde(default, skip_serializing_if = "is_false")]
    pub locked: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub alpha_lock: bool,
    pub pixels: crate::plane::Plane<[f32; 4]>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LayerStackDocument {
    pub width: u32,
    pub height: u32,
    pub active_layer_id: u32,
    pub next_id: u32,
    pub layers: Vec<LayerDocument>,
}
impl LayerStackDocument {
    pub fn validate(&self) -> Result<(), String> {
        let count = (self.width as usize)
            .checked_mul(self.height as usize)
            .ok_or("Layer dimensions overflow")?;
        if !crate::valid_extent(self.width, self.height)
            || self.layers.is_empty()
            || self.next_id == u32::MAX
        {
            return Err("Invalid or over-limit project layer dimensions/count/counter".into());
        }
        let mut ids = std::collections::HashSet::new();
        for layer in &self.layers {
            if !ids.insert(layer.id)
                || layer.id >= self.next_id
                || layer.name.len() > 256
                || layer.pixels.len() != count
                || !layer.opacity.is_finite()
                || !(0.0..=1.0).contains(&layer.opacity)
                || !layer
                    .pixels
                    .all(|pixels| pixels.iter().flatten().all(|v| (0.0..=1.).contains(v)))
            {
                return Err("Invalid project layer IDs, pixels or metadata".into());
            }
        }
        if !ids.contains(&self.active_layer_id) {
            return Err("Missing active project layer".into());
        }
        Ok(())
    }
    /// Read one premultiplied linear texel without restoring a painting
    /// pipeline. A layer ID reads its raw contents, ignoring visibility.
    pub fn pixel(&self, x: u32, y: u32, layer: Option<u32>) -> Option<[f32; 4]> {
        if x >= self.width || y >= self.height {
            return None;
        }
        let i = (y as usize)
            .checked_mul(self.width as usize)?
            .checked_add(x as usize)?;
        if let Some(id) = layer {
            return self
                .layers
                .iter()
                .find(|l| l.id == id)?
                .pixels
                .get(i)
                .copied();
        }
        let mut result = [0.; 4];
        for l in self.layers.iter().filter(|l| l.visible && l.opacity > 0.) {
            composite_pixel(&mut result, *l.pixels.get(i)?, l.opacity, l.blend);
        }
        Some(result)
    }

    pub fn restore(self) -> Result<LayerStack, String> {
        self.validate()?;
        let mut stack = LayerStack {
            layers: Vec::new(),
            composited_layout: Vec::new(),
            active_layer_id: self.active_layer_id,
            next_id: self.next_id,
            composite: TiledSurface::with_default_tile_size(self.width, self.height),
            tile_revisions: Vec::new(),
            width: self.width,
            height: self.height,
        };
        for layer in self.layers {
            let mut restored = Layer::new(layer.id, layer.name, self.width, self.height);
            restored.visible = layer.visible;
            restored.opacity = layer.opacity;
            restored.blend = layer.blend;
            restored.locked = layer.locked;
            restored.alpha_lock = layer.alpha_lock;
            restored.surface.surface_mut().show(layer.pixels);
            stack.layers.push(restored);
        }
        stack.composite();
        Ok(stack)
    }
}

/// Source-over for brush pixels, which are stored with associated alpha: their
/// color is already scaled by coverage and must not be scaled by it again.
#[inline]
fn composite_pixel(dst: &mut [f32; 4], src: [f32; 4], opacity: f32, blend: LayerBlend) {
    let alpha = src[3] * opacity;
    if alpha <= 0.0 {
        return;
    }
    if blend != LayerBlend::Normal {
        *dst = blend_over(src.map(|v| v * opacity), *dst, blend);
        return;
    }
    for c in 0..4 {
        dst[c] = src[c] * opacity + dst[c] * (1.0 - alpha);
    }
}

/// Distinguishes composites of different stacks, including restored ones.
static NEXT_REVISION: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

/// A single painting layer
pub struct Layer {
    /// Unique layer ID
    pub id: u32,
    /// Human-readable name
    pub name: String,
    /// Whether this layer is visible during compositing
    pub visible: bool,
    /// Layer opacity (0.0-1.0), applied during compositing
    pub opacity: f32,
    /// How the layer mixes with the ones below it
    pub blend: LayerBlend,
    /// Refuse painting and pixel edits
    pub locked: bool,
    /// Recolour existing paint without adding or removing any
    pub alpha_lock: bool,
    /// The pixel data for this layer
    pub surface: TiledSurface,
}

impl Layer {
    /// Create a new layer with the given dimensions
    pub fn new(id: u32, name: String, width: u32, height: u32) -> Self {
        Self {
            id,
            name,
            visible: true,
            opacity: 1.0,
            blend: LayerBlend::Normal,
            locked: false,
            alpha_lock: false,
            surface: TiledSurface::with_default_tile_size(width, height),
        }
    }
}

/// A layer's settings without its pixels.
#[derive(Clone, Debug, PartialEq)]
struct LayerMeta {
    id: u32,
    name: String,
    visible: bool,
    opacity: f32,
    blend: LayerBlend,
    locked: bool,
    alpha_lock: bool,
}

impl Layer {
    fn meta(&self) -> LayerMeta {
        LayerMeta {
            id: self.id,
            name: self.name.clone(),
            visible: self.visible,
            opacity: self.opacity,
            blend: self.blend,
            locked: self.locked,
            alpha_lock: self.alpha_lock,
        }
    }
    fn apply(&mut self, meta: &LayerMeta) {
        self.name.clone_from(&meta.name);
        self.visible = meta.visible;
        self.opacity = meta.opacity;
        self.blend = meta.blend;
        self.locked = meta.locked;
        self.alpha_lock = meta.alpha_lock;
    }
}

/// The layers a stack had at some moment. Layers it no longer has travel along,
/// so going back needs no copies.
pub struct Arrangement {
    metas: Vec<LayerMeta>,
    active: u32,
    spare: Vec<Layer>,
}
impl Arrangement {
    pub(crate) fn bytes(&self) -> usize {
        self.spare
            .iter()
            .map(|l| l.surface.surface().pixels().len() * 16)
            .sum()
    }
}

/// Manages an ordered stack of layers and composites them
pub struct LayerStack {
    /// Ordered layers, index 0 = bottom
    layers: Vec<Layer>,
    /// Exact visible layout at the last composite; catches public metadata edits.
    composited_layout: Vec<(u32, bool, u32, LayerBlend)>,
    /// ID of the currently active (painting target) layer
    active_layer_id: u32,
    /// Next ID to assign
    next_id: u32,
    /// Composited output surface (same dimensions as layers)
    composite: TiledSurface,
    /// Revision of the composite that last rewrote each of its tiles, row by row.
    tile_revisions: Vec<u64>,
    /// Surface dimensions
    width: u32,
    height: u32,
}

impl LayerStack {
    /// Compose editable pixels without changing the cached surface or dirty tiles.
    pub fn document_composite_pixels(&self) -> Vec<[f32; 4]> {
        let mut pixels = vec![[0.0; 4]; self.width as usize * self.height as usize];
        for layer in &self.layers {
            if layer.visible && layer.opacity > 0.0 {
                for (dst, src) in pixels.iter_mut().zip(layer.surface.surface().pixels()) {
                    composite_pixel(dst, *src, layer.opacity, layer.blend);
                }
            }
        }
        pixels
    }
    pub fn document(&self) -> LayerStackDocument {
        LayerStackDocument {
            width: self.width,
            height: self.height,
            active_layer_id: self.active_layer_id,
            next_id: self.next_id,
            layers: self
                .layers
                .iter()
                .map(|l| LayerDocument {
                    id: l.id,
                    name: l.name.clone(),
                    visible: l.visible,
                    opacity: l.opacity,
                    blend: l.blend,
                    locked: l.locked,
                    alpha_lock: l.alpha_lock,
                    pixels: l.surface.surface().snapshot(),
                })
                .collect(),
        }
    }
    /// Create a new layer stack with one default "Background" layer
    pub fn new(width: u32, height: u32) -> Self {
        let background = Layer::new(0, "Background".to_string(), width, height);
        Self {
            layers: vec![background],
            composited_layout: Vec::new(),
            active_layer_id: 0,
            next_id: 1,
            composite: TiledSurface::with_default_tile_size(width, height),
            tile_revisions: Vec::new(),
            width,
            height,
        }
    }

    /// Get the active layer (the one being painted on)
    pub fn active_layer(&self) -> Option<&Layer> {
        self.layers.iter().find(|l| l.id == self.active_layer_id)
    }

    /// Get mutable reference to the active layer
    pub fn active_layer_mut(&mut self) -> Option<&mut Layer> {
        self.layer_mut(self.active_layer_id)
    }

    /// Get the active layer ID
    pub fn active_layer_id(&self) -> u32 {
        self.active_layer_id
    }

    /// Get a layer by ID
    pub fn layer(&self, layer_id: u32) -> Option<&Layer> {
        self.layers.iter().find(|l| l.id == layer_id)
    }

    /// Get a mutable layer by ID
    pub fn layer_mut(&mut self, layer_id: u32) -> Option<&mut Layer> {
        let layer = self.layer_mut_for_paint(layer_id)?;
        // Public mutable access can edit raw pixels without tile tracking. Treat
        // it conservatively as a full edit; the stroke/undo paths use the private
        // tracked accessor and retain their small dirty footprint.
        let width = layer.surface.surface().width;
        let height = layer.surface.surface().height;
        layer.surface.mark_region_dirty(0, 0, width, height);
        Some(layer)
    }

    pub(crate) fn layer_mut_for_paint(&mut self, layer_id: u32) -> Option<&mut Layer> {
        self.layers.iter_mut().find(|l| l.id == layer_id)
    }

    fn room_for_layer(&self) -> Result<(), String> {
        if self.next_id >= u32::MAX - 1 {
            return Err("No more canvas layer identifiers are available".into());
        }
        let values = (self.width as usize)
            .saturating_mul(self.height as usize)
            .saturating_mul(4);
        crate::uv_layers::check_room(values)
    }

    /// Add a new layer above the active layer and return its unique identifier.
    /// Failure preserves the active layer, its paint and the next identifier.
    pub fn add_layer(&mut self, name: String) -> Result<u32, String> {
        self.room_for_layer()?;
        if name.len() > 256 {
            return Err("Use a layer name up to 256 bytes".into());
        }
        self.layers
            .try_reserve(1)
            .map_err(|e| format!("Cannot allocate canvas layer. {e}"))?;
        let id = self.next_id;
        self.next_id += 1;

        let layer_name = if name.is_empty() {
            format!("Layer {}", id)
        } else {
            name
        };

        let layer = Layer::new(id, layer_name, self.width, self.height);

        // Insert above the active layer
        let active_idx = self
            .layers
            .iter()
            .position(|l| l.id == self.active_layer_id);
        let insert_idx = match active_idx {
            Some(idx) => idx + 1,
            None => self.layers.len(),
        };

        self.layers.insert(insert_idx, layer);
        self.active_layer_id = id;
        Ok(id)
    }

    /// Remove a layer by id (cannot remove the last layer)
    pub fn remove_layer(&mut self, layer_id: u32) -> bool {
        if self.layers.len() <= 1 {
            return false;
        }

        let Some(idx) = self.layers.iter().position(|l| l.id == layer_id) else {
            return false;
        };

        self.layers.remove(idx);

        // If we removed the active layer, select an adjacent one
        if self.active_layer_id == layer_id {
            let new_idx = idx.min(self.layers.len() - 1);
            self.active_layer_id = self.layers[new_idx].id;
        }

        true
    }

    /// Set which layer is active
    pub fn set_active(&mut self, layer_id: u32) -> bool {
        if self.layers.iter().any(|l| l.id == layer_id) {
            self.active_layer_id = layer_id;
            true
        } else {
            false
        }
    }

    /// Set layer visibility
    pub fn set_visibility(&mut self, layer_id: u32, visible: bool) {
        if let Some(layer) = self.layer_mut(layer_id) {
            layer.visible = visible;
        }
    }

    /// Set layer opacity
    pub fn set_opacity(&mut self, layer_id: u32, opacity: f32) {
        if let Some(layer) = self.layer_mut(layer_id) {
            layer.opacity = opacity.clamp(0.0, 1.0);
        }
    }

    /// Reorder: move layer to a new index position
    pub fn reorder(&mut self, layer_id: u32, new_index: usize) {
        let Some(old_idx) = self.layers.iter().position(|l| l.id == layer_id) else {
            return;
        };

        let new_index = new_index.min(self.layers.len() - 1);
        if old_idx == new_index {
            return;
        }

        let layer = self.layers.remove(old_idx);
        self.layers.insert(new_index, layer);
    }

    /// Rename a layer
    pub fn rename(&mut self, layer_id: u32, name: String) {
        if let Some(layer) = self.layer_mut(layer_id) {
            layer.name = name;
        }
    }

    fn metas(&self) -> Vec<LayerMeta> {
        self.layers.iter().map(Layer::meta).collect()
    }

    /// Whether every layer an arrangement needs is here or stored with it.
    pub(crate) fn accepts(&self, arrangement: &Arrangement) -> bool {
        arrangement.metas.iter().all(|m| {
            self.layers
                .iter()
                .chain(&arrangement.spare)
                .any(|l| l.id == m.id)
        })
    }

    /// Put an earlier arrangement in place and return the one it replaces.
    /// Pixels move between the two and are never copied.
    pub(crate) fn exchange_arrangement(&mut self, mut arrangement: Arrangement) -> Arrangement {
        let metas = self.metas();
        let active = self.active_layer_id;
        let mut pool = std::mem::take(&mut self.layers);
        pool.append(&mut arrangement.spare);
        self.layers = arrangement
            .metas
            .iter()
            .filter_map(|meta| {
                let i = pool.iter().position(|l| l.id == meta.id)?;
                let mut layer = pool.swap_remove(i);
                layer.apply(meta);
                Some(layer)
            })
            .collect();
        self.active_layer_id = arrangement.active;
        Arrangement {
            metas,
            active,
            spare: pool,
        }
    }

    /// Change the stack. Returns the arrangement it had, or `None` if nothing
    /// changed.
    pub(crate) fn edit(&mut self, op: CanvasLayerOp) -> Result<Option<Arrangement>, String> {
        let metas = self.metas();
        let active = self.active_layer_id;
        let index = |id: u32| {
            metas
                .iter()
                .position(|m| m.id == id)
                .ok_or_else(|| "Unknown canvas layer".to_string())
        };
        let mut spare = Vec::new();
        match op {
            CanvasLayerOp::Add(name) => {
                self.add_layer(name)?;
            }
            CanvasLayerOp::Remove(id) => {
                let i = index(id)?;
                if metas.len() == 1 {
                    return Err("Keep at least one layer".into());
                }
                spare.push(self.layers.remove(i));
                if active == id {
                    self.active_layer_id = self.layers[i.min(self.layers.len() - 1)].id;
                }
            }
            CanvasLayerOp::Duplicate(id) => {
                let i = index(id)?;
                self.room_for_layer()?;
                let source = &self.layers[i];
                let name: String = format!("{} copy", source.name).chars().take(60).collect();
                let mut copy = Layer::new(self.next_id, name, self.width, self.height);
                copy.apply(&LayerMeta {
                    id: copy.id,
                    name: copy.name.clone(),
                    ..source.meta()
                });
                copy.surface
                    .surface_mut()
                    .show(source.surface.surface().snapshot());
                self.next_id += 1;
                self.active_layer_id = copy.id;
                self.layers.insert(i + 1, copy);
            }
            CanvasLayerOp::MergeDown(id) => {
                let i = index(id)?;
                if i == 0 {
                    return Err("There is no layer below to merge into".into());
                }
                let (lower, upper) = (&self.layers[i - 1], &self.layers[i]);
                if lower.locked || upper.locked {
                    return Err("Unlock both layers before merging them".into());
                }
                self.room_for_layer()?;
                let mut merged =
                    Layer::new(self.next_id, lower.name.clone(), self.width, self.height);
                merged.apply(&LayerMeta {
                    id: merged.id,
                    opacity: 1.0,
                    ..lower.meta()
                });
                let pixels = merged.surface.surface_mut().pixels_mut();
                for source in [lower, upper] {
                    if !source.visible {
                        continue;
                    }
                    // The lower layer's own blend stays with the merged layer.
                    let blend = if source.id == lower.id {
                        LayerBlend::Normal
                    } else {
                        source.blend
                    };
                    for (dst, src) in pixels.iter_mut().zip(source.surface.surface().pixels()) {
                        composite_pixel(dst, *src, source.opacity, blend);
                    }
                }
                merged.visible = lower.visible || upper.visible;
                self.next_id += 1;
                self.active_layer_id = merged.id;
                spare.push(self.layers.remove(i));
                spare.push(std::mem::replace(&mut self.layers[i - 1], merged));
            }
            CanvasLayerOp::Rename(id, name) => {
                let i = index(id)?;
                if name.trim().is_empty() || name.len() > 256 {
                    return Err("Use a layer name of 1 to 256 bytes".into());
                }
                self.layers[i].name = name;
            }
            CanvasLayerOp::Reorder(id, to) => {
                index(id)?;
                self.reorder(id, to);
            }
            CanvasLayerOp::Visible(id, visible) => self.layers[index(id)?].visible = visible,
            CanvasLayerOp::Opacity(id, opacity) => {
                if !opacity.is_finite() {
                    return Err("Layer opacity must be a number".into());
                }
                self.layers[index(id)?].opacity = opacity.clamp(0.0, 1.0);
            }
            CanvasLayerOp::Blend(id, blend) => self.layers[index(id)?].blend = blend,
            CanvasLayerOp::Lock(id, locked) => self.layers[index(id)?].locked = locked,
            CanvasLayerOp::AlphaLock(id, locked) => self.layers[index(id)?].alpha_lock = locked,
        }
        if spare.is_empty() && self.metas() == metas {
            return Ok(None);
        }
        Ok(Some(Arrangement {
            metas,
            active,
            spare,
        }))
    }

    fn layout_matches_composite(&self) -> bool {
        self.composited_layout.len() == self.layers.len()
            && self.composited_layout.iter().zip(&self.layers).all(
                |(&(id, visible, opacity, blend), layer)| {
                    id == layer.id
                        && visible == layer.visible
                        && opacity == layer.opacity.to_bits()
                        && blend == layer.blend
                },
            )
    }

    /// Includes pending full composites and metadata edits, without allocating
    /// UI layer names or consuming dirty flags.
    pub fn has_dirty_tiles(&self) -> bool {
        !self.layout_matches_composite()
            || self.composite.has_dirty_tiles()
            || self
                .layers
                .iter()
                .any(|layer| layer.surface.has_dirty_tiles())
    }

    /// Refresh only source dirty tiles when the layer layout is unchanged.
    /// Layer order/visibility/opacity edits require a full recomposite. Pixels
    /// outside changed tiles and pending composite upload flags are preserved.
    pub fn composite_dirty(&mut self) {
        if !self.layout_matches_composite() {
            self.composite();
            return;
        }
        let dirty: HashSet<_> = self
            .layers
            .iter()
            .flat_map(|layer| layer.surface.dirty_tiles.iter().copied())
            .collect();
        if dirty.is_empty() {
            return;
        }
        let revision = NEXT_REVISION.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let tiles_x = self.width.div_ceil(DEFAULT_TILE_SIZE);
        for coord in dirty {
            self.tile_revisions[(coord.y * tiles_x + coord.x) as usize] = revision;
            let (x, y, width, height) = self.composite.get_tile_bounds(coord);
            for row in y..y + height {
                let start = row as usize * self.width as usize + x as usize;
                let end = start + width as usize;
                let dst = &mut self.composite.surface_mut().pixels_mut()[start..end];
                dst.fill([0.; 4]);
                for layer in &self.layers {
                    if layer.visible && layer.opacity > 0. {
                        for (dst, src) in dst
                            .iter_mut()
                            .zip(&layer.surface.surface().pixels()[start..end])
                        {
                            composite_pixel(dst, *src, layer.opacity, layer.blend);
                        }
                    }
                }
            }
            self.composite.mark_dirty(x, y);
        }
    }

    /// Composite all visible layers bottom-to-top into the composite surface.
    ///
    /// This flattens the layer stack for GPU upload. All composite tiles
    /// are marked dirty so the GPU texture gets updated.
    pub fn composite(&mut self) {
        let width = self.width;
        let height = self.height;
        let tile_size = DEFAULT_TILE_SIZE;
        let tiles_x = (width + tile_size - 1) / tile_size;
        let tiles_y = (height + tile_size - 1) / tile_size;

        // Clear composite to transparent
        self.composite.surface_mut().clear([0.0, 0.0, 0.0, 0.0]);

        // Blend each visible layer bottom-to-top
        for layer in &self.layers {
            if !layer.visible || layer.opacity <= 0.0 {
                continue;
            }

            let src_pixels = layer.surface.surface().pixels();
            let dst_pixels = self.composite.surface_mut().pixels_mut();
            let layer_opacity = layer.opacity;

            for (dst, src) in dst_pixels.iter_mut().zip(src_pixels.iter()) {
                composite_pixel(dst, *src, layer_opacity, layer.blend);
            }
        }

        self.composited_layout = self
            .layers
            .iter()
            .map(|l| (l.id, l.visible, l.opacity.to_bits(), l.blend))
            .collect();

        let revision = NEXT_REVISION.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        self.tile_revisions.clear();
        self.tile_revisions
            .resize((tiles_x * tiles_y) as usize, revision);
        // Mark all composite tiles as dirty
        for ty in 0..tiles_y {
            for tx in 0..tiles_x {
                self.composite.mark_dirty(tx * tile_size, ty * tile_size);
            }
        }
    }

    /// Composite tiles rewritten after `revision`, as column and row, and the
    /// revision to ask from next time. Independent of dirty flags, so several
    /// consumers can follow the same canvas.
    pub fn composite_changes(&self, revision: u64) -> (Vec<(u32, u32)>, u64) {
        let tiles_x = self.width.div_ceil(DEFAULT_TILE_SIZE).max(1);
        let changed = self
            .tile_revisions
            .iter()
            .enumerate()
            .filter(|(_, r)| **r > revision)
            .map(|(i, _)| (i as u32 % tiles_x, i as u32 / tiles_x))
            .collect();
        let latest = self.tile_revisions.iter().copied().max().unwrap_or(0);
        (changed, latest.max(revision))
    }

    /// Read straight RGB from one canvas pixel without changing layers, dirty
    /// tiles or history. Visible layers use exactly the presentation compositor;
    /// active-layer sampling reads the layer alone, ignoring visibility/opacity.
    pub fn sample_color(&self, x: u32, y: u32, visible_layers: bool) -> Option<[f32; 3]> {
        if x >= self.width || y >= self.height {
            return None;
        }
        let pixel = if visible_layers {
            let mut pixel = [0.; 4];
            for layer in &self.layers {
                if layer.visible && layer.opacity > 0.0 {
                    composite_pixel(
                        &mut pixel,
                        layer.surface.surface().get_pixel(x, y)?,
                        layer.opacity,
                        layer.blend,
                    );
                }
            }
            pixel
        } else {
            self.active_layer()?.surface.surface().get_pixel(x, y)?
        };
        if !pixel.iter().all(|v| v.is_finite()) || pixel[3] <= 0.0 {
            return None;
        }
        Some([0, 1, 2].map(|c| (pixel[c] / pixel[3]).clamp(0., 1.)))
    }

    /// Get the composited output surface (after calling composite())
    pub fn composited_surface(&self) -> &TiledSurface {
        &self.composite
    }

    /// Get mutable composited output surface
    pub fn composited_surface_mut(&mut self) -> &mut TiledSurface {
        &mut self.composite
    }

    /// Get layer metadata for UI sync
    pub fn layer_info(&self) -> Vec<LayerInfo> {
        self.layers
            .iter()
            .map(|l| LayerInfo {
                id: l.id,
                name: l.name.clone(),
                visible: l.visible,
                opacity: l.opacity,
                blend: l.blend,
                locked: l.locked,
                alpha_lock: l.alpha_lock,
                is_active: l.id == self.active_layer_id,
            })
            .collect()
    }

    /// Clear dirty tile flags on all individual layers.
    /// Called after compositing and extracting dirty tiles.
    pub fn clear_layer_dirty_flags(&mut self) {
        for layer in &mut self.layers {
            layer.surface.take_dirty_tiles();
        }
    }

    /// Get the number of layers
    pub fn len(&self) -> usize {
        self.layers.len()
    }

    /// Check if the stack is empty (should never be)
    pub fn is_empty(&self) -> bool {
        self.layers.is_empty()
    }
}

/// Layer metadata for UI synchronization (mirroring pentimento_ipc::LayerInfo)
#[derive(Debug, Clone)]
pub struct LayerInfo {
    pub id: u32,
    pub name: String,
    pub visible: bool,
    pub opacity: f32,
    pub blend: LayerBlend,
    pub locked: bool,
    pub alpha_lock: bool,
    pub is_active: bool,
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_large_canvas_stack_can_be_saved_and_edited() {
        use super::CanvasLayerOp;
        let mut stack = super::LayerStack::new(3, 3);
        for i in 1..257 {
            stack.edit(CanvasLayerOp::Add(format!("Ink {i}"))).unwrap();
        }
        let mut restored = stack.document().restore().unwrap();
        assert_eq!(restored.len(), 257);
        restored.edit(CanvasLayerOp::Duplicate(256)).unwrap();
        assert_eq!(restored.add_layer("Top".into()).unwrap(), 258);
        restored.next_id = u32::MAX - 1;
        for op in [
            CanvasLayerOp::Add("Ink".into()),
            CanvasLayerOp::Duplicate(2),
            CanvasLayerOp::MergeDown(2),
        ] {
            assert!(restored.edit(op).is_err());
            assert_eq!(restored.len(), 259);
        }
    }
    #[test]
    fn sampling_uses_layer_composition_and_raw_active_rgb_without_mutation() {
        let mut stack = super::LayerStack::new(4, 4);
        stack
            .active_layer_mut()
            .unwrap()
            .surface
            .surface_mut()
            .clear([0.5, 0., 0., 0.5]);
        let top = stack.add_layer("top".into()).unwrap();
        stack
            .active_layer_mut()
            .unwrap()
            .surface
            .surface_mut()
            .clear([0., 0., 0.5, 0.5]);
        stack.set_opacity(top, 0.5);
        stack.composite();
        stack.clear_layer_dirty_flags();
        stack.composited_surface_mut().take_dirty_tiles();
        let pixel = stack
            .composited_surface()
            .surface()
            .get_pixel(0, 0)
            .unwrap();
        assert_eq!(
            stack.sample_color(0, 0, true),
            Some([
                pixel[0] / pixel[3],
                pixel[1] / pixel[3],
                pixel[2] / pixel[3]
            ])
        );
        assert_eq!(stack.sample_color(0, 0, false), Some([0., 0., 1.]));
        assert!(stack.layers.iter().all(|l| !l.surface.has_dirty_tiles()));
        assert_eq!(
            stack
                .composited_surface()
                .surface()
                .get_pixel(0, 0)
                .unwrap(),
            pixel
        );
        stack.set_visibility(top, false);
        assert_eq!(stack.sample_color(0, 0, true), Some([1., 0., 0.]));
        assert_eq!(stack.sample_color(0, 0, false), Some([0., 0., 1.]));
        assert_eq!(stack.sample_color(4, 0, true), None);
        assert_eq!(stack.sample_color(0, 4, false), None);
        stack
            .active_layer_mut()
            .unwrap()
            .surface
            .surface_mut()
            .clear([0.; 4]);
        assert_eq!(stack.sample_color(0, 0, false), None);
        stack.set_visibility(0, false);
        assert_eq!(stack.sample_color(0, 0, true), None);
        stack
            .active_layer_mut()
            .unwrap()
            .surface
            .surface_mut()
            .clear([f32::NAN, 0., 0., 1.]);
        assert_eq!(stack.sample_color(0, 0, false), None);
    }

    use super::*;

    #[test]
    fn test_layer_stack_creation() {
        let stack = LayerStack::new(256, 256);
        assert_eq!(stack.len(), 1);
        assert_eq!(stack.active_layer_id(), 0);
        assert_eq!(stack.active_layer().unwrap().name, "Background");
    }

    #[test]
    fn test_add_layer() {
        let mut stack = LayerStack::new(256, 256);
        let id = stack.add_layer("Layer 1".to_string()).unwrap();
        assert_eq!(stack.len(), 2);
        assert_eq!(stack.active_layer_id(), id);
    }

    #[test]
    fn test_remove_layer() {
        let mut stack = LayerStack::new(256, 256);
        let id = stack.add_layer("Layer 1".to_string()).unwrap();
        assert!(stack.remove_layer(id));
        assert_eq!(stack.len(), 1);
    }

    #[test]
    fn test_cannot_remove_last_layer() {
        let mut stack = LayerStack::new(256, 256);
        assert!(!stack.remove_layer(0));
        assert_eq!(stack.len(), 1);
    }

    #[test]
    fn test_set_active() {
        let mut stack = LayerStack::new(256, 256);
        let id = stack.add_layer("Layer 1".to_string()).unwrap();
        assert!(stack.set_active(0));
        assert_eq!(stack.active_layer_id(), 0);
        assert!(stack.set_active(id));
        assert_eq!(stack.active_layer_id(), id);
    }

    #[test]
    fn test_visibility() {
        let mut stack = LayerStack::new(256, 256);
        stack.set_visibility(0, false);
        assert!(!stack.layer(0).unwrap().visible);
    }

    #[test]
    fn test_composite() {
        let mut stack = LayerStack::new(4, 4);

        // Paint red on background
        stack
            .active_layer_mut()
            .unwrap()
            .surface
            .surface_mut()
            .clear([1.0, 0.0, 0.0, 1.0]);

        // Add layer and paint blue
        stack.add_layer("Blue".to_string()).unwrap();
        stack
            .active_layer_mut()
            .unwrap()
            .surface
            .surface_mut()
            .clear([0.0, 0.0, 0.5, 0.5]);

        stack.composite();

        // Composite should show blue blended over red
        let pixel = stack
            .composited_surface()
            .surface()
            .get_pixel(0, 0)
            .unwrap();
        // Blue at 0.5 alpha over red at 1.0 alpha:
        // r = 0.0 + 1.0 * (1 - 0.5) = 0.5
        // b = 0.5 (associated) + 0.0 * (1 - 0.5) = 0.5
        assert!((pixel[0] - 0.5).abs() < 0.01);
        assert!((pixel[2] - 0.5).abs() < 0.01);
    }

    /// A translucent stroke keeps its color however many times it is composited.
    #[test]
    fn translucent_strokes_keep_their_color() {
        let mut stack = LayerStack::new(8, 8);
        let surface = &mut stack.active_layer_mut().unwrap().surface;
        surface
            .surface_mut()
            .blend_pixel(1, 1, [1.0, 0.5, 0.0, 1.0], 0.25);
        stack.composite();
        let pixel = stack
            .composited_surface()
            .surface()
            .get_pixel(1, 1)
            .unwrap();
        assert_eq!(pixel, [0.25, 0.125, 0.0, 0.25]);
        assert_eq!(stack.sample_color(1, 1, true), Some([1.0, 0.5, 0.0]));
        assert_eq!(stack.sample_color(1, 1, false), Some([1.0, 0.5, 0.0]));
    }

    #[test]
    fn composite_changes_report_only_rewritten_tiles_to_each_reader() {
        let mut stack = LayerStack::new(DEFAULT_TILE_SIZE * 2, DEFAULT_TILE_SIZE * 2);
        stack.composite();
        let (all, start) = stack.composite_changes(0);
        assert_eq!(all.len(), 4);
        assert!(stack.composite_changes(start).0.is_empty());
        stack.clear_layer_dirty_flags();
        let surface = &mut stack.layer_mut_for_paint(0).unwrap().surface;
        surface
            .surface_mut()
            .set_pixel(DEFAULT_TILE_SIZE, 3, [1.0; 4]);
        surface.mark_dirty(DEFAULT_TILE_SIZE, 3);
        stack.composite_dirty();
        for _ in 0..2 {
            assert_eq!(stack.composite_changes(start).0, [(1, 0)]);
        }
        let (_, end) = stack.composite_changes(start);
        assert!(stack.composite_changes(end).0.is_empty());
        // A restored stack is newer than anything seen before it.
        let restored = stack.document().restore().unwrap();
        assert_eq!(restored.composite_changes(end).0.len(), 4);
    }

    #[test]
    fn test_layer_info() {
        let mut stack = LayerStack::new(256, 256);
        stack.add_layer("Layer 1".to_string()).unwrap();
        let info = stack.layer_info();
        assert_eq!(info.len(), 2);
        assert_eq!(info[0].name, "Background");
        assert!(!info[0].is_active);
        assert_eq!(info[1].name, "Layer 1");
        assert!(info[1].is_active);
    }

    #[test]
    fn test_auto_name() {
        let mut stack = LayerStack::new(256, 256);
        let id = stack.add_layer(String::new()).unwrap();
        assert_eq!(stack.layer(id).unwrap().name, format!("Layer {}", id));
    }

    #[test]
    fn test_reorder() {
        let mut stack = LayerStack::new(256, 256);
        let id1 = stack.add_layer("A".to_string()).unwrap();
        let id2 = stack.add_layer("B".to_string()).unwrap();
        // Order: Background(0), A(id1), B(id2)
        // Move B to index 0 (bottom)
        stack.reorder(id2, 0);
        let info = stack.layer_info();
        assert_eq!(info[0].id, id2);
        assert_eq!(info[1].id, 0);
        assert_eq!(info[2].id, id1);
    }
}
