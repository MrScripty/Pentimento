//! Mesh painting system for Bevy integration
//!
//! This module connects MeshPaintEvent messages to mesh painting surfaces
//! and handles GPU texture upload for painted meshes.

use bevy::asset::RenderAssetUsages;
use bevy::prelude::*;
use bevy::render::render_resource::{Extent3d, TextureDimension, TextureFormat, TextureUsages};
use std::collections::{HashMap, HashSet};

use painting::BrushPreset;
use painting::mesh_surface::{MeshPtexSurface, MeshUvSurface};
use painting::plane::Plane;
use painting::types::{BlendMode, MeshHit, MeshStorageMode};
use painting::uv_layers::UvPaintTarget;
use painting::{
    BrushEffect, ChangedBlock, LayerBlend, StrokePaint, StrokeStyle, SurfaceAtlas, SurfaceBrush,
    SurfaceDab, SurfacePoint, SurfaceStroke, SurfaceTracker, mirrored_dabs,
};
use std::sync::Arc;

use crate::asset_changes::Changes;
use crate::mesh_paint_mode::{MeshPaintEvent, PaintableMesh};
use crate::mesh_uv_history::{UvEntry, UvHistory};
use crate::paint_tools::PressAction;
use crate::painting_system::{DirtyTileUpload, DirtyTileUploadBuffer};
use crate::surface_cache::SurfaceCache;

struct UvProjectionPreview {
    mesh_id: u32,
    layer: u32,
    target: UvPaintTarget,
    pixels: Vec<[f32; 4]>,
}

/// What the held tool does along a stroke.
#[derive(Clone, Copy, Debug, Default)]
struct StrokeSetup {
    effect: BrushEffect,
    blend: LayerBlend,
    symmetry: [bool; 3],
    /// World direction in which an unturned tip lies.
    axis: Vec3,
    source: Option<SurfacePoint>,
    /// Colour, material or both.
    channels: PaintChannels,
}

/// What a stroke lays down.
#[derive(Clone, Copy, Debug)]
pub(crate) struct PaintChannels {
    pub color: bool,
    pub material: painting::MaterialPaint,
    /// Height in world units.
    pub height: Option<painting::HeightPaint>,
}
impl PaintChannels {
    /// Height as a length in an object's own units.
    pub(crate) fn on_object(mut self, linear: Mat3) -> Self {
        let scale = linear.determinant().abs().cbrt();
        if let Some(paint) = &mut self.height {
            paint.height = if scale > 0.0 {
                paint.height / scale
            } else {
                0.0
            };
        }
        self
    }
}

impl Default for PaintChannels {
    fn default() -> Self {
        Self {
            color: true,
            material: painting::MaterialPaint::default(),
            height: None,
        }
    }
}

struct ActiveMeshStroke {
    entity: Entity,
    mesh_id: u32,
    /// The stroke's own paint and what it covers; unused by per-face storage.
    paint: StrokePaint,
    dimensions: (u32, u32),
    before_bound: bool,
    layer: Option<u32>,
    target: UvPaintTarget,
    preset: BrushPreset,
    path: SurfaceStroke,
    /// Where a clone stroke copies from.
    source: Option<SurfaceTracker>,
    symmetry: [bool; 3],
    /// Object geometry for the whole stroke; edits to it end the stroke.
    surface: Option<(Arc<SurfaceAtlas>, Mat3)>,
    color: [f32; 4],
    blend: BlendMode,
}

/// The paint of an object with everything that can rest.
pub(crate) struct AwakePaint {
    pub layers: painting::uv_layers::UvLayersDocument,
    pub surface: Plane<[f32; 4]>,
    shown: Option<Plane<u8>>,
}
impl AwakePaint {
    /// Make the small form of everything. Returns whether the surface for brushes holds
    /// the active layer, which then need not be kept twice.
    pub(crate) fn pack(&self) -> bool {
        self.layers.pack();
        self.shown.iter().for_each(Plane::pack);
        let mut layers = self.layers.layers.iter();
        let active = layers.find(|l| l.meta.id == self.layers.active_layer);
        let shares = active.is_some_and(|l| {
            l.meta.paint_target == UvPaintTarget::Color
                && (l.pixels.shares(&self.surface)
                    || painting::uv_layers::same_uv_pixels(&l.pixels, &self.surface))
        });
        if !shares {
            self.surface.pack();
        }
        shares
    }
}

#[derive(Clone, PartialEq, Eq)]
struct MeshOwner {
    entity: Entity,
    mesh: bevy::asset::AssetId<Mesh>,
    storage: MeshStorageMode,
    image: bevy::asset::AssetId<Image>,
}

/// The picture that an object shows its paint with, and its own one below the paint.
type PicturesOf = (
    bevy::asset::AssetId<Image>,
    Option<bevy::asset::AssetId<Image>>,
);

/// Resource holding painting surfaces for each paintable mesh
#[derive(Resource)]
pub struct MeshPaintingResource {
    /// UV-based surfaces indexed by mesh_id
    uv_surfaces: HashMap<u32, MeshUvSurface>,
    pub(crate) uv_layers: HashMap<u32, painting::uv_layers::UvLayers>,
    pub(crate) shared_display_bytes: HashMap<u32, Plane<u8>>,
    pub(crate) shared_original_bytes: HashMap<u32, Option<Plane<u8>>>,
    /// Ptex-based surfaces indexed by mesh_id
    ptex_surfaces: HashMap<u32, MeshPtexSurface>,
    /// Current brush color
    pub brush_color: [f32; 4],
    /// Current brush preset
    pub brush_preset: BrushPreset,
    /// Current blend mode
    pub blend_mode: BlendMode,
    active_stroke: Option<ActiveMeshStroke>,
    projection_preview: Option<UvProjectionPreview>,
    history: UvHistory,
    owners: HashMap<u32, MeshOwner>,
    installed_owners: HashMap<u32, (MeshOwner, Option<bevy::asset::AssetId<Image>>)>,
    blocked: HashSet<u32>,
    mesh_tick: Option<bevy::ecs::change_detection::Tick>,
    image_tick: Option<bevy::ecs::change_detection::Tick>,
    /// The pictures of each object that were last compared.
    compared: HashMap<u32, PicturesOf>,
    /// Objects whose layers were compared with everything since something else than the
    /// painting tools could reach their pixels.
    settled: HashSet<u32>,
    image_conflicts: HashSet<u32>,
    display_bound: HashMap<u32, bool>,
    /// A texel of each object where paint was last seen, to look there first.
    painted_texel: HashMap<u32, usize>,
    /// Mesh contents that each object's undo history was painted on.
    painted_geometry: HashMap<u32, u64>,
    surface_brush: SurfaceBrush,
    /// Most memory all undo steps may hold together.
    pub(crate) history_limit: usize,
}

impl Default for MeshPaintingResource {
    fn default() -> Self {
        Self::new()
    }
}

impl MeshPaintingResource {
    pub(crate) fn restore_uv_surface(&mut self, surface: MeshUvSurface) {
        self.settled.remove(&surface.mesh_id);
        self.uv_surfaces.insert(surface.mesh_id, surface);
    }
    /// Create a new mesh painting resource.
    pub fn new() -> Self {
        Self {
            uv_surfaces: HashMap::new(),
            uv_layers: HashMap::new(),
            shared_display_bytes: HashMap::new(),
            shared_original_bytes: HashMap::new(),
            ptex_surfaces: HashMap::new(),
            brush_color: [0.0, 0.0, 0.0, 1.0],
            brush_preset: BrushPreset::default(),
            blend_mode: BlendMode::Normal,
            active_stroke: None,
            projection_preview: None,
            history: UvHistory::default(),
            owners: HashMap::new(),
            installed_owners: HashMap::new(),
            blocked: HashSet::new(),
            mesh_tick: None,
            image_tick: None,
            compared: HashMap::new(),
            settled: HashSet::new(),
            image_conflicts: HashSet::new(),
            display_bound: HashMap::new(),
            painted_texel: HashMap::new(),
            painted_geometry: HashMap::new(),
            surface_brush: SurfaceBrush::default(),
            history_limit: crate::mesh_uv_history::MAX_HISTORY_BYTES,
        }
    }

    /// Get or create a UV surface for a mesh.
    pub fn get_or_create_uv_surface(
        &mut self,
        mesh_id: u32,
        width: u32,
        height: u32,
    ) -> &mut MeshUvSurface {
        self.invalidate_mesh(mesh_id);
        self.uv_surfaces
            .entry(mesh_id)
            .or_insert_with(|| MeshUvSurface::new(mesh_id, width, height, 2))
    }

    /// Get or create a Ptex surface for a mesh.
    pub fn get_or_create_ptex_surface(
        &mut self,
        mesh_id: u32,
        face_resolution: u32,
    ) -> &mut MeshPtexSurface {
        self.ptex_surfaces
            .entry(mesh_id)
            .or_insert_with(|| MeshPtexSurface::new(mesh_id, face_resolution))
    }

    /// Get a UV surface by mesh_id.
    pub fn get_uv_surface(&self, mesh_id: u32) -> Option<&MeshUvSurface> {
        self.uv_surfaces.get(&mesh_id)
    }

    /// Get a mutable UV surface by mesh_id.
    pub fn get_uv_surface_mut(&mut self, mesh_id: u32) -> Option<&mut MeshUvSurface> {
        self.invalidate_mesh(mesh_id);
        self.uv_surfaces.get_mut(&mesh_id)
    }
    fn invalidate_mesh(&mut self, id: u32) {
        self.settled.remove(&id);
        if self
            .projection_preview
            .as_ref()
            .is_some_and(|p| p.mesh_id == id)
        {
            self.projection_preview = None;
            self.image_conflicts.insert(id);
            self.blocked.insert(id);
        }
        if let Some(layers) = self.uv_layers.get_mut(&id) {
            layers.clear_history();
        }
        self.history.clear_mesh(id);
        if self.active_stroke.as_ref().is_some_and(|s| s.mesh_id == id) {
            self.active_stroke = None;
        }
        self.display_bound.remove(&id);
    }

    pub(crate) fn record_installed_owner(
        &mut self,
        id: u32,
        entity: Entity,
        mesh: bevy::asset::AssetId<Mesh>,
        storage: MeshStorageMode,
        image: bevy::asset::AssetId<Image>,
        original: Option<bevy::asset::AssetId<Image>>,
    ) {
        self.installed_owners.entry(id).or_insert((
            MeshOwner {
                entity,
                mesh,
                storage,
                image,
            },
            original,
        ));
    }
    /// Ids under which paint storage was ever installed and not dropped.
    pub(crate) fn installed_ids(&self) -> impl Iterator<Item = u32> + '_ {
        self.installed_owners.keys().copied()
    }
    /// Drop everything known about an object's storage before it is replaced.
    pub(crate) fn forget_owner(&mut self, id: u32) {
        self.invalidate_mesh(id);
        self.installed_owners.remove(&id);
        self.owners.remove(&id);
        self.uv_layers.remove(&id);
        self.uv_surfaces.remove(&id);
    }
    pub(crate) fn verified_installed_owner(
        &self,
        id: u32,
        entity: Entity,
        mesh: bevy::asset::AssetId<Mesh>,
        storage: MeshStorageMode,
        image: bevy::asset::AssetId<Image>,
        original: Option<bevy::asset::AssetId<Image>>,
    ) -> bool {
        self.installed_owners.get(&id)
            == Some(&(
                MeshOwner {
                    entity,
                    mesh,
                    storage,
                    image,
                },
                original,
            ))
    }
    pub(crate) fn accept_layer_migration(&mut self, id: u32) {
        self.image_conflicts.remove(&id);
        self.blocked.remove(&id);
        self.history.clear_mesh(id);
    }
    pub fn uv_layers(&self, id: u32) -> Option<&painting::uv_layers::UvLayers> {
        self.uv_layers.get(&id)
    }
    /// New work on an object replaces what could be redone on it.
    fn discard_uv_redo(&mut self, id: u32) {
        self.history.redo.retain(|e| e.mesh_id != id);
        if let Some(layers) = self.uv_layers.get_mut(&id) {
            layers.clear_redo();
        }
    }
    /// Forget the oldest steps while there are too many or they take too much. The last
    /// one stays, however large.
    fn trim_shared_history(&mut self, keep: u32) {
        let steps = |r: &Self| {
            let layers = r.uv_layers.values();
            let layers = layers.map(|l| l.undo_count() + l.redo_count());
            r.history.undo.len() + r.history.redo.len() + layers.sum::<usize>()
        };
        while steps(self) > 128 || steps(self) > 1 && self.history_bytes() > self.history_limit {
            if self.history.undo.pop_front().is_some() || self.history.redo.pop_front().is_some() {
                self.history.evicted_strokes += 1;
                continue;
            }
            let other = self.uv_layers.iter().find_map(|(&id, l)| {
                (id != keep && l.undo_count() + l.redo_count() > 0).then_some(id)
            });
            let id = other.unwrap_or(keep);
            if !self
                .uv_layers
                .get_mut(&id)
                .is_some_and(|l| l.evict_oldest())
            {
                break;
            }
        }
    }
    pub(crate) fn sync_active_layer(&mut self, id: u32) {
        let Some(layers) = self.uv_layers.get(&id) else {
            return;
        };
        let surface = self.uv_surfaces.get_mut(&id).unwrap();
        layers.active().show_on(surface.atlas.surface_mut());
        let (w, h) = surface.dimensions();
        surface.atlas.mark_region_dirty(0, 0, w, h);
    }
    /// Show an undone or redone stroke, touching only its own texels. Returns
    /// false when the step changed more than that.
    fn sync_exchanged_texels(&mut self, id: u32) -> bool {
        let Some(layers) = self.uv_layers.get(&id) else {
            return false;
        };
        let (Some(spans), Some(surface)) = (layers.exchanged(), self.uv_surfaces.get_mut(&id))
        else {
            return false;
        };
        let active = layers.active();
        let width = surface.dimensions().0;
        for &(start, end) in spans {
            let pixels = &mut surface.atlas.surface_mut().pixels_mut()[start..end];
            for (i, p) in (start..end).zip(pixels) {
                *p = active.working_pixel(i);
            }
            // Spans follow texel order, so a long one can run over several rows.
            let mut at = start as u32;
            while at < end as u32 {
                let next = ((at / width + 1) * width).min(end as u32);
                surface
                    .atlas
                    .mark_region_dirty(at % width, at / width, next - at, 1);
                at = next;
            }
        }
        true
    }
    /// Bring an object's paint along to some texels, and show only these again.
    /// `original` is the object's own texture below it, if that was moved, too.
    #[cfg(feature = "mesh_editing")]
    pub(crate) fn move_texels(
        &mut self,
        id: u32,
        moves: &[(u32, Vec2)],
        original: Option<(bevy::asset::AssetId<Image>, Vec<u8>)>,
    ) {
        self.invalidate_mesh(id);
        let layers = self.uv_layers.get_mut(&id);
        let (Some(layers), Some(surface)) = (layers, self.uv_surfaces.get_mut(&id)) else {
            return;
        };
        layers.move_texels(moves);
        let (active, width) = (layers.active(), surface.dimensions().0);
        for (texel, _) in moves {
            let pixels = surface.atlas.surface_mut().pixels_mut();
            pixels[*texel as usize] = active.working_pixel(*texel as usize);
            surface.atlas.mark_dirty(texel % width, texel / width);
        }
        if let Some((image, bytes)) = original {
            if let Some((_, own)) = self.installed_owners.get_mut(&id) {
                *own = Some(image);
            }
            self.shared_original_bytes.insert(id, Some(bytes.into()));
        }
    }
    /// Whether a live layer must wait before it changes under the user's hand.
    pub(crate) fn is_busy_with(&self, id: u32, layer: u32) -> bool {
        let active = self
            .uv_layers
            .get(&id)
            .is_some_and(|l| l.document().active_layer == layer);
        let previewed = self.projection_preview.as_ref();
        active && (self.stroke_on(id).is_some() || previewed.is_some_and(|p| p.mesh_id == id))
    }
    /// Rectangles of an object's texture that are not shown yet.
    pub(crate) fn changed_regions(&self, id: u32) -> Vec<Region> {
        let Some(surface) = self.uv_surfaces.get(&id) else {
            return Vec::new();
        };
        let tiles = surface.atlas.dirty_tiles();
        tiles.map(|t| surface.atlas.get_tile_bounds(t)).collect()
    }
    /// Lay a finished result into a live layer and show it.
    pub(crate) fn lay_live(&mut self, id: u32, layer: u32, planes: painting::LivePlanes) -> bool {
        let region = planes.region;
        let laid = self
            .uv_layers
            .get_mut(&id)
            .is_some_and(|layers| layers.lay(layer, planes));
        if laid {
            let active = self.uv_layers[&id].active();
            if active.meta.id == layer && active.meta.paint_target == UvPaintTarget::Color {
                self.sync_active_layer(id);
            } else {
                self.show_region(id, region);
            }
        }
        laid
    }
    /// Whether an object shows everything that it is painted with, and nothing is
    /// under way on it.
    pub(crate) fn is_at_rest(&self, id: u32) -> bool {
        let shown = self
            .uv_surfaces
            .get(&id)
            .is_some_and(|s| !s.has_dirty_tiles());
        shown
            && self.stroke_on(id).is_none()
            && !self.preview_owned(id)
            && !self.blocked.contains(&id)
    }
    /// Lay a result into a live layer whose look was prepared elsewhere.
    pub(crate) fn lay_shown(
        &mut self,
        id: u32,
        layer: u32,
        planes: painting::LivePlanes,
        witness: Option<Vec<u8>>,
        spare: &painting::spare::Spare,
    ) -> bool {
        let laid = self
            .uv_layers
            .get_mut(&id)
            .is_some_and(|layers| layers.lay_from(layer, planes, spare));
        if !laid {
            return false;
        }
        if let Some(witness) = witness
            && let Some(old) = self.shared_display_bytes.insert(id, witness.into())
            && let Some(old) = old.into_spare()
        {
            spare.keep_byte(old);
        }
        let active = self.uv_layers[&id].active();
        if active.meta.id == layer
            && active.meta.paint_target == UvPaintTarget::Color
            && let Some(surface) = self.uv_surfaces.get_mut(&id)
        {
            active.show_on(surface.atlas.surface_mut());
        }
        true
    }
    /// Whether any of an object's paint lies open in memory.
    pub(crate) fn is_awake(&self, id: u32) -> bool {
        let layers = self.uv_layers.get(&id);
        let surface = self.uv_surfaces.get(&id).map(|s| s.atlas.surface());
        let shown = self.shared_display_bytes.get(&id);
        layers.is_some_and(|l| l.document().is_open())
            || surface.is_some_and(|s| s.plane().is_none_or(Plane::is_open))
            || shown.is_some_and(Plane::is_open)
    }
    /// The paint of an object for a thread that makes its small form, if any of it lies
    /// open.
    pub(crate) fn awake(&mut self, id: u32) -> Option<AwakePaint> {
        if !self.is_awake(id) {
            return None;
        }
        let surface = self.uv_surfaces.get_mut(&id)?.atlas.surface_mut();
        Some(AwakePaint {
            layers: self.uv_layers.get(&id)?.document().clone(),
            surface: surface.as_plane(),
            shown: self.shared_display_bytes.get(&id).cloned(),
        })
    }
    /// Keep only the small form of an object's paint. `shares` says that the surface for
    /// brushes holds the active layer.
    pub(crate) fn rest(&mut self, id: u32, shares: bool) {
        let Some(layers) = self.uv_layers.get_mut(&id) else {
            return;
        };
        layers.rest();
        if let Some(surface) = self.uv_surfaces.get_mut(&id) {
            let surface = surface.atlas.surface_mut();
            match shares {
                true => layers.active().show_on(surface),
                false => surface.rest(),
            }
        }
        if let Some(shown) = self.shared_display_bytes.get_mut(&id) {
            shown.rest();
        }
    }
    /// The pixels that the next stroke on an object would have to copy first.
    pub(crate) fn pixels_to_own(&self, id: u32) -> Option<Plane<[f32; 4]>> {
        let active = self.uv_layers.get(&id)?.active();
        let shown = self.uv_surfaces.get(&id)?.atlas.surface().plane()?;
        let takes_paint = active.meta.paint_target == UvPaintTarget::Color && !active.is_filled();
        (takes_paint && shown.shares(&active.pixels)).then(|| shown.clone())
    }
    /// Give the surface for brushes pixels of its own, which are those it shows, so that
    /// the first stroke need not wait for them.
    pub(crate) fn own_pixels(&mut self, id: u32, of: &Plane<[f32; 4]>, pixels: Vec<[f32; 4]>) {
        if let Some(surface) = self.uv_surfaces.get_mut(&id) {
            let surface = surface.atlas.surface_mut();
            if surface.plane().is_some_and(|plane| plane.shares(of)) {
                surface.swap_pixels(pixels);
            }
        }
    }
    fn show_region(&mut self, id: u32, (x, y, width, height): Region) {
        if let Some(surface) = self.uv_surfaces.get_mut(&id) {
            surface.atlas.mark_region_dirty(x, y, width, height);
        }
    }
    /// Set what fills a layer, as one undoable step. The layer shows it once it is
    /// worked out.
    pub(crate) fn set_live_layer(
        &mut self,
        id: u32,
        layer: u32,
        live: painting::LiveLayer,
        run: u64,
    ) -> Result<bool, String> {
        if self.has_active_stroke() || self.has_projection_preview() || self.blocked.contains(&id) {
            return Err("Finish the UV transaction or reopen its conflicted owner".into());
        }
        let layers = self
            .uv_layers
            .get_mut(&id)
            .ok_or("Enable UV layers first")?;
        let has_mask = |layers: &painting::uv_layers::UvLayers| {
            let mut all = layers.document().layers.iter();
            all.any(|l| l.meta.id == layer && l.live_mask.is_some())
        };
        let before = has_mask(layers);
        let op = painting::uv_layers::UvLayerOp::SetLive {
            id: layer,
            live,
            run,
        };
        let changed = layers.edit(op)?;
        let unmasked = before && !has_mask(layers);
        let (width, height) = (layers.document().width, layers.document().height);
        if changed {
            self.discard_uv_redo(id);
            self.trim_shared_history(id);
        }
        if unmasked {
            self.show_region(id, (0, 0, width, height));
        }
        Ok(changed)
    }
    /// Rework the active layer, or its mask when that is being painted, as one
    /// undoable step.
    pub(crate) fn edit_layer_pixels(
        &mut self,
        id: u32,
        change: impl FnOnce(&mut [[f32; 4]], u32, u32),
    ) -> Result<bool, String> {
        self.edit_layer(id, |layers| layers.edit_pixels(change))
    }
    /// Take height off layers or give it back, away from the paint's own history.
    pub(crate) fn change_height(
        &mut self,
        id: u32,
        change: impl FnOnce(&mut painting::uv_layers::UvLayers) -> Result<(), String>,
    ) -> Result<(), String> {
        if self.has_active_stroke() || self.has_projection_preview() || self.blocked.contains(&id) {
            return Err("Finish or cancel the stroke or projection preview first".into());
        }
        let layers = self.uv_layers.get_mut(&id);
        change(layers.ok_or("This object's paint has no layers")?)?;
        self.history.clear_mesh(id);
        self.sync_active_layer(id);
        Ok(())
    }
    /// Rework the height of the active layer as one undoable step.
    pub(crate) fn edit_layer_height(
        &mut self,
        id: u32,
        change: impl FnOnce(&mut [f32], &painting::uv_layers::UvLayerDocument),
    ) -> Result<bool, String> {
        self.edit_layer(id, |layers| layers.edit_height(change))
    }
    fn edit_layer(
        &mut self,
        id: u32,
        change: impl FnOnce(&mut painting::uv_layers::UvLayers) -> Result<bool, String>,
    ) -> Result<bool, String> {
        if self.has_active_stroke() || self.has_projection_preview() || self.blocked.contains(&id) {
            return Err("Finish or cancel the stroke or projection preview first".into());
        }
        let changed = change(
            self.uv_layers
                .get_mut(&id)
                .ok_or("This object's paint has no layers")?,
        )?;
        if changed {
            self.discard_uv_redo(id);
            self.trim_shared_history(id);
            self.sync_active_layer(id);
        }
        Ok(changed)
    }
    pub(crate) fn edit_uv_layer(
        &mut self,
        id: u32,
        op: painting::uv_layers::UvLayerOp,
    ) -> Result<bool, String> {
        if self.has_active_stroke() || self.has_projection_preview() || self.blocked.contains(&id) {
            return Err("Finish the UV transaction or reopen its conflicted owner".into());
        }
        let authoring = !matches!(
            &op,
            painting::uv_layers::UvLayerOp::Select(_)
                | painting::uv_layers::UvLayerOp::PaintTarget(_, _)
        );
        let changed = self
            .uv_layers
            .get_mut(&id)
            .ok_or("Enable UV layers first")?
            .edit(op)?;
        if changed && authoring {
            self.discard_uv_redo(id);
        }
        if changed {
            self.trim_shared_history(id);
            self.sync_active_layer(id);
        }
        Ok(changed)
    }
    pub(crate) fn project_uv_layer(
        &mut self,
        id: u32,
        pixels: &[[f32; 4]],
    ) -> Result<bool, String> {
        if self.has_active_stroke() || self.has_projection_preview() || self.blocked.contains(&id) {
            return Err("UV projection target is active or conflicted".into());
        }
        let changed = self
            .uv_layers
            .get_mut(&id)
            .ok_or("Enable UV layers first")?
            .project(pixels)?;
        if changed {
            self.discard_uv_redo(id);
        }
        if changed {
            self.trim_shared_history(id);
            self.sync_active_layer(id);
        }
        Ok(changed)
    }
    pub(crate) fn has_projection_preview(&self) -> bool {
        self.projection_preview.is_some()
    }
    pub(crate) fn preview_owned(&self, id: u32) -> bool {
        self.projection_preview
            .as_ref()
            .is_some_and(|p| p.mesh_id == id)
            && self.preview_valid()
    }
    pub(crate) fn preview_valid(&self) -> bool {
        self.projection_preview.as_ref().is_some_and(|p| {
            !self.blocked.contains(&p.mesh_id)
                && self.uv_layers.get(&p.mesh_id).is_some_and(|l| {
                    l.document().active_layer == p.layer
                        && l.active().meta.paint_target == p.target
                        && l.paintable().is_ok()
                })
                && self.uv_surfaces.get(&p.mesh_id).is_some_and(|s| {
                    painting::uv_layers::same_uv_pixels(s.atlas.surface().pixels(), &p.pixels)
                })
        })
    }
    pub(crate) fn begin_projection_preview(&mut self, id: u32) -> Result<(), String> {
        if self.has_active_stroke() || self.has_projection_preview() || self.blocked.contains(&id) {
            return Err("UV preview target is active or conflicted".into());
        }
        let layers = self.uv_layers.get(&id).ok_or("Enable UV layers first")?;
        layers.paintable()?;
        if layers.active().pixels.len() * 16 > painting::uv_layers::UV_PENDING_BYTES {
            return Err(
                "This texture is too large for a live projection preview. Choose a smaller size."
                    .into(),
            );
        }
        self.projection_preview = Some(UvProjectionPreview {
            mesh_id: id,
            layer: layers.document().active_layer,
            target: layers.active().meta.paint_target,
            pixels: layers.active().working_pixels(),
        });
        Ok(())
    }
    pub(crate) fn update_projection_preview(
        &mut self,
        id: u32,
        source: &[[f32; 4]],
    ) -> Result<(), String> {
        if !self.preview_valid() {
            return Err("UV preview owner changed outside its transaction".into());
        }
        let layers = self.uv_layers.get(&id).ok_or("Missing UV preview layer")?;
        if !painting::uv_layers::valid_uv_pixels(source, layers.active().pixels.len()) {
            return Err("Invalid UV projection preview pixels".into());
        }
        let preview = self.projection_preview.as_mut().unwrap();
        if preview.mesh_id != id {
            return Err("UV preview receiver changed".into());
        }
        preview.pixels = layers.projected_workspace(source)?;
        let surface = self.uv_surfaces.get_mut(&id).unwrap();
        surface
            .atlas
            .surface_mut()
            .pixels_mut()
            .copy_from_slice(&preview.pixels);
        let (w, h) = surface.dimensions();
        surface.atlas.mark_region_dirty(0, 0, w, h);
        Ok(())
    }
    pub(crate) fn cancel_projection_preview(&mut self) {
        // Restore our workspace only while its exact bytes are still owned.
        let valid = self.preview_valid();
        if let Some(p) = self.projection_preview.take() {
            if valid {
                self.sync_active_layer(p.mesh_id);
            }
        }
    }
    pub(crate) fn commit_projection_preview(&mut self) -> Result<bool, String> {
        if !self.preview_valid() {
            return Err("UV preview target is conflicted".into());
        }
        let p = self.projection_preview.take().unwrap();
        let result = self
            .uv_layers
            .get_mut(&p.mesh_id)
            .unwrap()
            .paint_on(p.layer, p.target, p.pixels);
        if result.as_ref().is_ok_and(|v| *v) {
            self.discard_uv_redo(p.mesh_id);
            self.trim_shared_history(p.mesh_id);
        }
        self.sync_active_layer(p.mesh_id);
        result
    }
    pub(crate) fn shared_id_for_entity(&self, entity: Entity) -> Option<u32> {
        self.owners.iter().find_map(|(&id, o)| {
            (o.entity == entity && self.uv_layers.contains_key(&id)).then_some(id)
        })
    }

    /// Get a Ptex surface by mesh_id.
    pub fn get_ptex_surface(&self, mesh_id: u32) -> Option<&MeshPtexSurface> {
        self.ptex_surfaces.get(&mesh_id)
    }

    /// Get a mutable Ptex surface by mesh_id.
    pub fn get_ptex_surface_mut(&mut self, mesh_id: u32) -> Option<&mut MeshPtexSurface> {
        self.ptex_surfaces.get_mut(&mesh_id)
    }

    /// Set brush color.
    pub fn set_brush_color(&mut self, color: [f32; 4]) {
        self.brush_color = color;
    }

    /// Set brush preset.
    pub fn set_brush_preset(&mut self, preset: BrushPreset) {
        self.brush_preset = preset;
    }

    /// Set blend mode.
    pub fn set_blend_mode(&mut self, mode: BlendMode) {
        self.blend_mode = mode;
    }
    /// Paint of a stroke in progress on one object.
    pub(crate) fn stroke_on(&self, id: u32) -> Option<&StrokePaint> {
        let stroke = self.active_stroke.as_ref()?;
        (stroke.mesh_id == id && stroke.dimensions != (0, 0)).then_some(&stroke.paint)
    }
    pub fn has_active_stroke(&self) -> bool {
        self.active_stroke.is_some()
    }
    /// Bytes of all layers, of the surfaces that brushes work on, and of the copies by
    /// which changes from outside are found.
    #[cfg(test)]
    pub(crate) fn memory(&self) -> [usize; 3] {
        let layers = self.uv_layers.values().map(|l| l.document().held());
        let surfaces = self.uv_surfaces.iter().map(|(id, s)| {
            let surface = s.atlas.surface();
            let active = self.uv_layers.get(id).map(|l| &l.active().pixels);
            match (surface.plane(), active) {
                (Some(plane), Some(active)) if plane.shares(active) => 0,
                (Some(plane), _) => plane.held(),
                (None, _) => surface.pixel_count() * 16,
            }
        });
        let shown = self.shared_display_bytes.values().map(Plane::held);
        let own = self
            .shared_original_bytes
            .values()
            .flatten()
            .map(Plane::held);
        [layers.sum(), surfaces.sum(), shown.chain(own).sum()]
    }
    /// Actual retained pixel snapshot bytes; live authoring surfaces are separate.
    pub fn history_bytes(&self) -> usize {
        self.history.bytes()
            + self
                .uv_layers
                .values()
                .map(|l| l.history_bytes())
                .sum::<usize>()
    }
    pub fn history_limit_bytes(&self) -> usize {
        self.history_limit
    }
    pub fn history_conflicted(&self, id: u32) -> bool {
        self.blocked.contains(&id)
    }
    pub fn pending_history_bytes(&self) -> usize {
        self.active_stroke.as_ref().map_or(0, |s| s.paint.bytes())
            + self
                .projection_preview
                .as_ref()
                .map_or(0, |p| p.pixels.len() * 16)
    }
    pub fn evicted_history_strokes(&self) -> usize {
        self.history.evicted_strokes + self.uv_layers.values().map(|l| l.evicted()).sum::<usize>()
    }
    pub fn undo_count(&self, id: u32) -> usize {
        self.uv_layers.get(&id).map_or_else(
            || self.history.undo.iter().filter(|e| e.mesh_id == id).count(),
            |l| l.undo_count(),
        )
    }
    pub fn redo_count(&self, id: u32) -> usize {
        self.uv_layers.get(&id).map_or_else(
            || self.history.redo.iter().filter(|e| e.mesh_id == id).count(),
            |l| l.redo_count(),
        )
    }
    fn undo(&mut self, id: u32) -> bool {
        self.exchange(id, false)
    }
    fn redo(&mut self, id: u32) -> bool {
        self.exchange(id, true)
    }
    fn exchange(&mut self, id: u32, redo: bool) -> bool {
        if self.has_active_stroke() || self.has_projection_preview() {
            return false;
        }
        if let Some(layers) = self.uv_layers.get_mut(&id) {
            let changed = layers.exchange(redo);
            if changed && !self.sync_exchanged_texels(id) {
                self.sync_active_layer(id);
            }
            return changed;
        }
        let stack = if redo {
            &self.history.redo
        } else {
            &self.history.undo
        };
        let Some(index) = stack.iter().rposition(|e| e.mesh_id == id) else {
            return false;
        };
        let Some(surface) = self.uv_surfaces.get_mut(&id) else {
            return false;
        };
        if !stack[index].exchange(&mut surface.atlas, redo) {
            self.history.clear_mesh(id);
            return false;
        }
        let entry = if redo {
            self.history.redo.remove(index)
        } else {
            self.history.undo.remove(index)
        }
        .unwrap();
        self.display_bound.insert(
            id,
            if redo {
                entry.after_bound
            } else {
                entry.before_bound
            },
        );
        if redo {
            self.history.undo.push_back(entry);
        } else {
            self.history.redo.push_back(entry);
        }
        true
    }
    /// How a stroke on an object's active layer behaves.
    fn stroke_style(&self, id: u32, setup: &StrokeSetup) -> StrokeStyle {
        let on_color = |l: &&painting::uv_layers::UvLayers| {
            l.active().meta.paint_target == UvPaintTarget::Color
        };
        let layer = self.uv_layers.get(&id).filter(on_color);
        // Masks and paint without layers have no material.
        let channels = layer.map_or_else(PaintChannels::default, |_| setup.channels);
        StrokeStyle {
            effect: if self.blend_mode == BlendMode::Erase {
                BrushEffect::Erase
            } else {
                setup.effect
            },
            opacity: self.brush_preset.opacity,
            blend: setup.blend,
            alpha_lock: layer.is_some_and(|l| l.active().meta.alpha_lock),
            color: channels.color,
            material: channels.material,
            height: channels.height,
        }
    }
    fn begin(
        &mut self,
        entity: Entity,
        paintable: &PaintableMesh,
        before_bound: bool,
        setup: StrokeSetup,
    ) -> bool {
        let id = paintable.mesh_id;
        let layers = self.uv_layers.get(&id);
        if self.has_active_stroke()
            || self.has_projection_preview()
            || self.blocked.contains(&id)
            || layers.is_some_and(|l| l.paintable().is_err())
        {
            return false;
        }
        let style = self.stroke_style(id, &setup);
        if layers.is_some_and(|l| l.admits(&style).is_err()) {
            return false;
        }
        let effect = style.effect;
        let target = layers.map_or(UvPaintTarget::Color, |l| l.active().meta.paint_target);
        let mut paint = StrokePaint::default();
        let dimensions = match paintable.storage_mode {
            MeshStorageMode::UvAtlas { resolution } => {
                let Some(surface) = self.uv_surfaces.get(&id) else {
                    return false;
                };
                if surface.dimensions() != resolution
                    // Layers check what is committed to them.
                    || layers.is_none() && !valid_pixels(surface.atlas.surface().pixels())
                {
                    return false;
                }
                paint.begin(style, resolution.0, resolution.1);
                resolution
            }
            MeshStorageMode::Ptex { .. } => (0, 0),
        };
        let color = if target == UvPaintTarget::Mask {
            let gray = painting::uv_layers::uv_luminance(self.brush_color);
            [gray, gray, gray, self.brush_color[3]]
        } else {
            self.brush_color
        };
        let mut preset = self.brush_preset.clone();
        preset.spacing = preset.spacing.min(effect.widest_spacing());
        self.active_stroke = Some(ActiveMeshStroke {
            entity,
            mesh_id: id,
            paint,
            dimensions,
            before_bound,
            layer: layers.map(|l| l.document().active_layer),
            preset,
            path: SurfaceStroke::new(setup.axis),
            source: setup
                .source
                .filter(|_| effect == BrushEffect::Clone)
                .map(|s| SurfaceTracker::new(s, setup.axis)),
            symmetry: setup.symmetry,
            surface: None,
            target,
            color,
            blend: self.blend_mode,
        });
        true
    }
    /// Why the stroke changed nothing, if the layer has no paint where it went.
    fn nothing_there(&self) -> Option<String> {
        let active = self.active_stroke.as_ref()?;
        if active.dimensions == (0, 0) || !active.paint.found_nothing() {
            return None;
        }
        let layer = self.uv_layers.get(&active.mesh_id)?.active();
        Some(format!(
            "\u{201c}{}\u{201d} has no paint here for this tool to change. Choose the layer that holds the paint.",
            layer.meta.name
        ))
    }
    fn finish(&mut self, cancel: bool) {
        if !cancel {
            self.settle_stroke();
        }
        let Some(mut active) = self.active_stroke.take() else {
            return;
        };
        let id = active.mesh_id;
        let Some(surface) = self.uv_surfaces.get_mut(&id) else {
            return;
        };
        if active.dimensions == (0, 0) {
            return;
        }
        if surface.dimensions() != active.dimensions {
            self.history.clear_mesh(id);
            return;
        }
        let style = *active.paint.style();
        let blocks = active.paint.finish();
        let restore = |surface: &mut MeshUvSurface| {
            for block in &blocks {
                block.restore(&mut surface.atlas);
            }
        };
        if cancel {
            restore(surface);
            self.display_bound.insert(id, active.before_bound);
            return;
        }
        if let Some(layer_id) = active.layer {
            let result = self.uv_layers.get_mut(&id).unwrap().paint_blocks(
                layer_id,
                active.target,
                surface.atlas.surface().pixels(),
                &blocks,
                &style,
            );
            match result {
                Ok(changed) => {
                    // A mask keeps one value of each color laid on it, and the
                    // working texels must show what the layer holds.
                    if active.target == UvPaintTarget::Mask {
                        let layer = self.uv_layers[&id].active();
                        let width = active.dimensions.0;
                        let pixels = surface.atlas.surface_mut().pixels_mut();
                        for block in &blocks {
                            for y in block.y..block.y + block.height {
                                let start = (y * width + block.x) as usize;
                                for i in start..start + block.width as usize {
                                    pixels[i] = layer.working_pixel(i);
                                }
                            }
                        }
                    }
                    if changed {
                        self.discard_uv_redo(id);
                        self.trim_shared_history(id);
                    }
                }
                Err(error) => {
                    warn!("3D stroke was not kept: {error}");
                    restore(surface);
                }
            }
            return;
        }
        if !valid_blocks(surface, &blocks) {
            restore(surface);
            self.display_bound.insert(id, active.before_bound);
            return;
        }
        let entry = UvEntry::capture(
            id,
            active.dimensions,
            blocks,
            surface.atlas.surface().pixels(),
            active.before_bound,
        );
        if entry.is_empty() {
            return;
        }
        self.discard_uv_redo(id);
        self.history.reserve(entry.bytes(), self.history_limit);
        self.display_bound.insert(id, true);
        self.history.undo.push_back(entry);
        self.trim_shared_history(id);
    }
}

fn valid_pixels(pixels: &[[f32; 4]]) -> bool {
    pixels
        .iter()
        .flatten()
        .all(|p| p.is_finite() && (0.0..=1.0).contains(p))
}
fn valid_blocks(surface: &MeshUvSurface, blocks: &[ChangedBlock]) -> bool {
    let (width, _) = surface.dimensions();
    let pixels = surface.atlas.surface().pixels();
    blocks.iter().all(|b| {
        (b.y..b.y + b.height).all(|y| {
            let start = (y * width + b.x) as usize;
            valid_pixels(&pixels[start..start + b.width as usize])
        })
    })
}

/// Component linking a PaintableMesh to its GPU texture.
#[derive(Component, Clone)]
pub struct MeshPaintTexture {
    /// Handle to the Bevy Image asset (composited paint + original)
    pub image_handle: Handle<Image>,
    /// Handle to original material texture (if any) for compositing
    pub original_texture: Option<Handle<Image>>,
    /// Original base color from material (for meshes without texture)
    pub original_base_color: [f32; 4],
    pub(crate) original_color_source: Color,
    /// Whether this needs full upload
    pub needs_full_upload: bool,
    /// Whether any paint has been applied (don't touch material until painting)
    pub has_paint: bool,
}

/// Plugin for mesh painting system.
pub struct MeshPaintingSystemPlugin;

impl Plugin for MeshPaintingSystemPlugin {
    fn build(&self, app: &mut App) {
        crate::asset_changes::follow::<Image>(app);
        crate::surface_cache::follow_changes(app);
        app.init_resource::<MeshPaintingResource>()
            .init_resource::<SurfaceCache>()
            .init_resource::<crate::live_layers::LiveLayers>()
            .init_resource::<crate::resting::Resting>()
            .init_resource::<crate::live_gpu::LiveCard>()
            .init_resource::<crate::live_pictures::LivePictures>()
            .init_resource::<crate::surface_shading::Abilities>()
            .init_resource::<crate::surface_shading::MadeShading>()
            .add_systems(
                Update,
                (
                    setup_mesh_paint_textures,
                    sync_mesh_paint_owners,
                    process_mesh_paint_events,
                    crate::live_layers::update_live_layers,
                    // Reads the same changed tiles, which the next one clears.
                    crate::material_paint::upload_painted_material,
                    crate::painted_relief::upload_painted_relief,
                    crate::surface_shading::show_shading,
                    crate::painted_height::show_displaced,
                    upload_mesh_dirty_tiles,
                    crate::resting::rest_objects,
                )
                    .chain(),
            );
    }
}

/// History must be invoked through the world boundary so geometry/owner edits are
/// observed before any pixels are exchanged. Rendering settles on the next Update.
pub fn undo_mesh_paint(world: &mut World, entity: Entity) -> bool {
    exchange_mesh_paint(world, entity, false)
}
pub fn redo_mesh_paint(world: &mut World, entity: Entity) -> bool {
    exchange_mesh_paint(world, entity, true)
}
fn exchange_mesh_paint(world: &mut World, entity: Entity, redo: bool) -> bool {
    sync_mesh_paint_owners(world);
    if world.resource::<MeshPaintingResource>().has_active_stroke() {
        return false;
    }
    let Some(p) = world.get::<PaintableMesh>(entity) else {
        return false;
    };
    let id = p.mesh_id;
    let Some(handle) = world.get::<MeshMaterial3d<StandardMaterial>>(entity) else {
        return false;
    };
    let Some(material) = world.resource::<Assets<StandardMaterial>>().get(&handle.0) else {
        return false;
    };
    if crate::uv_layer_scene::validate_display(world, entity, material).is_err() {
        world
            .resource_mut::<MeshPaintingResource>()
            .invalidate_mesh(id);
        return false;
    }
    let mut r = world.resource_mut::<MeshPaintingResource>();
    if r.blocked.contains(&id) {
        return false;
    }
    let changed = if redo { r.redo(id) } else { r.undo(id) };
    changed || crate::painted_height::exchange_bake(world, entity, redo)
}

/// Objects whose geometry or UVs no longer match their undo history. Bevy marks
/// all mesh assets changed together, so contents decide: adding or sculpting one
/// object must not discard paint history of another.
fn reshaped_meshes(world: &mut World, owners: &HashMap<u32, MeshOwner>) -> Vec<u32> {
    if world.get_resource::<Assets<Mesh>>().is_none() {
        return Vec::new();
    }
    let painted: Vec<_> = {
        let r = world.resource::<MeshPaintingResource>();
        owners
            .iter()
            .filter(|(id, _)| {
                r.undo_count(**id) + r.redo_count(**id) > 0
                    || r.active_stroke.as_ref().is_some_and(|s| s.mesh_id == **id)
            })
            .map(|(id, owner)| (*id, owner.mesh, r.painted_geometry.get(id).copied()))
            .collect()
    };
    world.init_resource::<SurfaceCache>();
    let current: Vec<_> = world.resource_scope(|world, mut cache: Mut<SurfaceCache>| {
        let meshes = world.resource_ref::<Assets<Mesh>>();
        painted
            .into_iter()
            .map(|(id, mesh, known)| (id, known, cache.contents(&meshes, mesh)))
            .collect()
    });
    let mut r = world.resource_mut::<MeshPaintingResource>();
    let mut reshaped = Vec::new();
    for (id, known, contents) in current {
        match (known, contents) {
            (Some(known), Some(contents)) if known == contents => {}
            // Layer metadata edits create history before any stroke has.
            (None, Some(contents)) => {
                r.painted_geometry.insert(id, contents);
            }
            _ => reshaped.push(id),
        }
    }
    reshaped
}

/// The pictures of an object whose bytes may have to be compared.
fn pictures_of(texture: &MeshPaintTexture) -> PicturesOf {
    let original = texture.original_texture.as_ref();
    (texture.image_handle.id(), original.map(|h| h.id()))
}

/// Whether nothing can have changed an object's pictures and pixels since they were last
/// compared.
pub(crate) fn is_known(world: &World, entity: Entity, id: u32) -> bool {
    let known = || {
        let pictures = pictures_of(world.get::<MeshPaintTexture>(entity)?);
        let changes = world.get_resource::<Changes<Image>>()?;
        let images = world.get_resource_ref::<Assets<Image>>()?;
        let r = world.get_resource::<MeshPaintingResource>()?;
        let is_same = r.settled.contains(&id)
            && r.compared.get(&id) == Some(&pictures)
            && changes.are_told(images.last_changed())
            && !changes.contains(pictures.0)
            && !pictures
                .1
                .is_some_and(|original| changes.contains(original));
        Some(is_same)
    };
    known() == Some(true)
}

/// Remember that all pictures and pixels of an object were just compared.
pub(crate) fn is_compared(world: &mut World, entity: Entity, id: u32) {
    let Some(pictures) = world.get::<MeshPaintTexture>(entity).map(pictures_of) else {
        return;
    };
    if let Some(mut r) = world.get_resource_mut::<MeshPaintingResource>() {
        r.settled.insert(id);
        r.compared.insert(id, pictures);
    }
}

/// Conservative conflict admission: a changed mesh invalidates that object's local
/// history. Entity/storage/texture replacement and duplicate IDs also invalidate it.
pub(crate) fn sync_mesh_paint_owners(world: &mut World) {
    let mut objects = world.query::<(
        Entity,
        &PaintableMesh,
        &Mesh3d,
        &MeshPaintTexture,
        Option<&MeshMaterial3d<StandardMaterial>>,
    )>();
    let tick = world
        .get_resource_ref::<Assets<Mesh>>()
        .map(|r| r.last_changed());
    let image_tick = world
        .get_resource_ref::<Assets<Image>>()
        .map(|r| r.last_changed());
    let external_images = {
        let r = world.resource::<MeshPaintingResource>();
        r.image_tick.is_some() && image_tick != r.image_tick
    };
    // Comparing takes a while with large pictures, and something else than an object's
    // paint changes in most frames.
    let changes = world.get_resource::<Changes<Image>>();
    let changes = changes.filter(|c| image_tick.is_some_and(|tick| c.are_told(tick)));
    let is_unchanged = |id: u32, pictures: &PicturesOf| {
        let r = world.resource::<MeshPaintingResource>();
        changes.is_some_and(|c| {
            r.compared.get(&id) == Some(pictures)
                && !c.contains(pictures.0)
                && !pictures.1.is_some_and(|original| c.contains(original))
        })
    };
    let mut compared = HashMap::new();
    let mut owners = HashMap::new();
    let mut blocked = HashSet::new();
    for (entity, p, mesh, texture, handle) in objects.iter(world) {
        let pictures = pictures_of(texture);
        let valid = handle
            .and_then(|h| world.get_resource::<Assets<StandardMaterial>>()?.get(&h.0))
            .is_some_and(|m| {
                if texture.has_paint {
                    m.base_color == Color::WHITE
                        && m.base_color_texture.as_ref() == Some(&texture.image_handle)
                } else {
                    m.base_color == texture.original_color_source
                        && m.base_color_texture == texture.original_texture
                }
            });
        if !valid
            || !world
                .get_resource::<Assets<Mesh>>()
                .is_some_and(|m| m.contains(mesh.0.id()))
        {
            blocked.insert(p.mesh_id);
        }
        if external_images && matches!(p.storage_mode, MeshStorageMode::UvAtlas { .. }) {
            let r = world.resource::<MeshPaintingResource>();
            // A pending upload cannot distinguish an external replacement from
            // its expected old display, so conservatively refuse that conflict.
            let pending = r
                .get_uv_surface(p.mesh_id)
                .is_some_and(|s| s.has_dirty_tiles());
            let material =
                handle.and_then(|h| world.get_resource::<Assets<StandardMaterial>>()?.get(&h.0));
            let is_known = !pending && is_unchanged(p.mesh_id, &pictures);
            if (pending && !r.uv_layers.contains_key(&p.mesh_id))
                || material.is_none_or(|m| match is_known {
                    true => !crate::material_paint::owns(world, entity, m),
                    false => crate::uv_layer_scene::validate_display(world, entity, m).is_err(),
                })
            {
                blocked.insert(p.mesh_id);
            }
            compared.insert(p.mesh_id, pictures);
        }
        if owners
            .insert(
                p.mesh_id,
                MeshOwner {
                    entity,
                    mesh: mesh.0.id(),
                    storage: p.storage_mode,
                    image: texture.image_handle.id(),
                },
            )
            .is_some()
        {
            blocked.insert(p.mesh_id);
        }
    }
    let reshaped = if world.resource::<MeshPaintingResource>().mesh_tick != tick {
        reshaped_meshes(world, &owners)
    } else {
        Vec::new()
    };
    let mut r = world.resource_mut::<MeshPaintingResource>();
    if external_images {
        r.image_conflicts.extend(blocked.iter().copied());
        r.compared = compared;
    }
    blocked.extend(r.image_conflicts.iter().copied());
    for id in reshaped {
        r.invalidate_mesh(id);
        r.painted_geometry.remove(&id);
    }
    let invalid: Vec<_> = r
        .owners
        .iter()
        .filter_map(|(id, old)| {
            (owners.get(id) != Some(old) || blocked.contains(id)).then_some(*id)
        })
        .collect();
    for id in invalid {
        r.invalidate_mesh(id);
    }
    r.owners = owners;
    r.blocked = blocked;
    r.mesh_tick = tick;
    r.image_tick = image_tick;
    if external_images && let Some(mut changes) = world.get_resource_mut::<Changes<Image>>() {
        changes.forget();
    }
    // Keep edits following a synchronous history call observable even when
    // several world operations occur without an intervening App::update.
    world.increment_change_tick();
}

/// Set up paint textures for newly added PaintableMesh entities.
pub(crate) fn setup_mesh_paint_textures(
    mut commands: Commands,
    mut images: ResMut<Assets<Image>>,
    materials: Res<Assets<StandardMaterial>>,
    mut painting_res: ResMut<MeshPaintingResource>,
    query: Query<
        (
            Entity,
            &PaintableMesh,
            Option<&MeshMaterial3d<StandardMaterial>>,
            Option<&Mesh3d>,
        ),
        Without<MeshPaintTexture>,
    >,
) {
    for (entity, paintable, material_handle, mesh) in query.iter() {
        let (width, height) = match paintable.storage_mode {
            MeshStorageMode::UvAtlas { resolution } => resolution,
            MeshStorageMode::Ptex { face_resolution } => {
                // For Ptex, we create a placeholder texture
                // Actual per-face textures are managed separately
                (face_resolution * 16, face_resolution * 16)
            }
        };

        // Create the paint texture image
        let mut image = Image::new_fill(
            Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            TextureDimension::D2,
            &[0, 0, 0, 0], // Transparent
            TextureFormat::Rgba8UnormSrgb,
            RenderAssetUsages::RENDER_WORLD | RenderAssetUsages::MAIN_WORLD,
        );

        image.texture_descriptor.usage = TextureUsages::TEXTURE_BINDING
            | TextureUsages::COPY_DST
            | TextureUsages::RENDER_ATTACHMENT;

        let image_handle = images.add(image);

        // Initialize the surface
        match paintable.storage_mode {
            MeshStorageMode::UvAtlas { resolution } => {
                let surface = painting_res.get_or_create_uv_surface(
                    paintable.mesh_id,
                    resolution.0,
                    resolution.1,
                );
                let _ = surface; // Existing/restored authoring pixels retain their owner.
            }
            MeshStorageMode::Ptex { face_resolution } => {
                painting_res.get_or_create_ptex_surface(paintable.mesh_id, face_resolution);
            }
        }

        // Extract original texture and color from material (don't modify material yet)
        let (original_texture, original_base_color) = if let Some(material_ref) = material_handle {
            if let Some(material) = materials.get(&material_ref.0) {
                let color = material.base_color.to_linear();
                (
                    material.base_color_texture.clone(),
                    [color.red, color.green, color.blue, color.alpha],
                )
            } else {
                (None, [0.8, 0.8, 0.8, 1.0])
            }
        } else {
            (None, [0.8, 0.8, 0.8, 1.0])
        };

        painting_res.shared_display_bytes.insert(
            paintable.mesh_id,
            images
                .get(&image_handle)
                .and_then(|i| i.data.clone())
                .unwrap_or_default()
                .into(),
        );
        painting_res.shared_original_bytes.insert(
            paintable.mesh_id,
            original_texture
                .as_ref()
                .and_then(|h| images.get(h))
                .and_then(|i| i.data.clone())
                .map(Plane::from),
        );
        if let Some(mesh) = mesh {
            painting_res.record_installed_owner(
                paintable.mesh_id,
                entity,
                mesh.0.id(),
                paintable.storage_mode,
                image_handle.id(),
                original_texture.as_ref().map(|h| h.id()),
            );
        }
        commands.entity(entity).insert(MeshPaintTexture {
            image_handle,
            original_texture,
            original_base_color,
            original_color_source: material_handle.and_then(|h| materials.get(&h.0)).map_or(
                Color::linear_rgba(
                    original_base_color[0],
                    original_base_color[1],
                    original_base_color[2],
                    original_base_color[3],
                ),
                |m| m.base_color,
            ),
            // Prepares the display before the first dab needs it.
            needs_full_upload: true,
            has_paint: false,
        });

        info!(
            "Set up paint texture for mesh_id={} ({}x{})",
            paintable.mesh_id, width, height
        );
    }
}

/// Process mesh paint events and apply dabs to surfaces.
pub(crate) fn process_mesh_paint_events(world: &mut World) {
    world
        .run_system_cached(apply_mesh_paint_events)
        .expect("DirectUV owner resources available");
}

type StrokeWorld<'w, 's> = (
    Query<'w, 's, (&'static PaintableMesh, &'static MeshPaintTexture)>,
    Query<'w, 's, (&'static Mesh3d, &'static GlobalTransform)>,
    Query<'w, 's, &'static GlobalTransform, With<crate::MainCamera>>,
);

fn apply_mesh_paint_events(
    mut mesh_paint_events: MessageReader<MeshPaintEvent>,
    mut painting_res: ResMut<MeshPaintingResource>,
    (mesh_query, geometry, cameras): StrokeWorld,
    meshes: Res<Assets<Mesh>>,
    images: Res<Assets<Image>>,
    mut cache: ResMut<SurfaceCache>,
    mut mode: Option<ResMut<crate::PaintMode>>,
    mut outbound: Option<ResMut<crate::OutboundUiMessages>>,
) {
    let mut refuse = |message: String| {
        if let Some(outbound) = outbound.as_mut() {
            outbound.send(pentimento_ipc::BevyToUi::Error {
                code: "paint_target_rejected".into(),
                message,
            });
        }
    };
    let mut fallback = crate::PaintMode::default();
    for event in mesh_paint_events.read() {
        let mode = match mode.as_mut() {
            Some(mode) => mode.bypass_change_detection(),
            None => &mut fallback,
        };
        let tools = &mut mode.tools;
        match event {
            MeshPaintEvent::StrokeStart {
                mesh_entity,
                mesh_id,
                hit,
                stroke_id,
            }
            | MeshPaintEvent::StrokeStartWithPressure {
                mesh_entity,
                mesh_id,
                hit,
                stroke_id,
                ..
            } => {
                let pressure = match event {
                    MeshPaintEvent::StrokeStartWithPressure { pressure, .. } => *pressure,
                    _ => 1.,
                };
                if !pressure.is_finite() || !(0.0..=1.0).contains(&pressure) {
                    continue;
                }
                debug!(
                    "Mesh stroke start: mesh_id={}, stroke_id={}",
                    mesh_id, stroke_id
                );
                let Ok((paintable, texture)) = mesh_query.get(*mesh_entity) else {
                    continue;
                };
                if paintable.mesh_id != *mesh_id {
                    continue;
                }
                let surface = match (paintable.storage_mode, geometry.get(*mesh_entity)) {
                    (MeshStorageMode::UvAtlas { resolution }, Ok((mesh, transform))) => {
                        if let Some(contents) = cache.contents(&meshes, mesh.0.id()) {
                            painting_res.painted_geometry.insert(*mesh_id, contents);
                        }
                        cache
                            .atlas(&meshes, mesh.0.id(), resolution)
                            .map(|atlas| (atlas, Mat3::from(transform.affine().matrix3)))
                    }
                    _ => None,
                };
                let action = tools.action();
                tools.press = Some(action);
                if action != PressAction::Stroke {
                    let Some((atlas, linear)) = surface else {
                        continue;
                    };
                    let Some(point) = surface_point(atlas.mesh(), hit) else {
                        continue;
                    };
                    match action {
                        PressAction::Pick => {
                            if let Some(color) =
                                displayed_color(texture, &images, atlas.mesh(), &point)
                            {
                                let alpha = painting_res.brush_color[3];
                                painting_res.brush_color = [color[0], color[1], color[2], alpha];
                            }
                        }
                        PressAction::Source => {
                            tools.surface_source = Some((*mesh_entity, point));
                        }
                        PressAction::Fill => {
                            if let Err(error) =
                                painting_res.fill_surface(*mesh_id, tools, &atlas, linear, &point)
                            {
                                refuse(error);
                            }
                        }
                        PressAction::Gradient => {
                            tools.gradient = Some((hit.world_pos, hit.world_pos));
                            tools.surface_end = Some((*mesh_entity, hit.world_pos));
                        }
                        PressAction::Stroke => unreachable!(),
                    }
                    continue;
                }
                let effect = tools.effect();
                let source = tools
                    .surface_source
                    .filter(|(entity, _)| entity == mesh_entity)
                    .map(|(_, point)| point);
                if effect == BrushEffect::Clone && source.is_none() {
                    tools.press = None;
                    refuse("Ctrl-click this object to choose where to copy from.".into());
                    continue;
                }
                let setup = StrokeSetup {
                    effect,
                    blend: tools.blend(),
                    symmetry: tools.settings.symmetry,
                    axis: cameras.iter().next().map_or(Vec3::X, |c| *c.right()),
                    source,
                    channels: match &surface {
                        Some((_, linear)) => tools.channels().on_object(*linear),
                        None => tools.channels(),
                    },
                };
                if let Some(layers) = painting_res.uv_layers.get(mesh_id)
                    && let Err(error) = layers.admits(&painting_res.stroke_style(*mesh_id, &setup))
                {
                    tools.press = None;
                    refuse(error);
                    continue;
                }
                if !painting_res.begin(*mesh_entity, paintable, texture.has_paint, setup) {
                    continue;
                }
                painting_res.active_stroke.as_mut().unwrap().surface = surface;
                painting_res.apply_stroke_input(hit, pressure);
                tools.surface_end = Some((*mesh_entity, hit.world_pos));
            }
            MeshPaintEvent::StrokeMove {
                hit,
                pressure,
                speed: _,
            } => {
                if let Some(end) = tools.surface_end.as_mut() {
                    end.1 = hit.world_pos;
                }
                match tools.press {
                    Some(PressAction::Gradient) => {
                        if let Some(gradient) = tools.gradient.as_mut() {
                            gradient.1 = hit.world_pos;
                        }
                        continue;
                    }
                    Some(PressAction::Stroke) | None => {}
                    Some(_) => continue,
                }
                let Some(active) = painting_res.active_stroke.as_ref() else {
                    continue;
                };
                if mesh_query
                    .get(active.entity)
                    .is_ok_and(|(p, _)| p.mesh_id == active.mesh_id)
                {
                    painting_res.apply_stroke_input(hit, *pressure);
                } else {
                    painting_res.finish(true);
                }
            }
            MeshPaintEvent::StrokeEnd => {
                let target = tools.surface_end.map(|(entity, _)| entity);
                if let (Some(PressAction::Gradient), Some(ends), Some(entity)) =
                    (tools.press.take(), tools.gradient.take(), target)
                    && let Ok((p, _)) = mesh_query.get(entity)
                    && let MeshStorageMode::UvAtlas { resolution } = p.storage_mode
                    && let Ok((mesh, transform)) = geometry.get(entity)
                    && let Some(atlas) = cache.atlas(&meshes, mesh.0.id(), resolution)
                    && let Err(error) = painting_res.gradient_surface(
                        p.mesh_id,
                        tools,
                        &atlas,
                        &transform.affine(),
                        ends,
                    )
                {
                    refuse(error);
                }
                painting_res.settle_stroke();
                if let Some(message) = painting_res.nothing_there() {
                    refuse(message);
                }
                painting_res.finish(false);
                debug!("Mesh stroke end");
            }
            MeshPaintEvent::StrokeCancel => {
                tools.press = None;
                tools.gradient = None;
                painting_res.finish(true);
                debug!("Mesh stroke cancelled");
            }
            MeshPaintEvent::StrokeBreak => {
                if let Some(active) = painting_res.active_stroke.as_mut() {
                    active.path.lift();
                }
            }
            MeshPaintEvent::History { mesh_entity, redo } => {
                if let Ok((p, _)) = mesh_query.get(*mesh_entity)
                    && !painting_res.blocked.contains(&p.mesh_id)
                    && matches!(p.storage_mode, MeshStorageMode::UvAtlas { .. })
                {
                    let _ = painting_res.exchange(p.mesh_id, *redo);
                }
            }
        }
    }
}

/// The point of a hit on the welded mesh that paint is laid out on.
fn surface_point(mesh: &painting::SurfaceMesh, hit: &MeshHit) -> Option<SurfacePoint> {
    if hit.face_id as usize >= mesh.face_count() || !hit.barycentric.is_finite() {
        return None;
    }
    let weights = hit.barycentric.max(Vec3::ZERO);
    let weights = weights / weights.element_sum().max(f32::MIN_POSITIVE);
    let p = mesh.face_positions(hit.face_id);
    Some(SurfacePoint {
        face: hit.face_id,
        barycentric: weights,
        position: p[0] * weights.x + p[1] * weights.y + p[2] * weights.z,
    })
}

/// Straight linear colour an object shows at a point, before lighting.
fn displayed_color(
    texture: &MeshPaintTexture,
    images: &Assets<Image>,
    mesh: &painting::SurfaceMesh,
    point: &SurfacePoint,
) -> Option<[f32; 3]> {
    let (image, tint) = if texture.has_paint {
        (images.get(&texture.image_handle), [1.0; 3])
    } else {
        let c = texture.original_base_color;
        (
            texture
                .original_texture
                .as_ref()
                .and_then(|h| images.get(h)),
            [c[0], c[1], c[2]],
        )
    };
    let Some(image) = image else {
        return Some(tint);
    };
    let uv = mesh.uv(point)?;
    let size = image.texture_descriptor.size;
    let x = ((uv.x * size.width as f32) as u32).min(size.width - 1);
    let y = ((uv.y * size.height as f32) as u32).min(size.height - 1);
    let at = (y * size.width + x) as usize * 4;
    let raw = image.data.as_ref()?.get(at..at + 4)?;
    Some(std::array::from_fn(|c| {
        painting::pixel_filter::decode(raw[c] as f32 / 255.0) * tint[c]
    }))
}

impl MeshPaintingResource {
    /// Colour and layer settings for work on a whole layer.
    fn whole_layer(&self, id: u32) -> Result<([f32; 4], bool, bool), String> {
        let layer = self
            .uv_layers
            .get(&id)
            .ok_or("This object's paint has no layers")?
            .active();
        let on_mask = layer.meta.paint_target == UvPaintTarget::Mask;
        let mut color = self.brush_color;
        color[3] *= self.brush_preset.opacity;
        Ok((color, layer.meta.alpha_lock && !on_mask, on_mask))
    }

    /// Lay the chosen colour and material over the active layer in one step.
    /// `coverage` is how far the material covers each texel; `change` lays colour.
    pub(crate) fn fill_layer(
        &mut self,
        id: u32,
        effect: BrushEffect,
        channels: PaintChannels,
        coverage: impl Fn(usize) -> f32,
        change: impl FnOnce(&mut [[f32; 4]], u32, u32),
    ) -> Result<bool, String> {
        let setup = StrokeSetup {
            channels,
            ..Default::default()
        };
        let style = StrokeStyle {
            // A brush set to erase does not turn fills into erasing.
            effect,
            ..self.stroke_style(id, &setup)
        };
        self.edit_layer(id, |layers| layers.fill(&style, coverage, change))
    }

    fn fill_surface(
        &mut self,
        id: u32,
        tools: &crate::paint_tools::PaintTools,
        atlas: &SurfaceAtlas,
        linear: Mat3,
        point: &SurfacePoint,
    ) -> Result<bool, String> {
        let (color, inside, on_mask) = self.whole_layer(id)?;
        let area = tools.fill_area();
        let look = match area {
            painting::FillArea::Similar(_) if tools.settings.fill.sample_all && !on_mask => {
                self.uv_layers[&id].document().composite()
            }
            painting::FillArea::Similar(_) => self.uv_layers[&id].active().working_pixels(),
            _ => Vec::new(),
        };
        let coverage = painting::surface_fill::fill_coverage(atlas, linear, area, point, &look);
        self.fill_layer(
            id,
            BrushEffect::Paint,
            tools.channels().on_object(linear),
            |i| coverage[i] * color[3],
            |pixels, _, _| {
                let blend = tools.blend();
                painting::pixel_filter::fill(pixels, Some(&coverage), blend, inside, |_| color);
            },
        )
    }

    /// Lay a gradient between two world points through the whole object.
    fn gradient_surface(
        &mut self,
        id: u32,
        tools: &crate::paint_tools::PaintTools,
        atlas: &SurfaceAtlas,
        transform: &bevy::math::Affine3A,
        (from, to): (Vec3, Vec3),
    ) -> Result<bool, String> {
        if from.distance(to) < 1.0e-4 {
            return Ok(false);
        }
        let (color, inside, _) = self.whole_layer(id)?;
        let opacity = self.brush_preset.opacity;
        let colors = tools.gradient_colors([color[0], color[1], color[2], self.brush_color[3]]);
        let mesh = atlas.mesh();
        let faces: Vec<u32> = (0..mesh.face_count() as u32).collect();
        let place = painting::surface_fill::map_texels(atlas, &faces, |face, w| {
            let p = mesh.face_positions(face);
            let at = transform.transform_point3(p[0] * w.x + p[1] * w.y + p[2] * w.z);
            painting::gradient_position(at, from, to, tools.settings.fill.radial)
        });
        let coverage: Vec<f32> = place
            .iter()
            .map(|t| if t.is_nan() { 0.0 } else { 1.0 })
            .collect();
        let color_at = |i: usize| painting::gradient_color(colors, place[i], opacity);
        self.fill_layer(
            id,
            BrushEffect::Paint,
            tools.channels().on_object(Mat3::from(transform.matrix3)),
            |i| {
                if coverage[i] > 0.0 {
                    color_at(i)[3]
                } else {
                    0.0
                }
            },
            |pixels, _, _| {
                let blend = tools.blend();
                painting::pixel_filter::fill(pixels, Some(&coverage), blend, inside, color_at);
            },
        )
    }

    /// Extend the active stroke to a surface point.
    fn apply_stroke_input(&mut self, hit: &MeshHit, pressure: f32) {
        if !pressure.is_finite() || !(0.0..=1.0).contains(&pressure) {
            return;
        }
        let Some(active) = self.active_stroke.as_mut() else {
            return;
        };
        let id = active.mesh_id;
        let Some((atlas, linear)) = active.surface.clone() else {
            // Per-face storage has no atlas and is not displayed.
            if let Some(surface) = self.ptex_surfaces.get_mut(&id) {
                let resolution = surface.default_resolution as f32;
                surface.apply_dab(
                    hit.face_id,
                    Vec2::new(hit.barycentric.x, hit.barycentric.y) * resolution,
                    active.preset.size_for_pressure(pressure),
                    active.color,
                    active.preset.opacity,
                    active.preset.hardness,
                    active.blend,
                );
            }
            return;
        };
        let Some(point) = surface_point(atlas.mesh(), hit) else {
            return;
        };
        let Some(surface) = self.uv_surfaces.get_mut(&id) else {
            return;
        };
        let brush = &mut self.surface_brush;
        let ActiveMeshStroke {
            path,
            preset,
            paint,
            source,
            symmetry,
            color,
            ..
        } = active;
        let height = height_plane(&self.uv_layers, id);
        path.extend(atlas.mesh(), linear, preset, point, pressure, |dab| {
            let from = source
                .as_mut()
                .map(|s| s.follow(atlas.mesh(), linear, &dab));
            stamp(
                brush, paint, surface, height, &atlas, linear, &dab, from, *symmetry, *color,
            );
        });
    }

    /// Lay the held-back dab of a tap with a tip that turns along the stroke.
    fn settle_stroke(&mut self) {
        let Some(active) = self.active_stroke.as_mut() else {
            return;
        };
        let (Some((atlas, linear)), Some(surface)) = (
            active.surface.clone(),
            self.uv_surfaces.get_mut(&active.mesh_id),
        ) else {
            return;
        };
        if let Some(dab) = active.path.settle(atlas.mesh(), linear, &active.preset) {
            let from = active
                .source
                .as_mut()
                .map(|s| s.follow(atlas.mesh(), linear, &dab));
            stamp(
                &mut self.surface_brush,
                &mut active.paint,
                surface,
                height_plane(&self.uv_layers, active.mesh_id),
                &atlas,
                linear,
                &dab,
                from,
                active.symmetry,
                active.color,
            );
        }
    }
}

/// Height of an object's active layer; empty while it has none.
fn height_plane(layers: &HashMap<u32, painting::uv_layers::UvLayers>, id: u32) -> &[f32] {
    layers
        .get(&id)
        .and_then(|l| l.active().height.as_deref())
        .unwrap_or(&[])
}

/// Lay one dab and its mirrored copies.
#[allow(clippy::too_many_arguments)]
fn stamp(
    brush: &mut SurfaceBrush,
    paint: &mut StrokePaint,
    surface: &mut MeshUvSurface,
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
        let (target, flow) = (&mut surface.atlas, dab.variation.flow);
        paint.dab(target, texels, color, flow, copy, &from);
        paint.dab_height(target, height, texels, flow, copy, &from);
    }
}

/// Show changed paint on the objects, compositing it over their original look.
pub(crate) fn upload_mesh_dirty_tiles(
    mut painting_res: ResMut<MeshPaintingResource>,
    mut images: ResMut<Assets<Image>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut uploads: Option<ResMut<DirtyTileUploadBuffer>>,
    mut changes: Option<ResMut<Changes<Image>>>,
    mut query: Query<(
        &PaintableMesh,
        &mut MeshPaintTexture,
        Option<&MeshMaterial3d<StandardMaterial>>,
    )>,
) {
    for (paintable, mut paint_texture, material_handle) in query.iter_mut() {
        let id = paintable.mesh_id;
        if painting_res.blocked.contains(&id) {
            // Pending tiles must not cover what someone else put there.
            if let Some(uploads) = uploads.as_mut() {
                uploads.discard(paint_texture.image_handle.id());
            }
            continue;
        }
        // Per-face storage has no display.
        if !matches!(paintable.storage_mode, MeshStorageMode::UvAtlas { .. })
            || painting_res
                .get_uv_surface(id)
                .is_none_or(|s| !s.has_dirty_tiles() && !paint_texture.needs_full_upload)
        {
            continue;
        }
        // Dirty tiles are kept while the destination is temporarily absent; the
        // next frame retries from the same authoritative pixels.
        let Some(display) = compose_uv_tiles(&painting_res, &images, id, &paint_texture) else {
            continue;
        };
        let image_id = paint_texture.image_handle.id();
        // Only changed tiles need to reach the GPU. A whole new picture goes
        // through a normal asset change.
        let rebind = display.full || display.bound != paint_texture.has_paint;
        let incremental = !display.full && uploads.is_some();
        let image = if incremental {
            images.bypass_change_detection().get_mut_untracked(image_id)
        } else {
            images.get_mut(image_id).map(|image| image.into_inner())
        };
        let Some(image) = image else {
            continue;
        };
        if !incremental && let Some(changes) = changes.as_mut() {
            changes.is_own(image_id);
        }
        let bytes = image.data.get_or_insert_with(Vec::new);
        bytes.resize(display.byte_count, 0);
        // The witness is patched alongside so outside edits are still detected.
        let witness = painting_res.shared_display_bytes.entry(id).or_default();
        if witness.len() != display.byte_count {
            *witness = Plane::even(0, display.byte_count);
        }
        let witness = &mut witness[..];
        for (region, patch) in &display.patches {
            copy_region(bytes, display.width, *region, patch);
            copy_region(witness, display.width, *region, patch);
        }
        if incremental {
            let tiles = display
                .patches
                .into_iter()
                .map(|((x, y, w, h), data)| DirtyTileUpload {
                    offset: (x, y),
                    size: (w, h),
                    data: data.into(),
                })
                .collect();
            uploads.as_mut().unwrap().merge(image_id, tiles);
        } else if let Some(uploads) = uploads.as_mut() {
            // The asset change carries every pixel; older tiles must not follow it.
            uploads.discard(image_id);
        }
        if rebind {
            if let Some(mut material) = material_handle.and_then(|m| materials.get_mut(&m.0)) {
                if display.bound {
                    material.base_color_texture = Some(paint_texture.image_handle.clone());
                    material.base_color = Color::WHITE;
                } else {
                    material.base_color_texture = paint_texture.original_texture.clone();
                    material.base_color = paint_texture.original_color_source;
                }
            }
            paint_texture.has_paint = display.bound;
            paint_texture.needs_full_upload = false;
        }
        painting_res.display_bound.remove(&id);
        if let Some(texel) = display.painted_texel {
            painting_res.painted_texel.insert(id, texel);
        }
        painting_res
            .uv_surfaces
            .get_mut(&id)
            .unwrap()
            .atlas
            .take_dirty_tiles();
    }
    painting_res.image_tick = Some(images.last_changed());
}

pub(crate) type Region = (u32, u32, u32, u32);
/// Rows composed together when the whole atlas is needed.
const FULL_BAND: u32 = 64;

struct UvDisplay {
    patches: Vec<(Region, Vec<u8>)>,
    width: usize,
    byte_count: usize,
    full: bool,
    /// Whether the object should show paint at all.
    bound: bool,
    /// Where paint was seen, if somebody had to look for it.
    painted_texel: Option<usize>,
}

pub(crate) fn copy_region(bytes: &mut [u8], width: usize, (x, y, w, h): Region, patch: &[u8]) {
    let count = w as usize * 4;
    for row in 0..h as usize {
        let destination = ((y as usize + row) * width + x as usize) * 4;
        bytes[destination..destination + count]
            .copy_from_slice(&patch[row * count..(row + 1) * count]);
    }
}

/// Composite only the atlas tiles that changed.
fn compose_uv_tiles(
    painting: &MeshPaintingResource,
    images: &Assets<Image>,
    mesh_id: u32,
    texture: &MeshPaintTexture,
) -> Option<UvDisplay> {
    let surface = painting.uv_surfaces.get(&mesh_id)?;
    let (width, height) = surface.dimensions();
    let byte_count = width as usize * height as usize * 4;
    let image = images.get(&texture.image_handle)?;
    let full = texture.needs_full_upload
        || image
            .data
            .as_ref()
            .is_none_or(|data| data.len() != byte_count)
        || painting
            .shared_display_bytes
            .get(&mesh_id)
            .is_none_or(|data| data.len() != byte_count);
    let regions: Vec<_> = if full {
        // Bands, so that a whole atlas is spread over the processor cores.
        (0..height)
            .step_by(FULL_BAND as usize)
            .map(|y| (0, y, width, FULL_BAND.min(height - y)))
            .collect()
    } else {
        surface
            .atlas
            .dirty_tiles()
            .map(|tile| surface.atlas.get_tile_bounds(tile))
            .collect()
    };
    let original = texture
        .original_texture
        .as_ref()
        .and_then(|handle| images.get(handle))
        .and_then(|image| image.data.as_deref());
    let work = surface.atlas.surface();
    let layers = painting.uv_layers.get(&mesh_id);
    let active = layers.map_or_else(|| Some(work.pixels()), |l| l.at_work(work));
    let document = layers.map(|l| l.document().apart());
    let compose = |region: Region| {
        let (x, y, w, h) = region;
        let pixels = match &document {
            Some(document) => document.composite_active_region(active, x, y, w, h),
            None => (y..y + h)
                .flat_map(|y| {
                    let start = y as usize * width as usize + x as usize;
                    work.pixels()[start..start + w as usize].iter().copied()
                })
                .collect(),
        };
        let bytes = crate::uv_layer_scene::display_region(
            &pixels,
            texture.original_base_color,
            original,
            width,
            region,
        );
        (region, bytes)
    };
    let patches =
        crate::projection_mapping::in_parallel(regions.len(), |i| vec![compose(regions[i])]);
    let mut painted_texel = None;
    let bound = match &document {
        Some(document) => {
            let before = painting.painted_texel.get(&mesh_id).copied();
            painted_texel = document.painted_texel(active, before);
            painted_texel.is_some()
        }
        None => painting
            .display_bound
            .get(&mesh_id)
            .copied()
            // Until the first stroke ends, what is there decides.
            .unwrap_or_else(|| work.pixels().iter().any(|p| *p != [0.0; 4])),
    };
    Some(UvDisplay {
        patches,
        width: width as usize,
        byte_count,
        full,
        bound,
        painted_texel,
    })
}

/// Whole-atlas display of an unlayered surface.
pub(crate) fn composite_uv(
    surface: &MeshUvSurface,
    original_base_color: [f32; 4],
    original_data: Option<&[u8]>,
) -> Vec<u8> {
    crate::uv_layer_scene::display_pixels(
        surface.surface().surface().pixels(),
        original_base_color,
        original_data,
    )
}

#[cfg(test)]
mod mixed_history_regression_tests {
    use super::*;
    use painting::uv_layers::{UvBlendMode, UvLayerOp, UvLayers};

    /// Lay solid paint on some texels, as a dab would.
    fn cover(r: &mut MeshPaintingResource, texels: std::ops::Range<u32>, red: f32) {
        let texels: Vec<_> = texels
            .map(|index| painting::BrushTexel {
                index,
                coverage: 1.0,
                position: Vec2::ZERO,
            })
            .collect();
        let active = r.active_stroke.as_mut().unwrap();
        let surface = r.uv_surfaces.get_mut(&active.mesh_id).unwrap();
        active
            .paint
            .dab(&mut surface.atlas, &texels, [red, 0., 0., 1.], 1.0, 0, &[]);
    }

    fn legacy_commit(r: &mut MeshPaintingResource, size: u32, value: f32) {
        let p = PaintableMesh {
            mesh_id: 44,
            storage_mode: MeshStorageMode::UvAtlas {
                resolution: (size, size),
            },
        };
        assert!(r.begin(Entity::PLACEHOLDER, &p, false, StrokeSetup::default()));
        cover(r, 0..size * size, value);
        r.finish(false);
        assert!(!r.has_active_stroke());
        assert_eq!(
            r.uv_surfaces[&44].atlas.surface().pixels()[0],
            [value, 0., 0., 1.],
            "history eviction must retain committed pixels"
        );
    }

    #[test]
    fn legacy_commit_enforces_combined_shared_history_entry_limit() {
        for shared_entries in [127, 128] {
            let mut r = MeshPaintingResource::default();
            r.get_or_create_uv_surface(44, 2, 2);
            let mut shared = UvLayers::new(1, 1).unwrap();
            for n in 0..shared_entries {
                shared
                    .edit(UvLayerOp::BlendMode(
                        0,
                        [
                            UvBlendMode::Multiply,
                            UvBlendMode::Screen,
                            UvBlendMode::Overlay,
                            UvBlendMode::Normal,
                        ][n % 4],
                    ))
                    .unwrap();
            }
            let shared_before = shared.document().clone();
            r.uv_layers.insert(12, shared);
            legacy_commit(&mut r, 2, 0.2);
            assert_eq!(
                r.undo_count(12),
                shared_entries,
                "documented legacy-first eviction preserves shared entries"
            );
            assert_eq!(r.undo_count(44), usize::from(shared_entries == 127));
            assert_eq!(r.undo_count(12) + r.undo_count(44), 128);
            assert_eq!(r.uv_layers[&12].document(), &shared_before);
            assert!(r.history_bytes() <= r.history_limit_bytes());
            let evicted = r.evicted_history_strokes();
            assert_eq!(evicted, usize::from(shared_entries == 128));
            let p = PaintableMesh {
                mesh_id: 44,
                storage_mode: MeshStorageMode::UvAtlas { resolution: (2, 2) },
            };
            assert!(r.begin(Entity::PLACEHOLDER, &p, true, StrokeSetup::default()));
            r.finish(false); // no-op
            assert!(r.begin(Entity::PLACEHOLDER, &p, true, StrokeSetup::default()));
            cover(&mut r, 0..1, 0.4);
            r.finish(true); // cancellation
            assert_eq!(r.evicted_history_strokes(), evicted);
            assert_eq!(r.undo_count(12) + r.undo_count(44), 128);
            assert_eq!(
                r.uv_surfaces[&44].atlas.surface().pixels()[0],
                [0.2, 0., 0., 1.]
            );
        }
    }

    #[test]
    fn the_last_step_stays_even_if_it_is_larger_than_the_history() {
        let mut r = MeshPaintingResource {
            history_limit: 100,
            ..default()
        };
        let mut layers = UvLayers::new(4, 4).unwrap();
        for red in [0.2, 0.4] {
            layers.paint(0, vec![[red, 0., 0., 1.]; 16]).unwrap();
        }
        r.uv_layers.insert(12, layers);
        r.trim_shared_history(12);
        assert_eq!(r.undo_count(12), 1);
        assert!(r.history_bytes() > r.history_limit_bytes());
    }

    #[test]
    fn legacy_commit_enforces_combined_shared_history_byte_limit() {
        let mut r = MeshPaintingResource::default();
        r.history_limit = 64 * 1024 * 1024;
        r.get_or_create_uv_surface(44, 512, 512);
        let mut shared = UvLayers::new(512, 512).unwrap();
        shared
            .edit(UvLayerOp::BlendMode(0, UvBlendMode::Overlay))
            .unwrap();
        for n in 1..=7 {
            shared
                .paint(0, vec![[n as f32 / 10., 0., 0., 1.]; 512 * 512])
                .unwrap();
        }
        let shared_before = shared.document().clone();
        let retained = shared.history_bytes();
        assert!(retained < r.history_limit_bytes());
        assert!(
            retained + 512 * 512 * 32 > r.history_limit_bytes(),
            "this actual legacy stroke must cross the combined payload cap"
        );
        r.uv_layers.insert(12, shared);
        legacy_commit(&mut r, 512, 0.2);
        assert!(r.history_bytes() <= r.history_limit_bytes());
        assert_eq!(r.history_bytes(), retained);
        assert_eq!(r.undo_count(12), 8);
        assert_eq!(
            r.undo_count(44),
            0,
            "legacy-first policy can immediately expire the new entry"
        );
        assert_eq!(r.evicted_history_strokes(), 1);
        assert_eq!(r.uv_layers[&12].document(), &shared_before);
    }
}

#[cfg(test)]
mod incremental_upload_tests {
    use super::*;
    use bevy::ecs::system::RunSystemOnce;
    use painting::uv_layers::{UvBlendMode, UvLayerOp, UvLayers};

    fn image(width: u32, height: u32) -> Image {
        Image::new_fill(
            Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            TextureDimension::D2,
            &[0, 0, 0, 255],
            TextureFormat::Rgba8UnormSrgb,
            RenderAssetUsages::default(),
        )
    }

    fn fixture(width: u32, height: u32) -> (World, Entity) {
        let mut world = World::new();
        world.init_resource::<MeshPaintingResource>();
        world.init_resource::<Assets<Image>>();
        world.init_resource::<Assets<StandardMaterial>>();
        let mut original = image(width, height);
        for (i, p) in original
            .data
            .as_mut()
            .unwrap()
            .chunks_exact_mut(4)
            .enumerate()
        {
            p.copy_from_slice(&[(i % 251) as u8, (i * 13 % 251) as u8, 92, 175]);
        }
        let original_handle = world.resource_mut::<Assets<Image>>().add(original);
        let image_handle = world
            .resource_mut::<Assets<Image>>()
            .add(image(width, height));
        let color = Color::linear_rgba(0.2, 0.4, 0.7, 0.8);
        let material = world
            .resource_mut::<Assets<StandardMaterial>>()
            .add(StandardMaterial {
                base_color: color,
                base_color_texture: Some(original_handle.clone()),
                ..default()
            });
        let mut layers = UvLayers::new(width, height).unwrap();
        layers
            .paint(0, vec![[0.08, 0.12, 0.04, 0.4]; (width * height) as usize])
            .unwrap();
        layers.edit(UvLayerOp::Create("top".into())).unwrap();
        let id = layers.document().active_layer;
        layers
            .edit(UvLayerOp::BlendMode(id, UvBlendMode::Overlay))
            .unwrap();
        layers.edit(UvLayerOp::AddMask(id)).unwrap();
        let mut r = world.resource_mut::<MeshPaintingResource>();
        r.get_or_create_uv_surface(44, width, height);
        r.uv_layers.insert(44, layers);
        r.sync_active_layer(44);
        let entity = world
            .spawn((
                PaintableMesh {
                    mesh_id: 44,
                    storage_mode: MeshStorageMode::UvAtlas {
                        resolution: (width, height),
                    },
                },
                MeshPaintTexture {
                    image_handle,
                    original_texture: Some(original_handle),
                    original_base_color: [0.2, 0.4, 0.7, 0.8],
                    original_color_source: color,
                    needs_full_upload: true,
                    has_paint: false,
                },
                MeshMaterial3d(material),
            ))
            .id();
        (world, entity)
    }

    fn full_reference(world: &World, entity: Entity) -> Vec<u8> {
        let r = world.resource::<MeshPaintingResource>();
        let texture = world.get::<MeshPaintTexture>(entity).unwrap();
        let images = world.resource::<Assets<Image>>();
        let active = r.uv_surfaces[&44].atlas.surface().pixels();
        let pixels = r.uv_layers[&44].document().composite_active(Some(active));
        crate::uv_layer_scene::display_pixels(
            &pixels,
            texture.original_base_color,
            texture
                .original_texture
                .as_ref()
                .and_then(|h| images.get(h))
                .and_then(|i| i.data.as_deref()),
        )
    }

    fn assert_display(world: &World, entity: Entity, expected: &[u8]) {
        let texture = world.get::<MeshPaintTexture>(entity).unwrap();
        let images = world.resource::<Assets<Image>>();
        assert_eq!(
            images.get(&texture.image_handle).unwrap().data.as_deref(),
            Some(expected)
        );
        assert_eq!(
            world
                .resource::<MeshPaintingResource>()
                .shared_display_bytes[&44][..],
            *expected
        );
    }

    #[test]
    fn partial_uv_upload_matches_full_composite_at_clipped_tile_edges() {
        let (mut world, entity) = fixture(259, 257);
        world.run_system_once(upload_mesh_dirty_tiles).unwrap();
        assert_display(&world, entity, &full_reference(&world, entity));
        for (x, y, pixel) in [
            (258, 256, [0.3, 0.1, 0.2, 0.5]),
            (140, 150, [0.2, 0.3, 0.1, 0.7]),
        ] {
            let mut r = world.resource_mut::<MeshPaintingResource>();
            let surface = r.uv_surfaces.get_mut(&44).unwrap();
            surface.atlas.surface_mut().set_pixel(x, y, pixel);
            surface.atlas.mark_dirty(x, y);
            assert_eq!(surface.atlas.dirty_tile_count(), 1);
            let expected = full_reference(&world, entity);
            world.run_system_once(upload_mesh_dirty_tiles).unwrap();
            assert_display(&world, entity, &expected);
            assert!(!world.resource::<MeshPaintingResource>().uv_surfaces[&44].has_dirty_tiles());
        }
        // Full invalidation from metadata and active mask edits stays exact.
        let mut r = world.resource_mut::<MeshPaintingResource>();
        let id = r.uv_layers[&44].document().active_layer;
        r.edit_uv_layer(44, UvLayerOp::Opacity(0, 0.2)).unwrap();
        r.edit_uv_layer(44, UvLayerOp::PaintTarget(id, UvPaintTarget::Mask))
            .unwrap();
        let surface = r.uv_surfaces.get_mut(&44).unwrap();
        surface
            .atlas
            .surface_mut()
            .set_pixel(258, 256, [0.25, 0.25, 0.25, 1.]);
        surface.atlas.mark_dirty(258, 256);
        let expected = full_reference(&world, entity);
        world.run_system_once(upload_mesh_dirty_tiles).unwrap();
        assert_display(&world, entity, &expected);
    }

    #[test]
    fn missing_image_preserves_dirty_tiles_until_successful_retry() {
        let (mut world, entity) = fixture(259, 257);
        let handle = world
            .get::<MeshPaintTexture>(entity)
            .unwrap()
            .image_handle
            .clone();
        let saved = world
            .resource_mut::<Assets<Image>>()
            .remove(handle.id())
            .unwrap();
        world.run_system_once(upload_mesh_dirty_tiles).unwrap();
        assert!(world.resource::<MeshPaintingResource>().uv_surfaces[&44].has_dirty_tiles());
        assert!(
            world
                .get::<MeshPaintTexture>(entity)
                .unwrap()
                .needs_full_upload
        );
        world
            .resource_mut::<Assets<Image>>()
            .insert(handle.id(), saved)
            .unwrap();
        world.run_system_once(upload_mesh_dirty_tiles).unwrap();
        assert_display(&world, entity, &full_reference(&world, entity));
        assert!(!world.resource::<MeshPaintingResource>().uv_surfaces[&44].has_dirty_tiles());
        assert!(
            !world
                .get::<MeshPaintTexture>(entity)
                .unwrap()
                .needs_full_upload
        );
    }

    #[test]
    fn erasing_last_pixel_restores_original_material_binding() {
        let (mut world, entity) = fixture(259, 257);
        {
            let mut r = world.resource_mut::<MeshPaintingResource>();
            r.uv_layers.insert(44, UvLayers::new(259, 257).unwrap());
            r.sync_active_layer(44);
        }
        for painted in [true, false, true, false] {
            let mut r = world.resource_mut::<MeshPaintingResource>();
            let surface = r.uv_surfaces.get_mut(&44).unwrap();
            surface.atlas.surface_mut().set_pixel(
                258,
                256,
                if painted {
                    [0.3, 0.1, 0.2, 0.5]
                } else {
                    [0.; 4]
                },
            );
            surface.atlas.mark_dirty(258, 256);
            world.run_system_once(upload_mesh_dirty_tiles).unwrap();
            assert_display(&world, entity, &full_reference(&world, entity));
            let texture = world.get::<MeshPaintTexture>(entity).unwrap();
            assert_eq!(texture.has_paint, painted);
            let material = world
                .get::<MeshMaterial3d<StandardMaterial>>(entity)
                .unwrap();
            let material = world
                .resource::<Assets<StandardMaterial>>()
                .get(&material.0)
                .unwrap();
            assert_eq!(
                material.base_color_texture,
                if painted {
                    Some(texture.image_handle.clone())
                } else {
                    texture.original_texture.clone()
                }
            );
        }
    }

    #[test]
    #[ignore = "manual CPU benchmark; run --release --ignored --nocapture"]
    fn benchmark_layered_uv_upload() {
        use std::{hint::black_box, time::Instant};
        for scenario in ["painted_background", "sparse_last_pixel", "erased_empty"] {
            let (mut world, entity) = fixture(1024, 1024);
            if scenario != "painted_background" {
                let mut r = world.resource_mut::<MeshPaintingResource>();
                let layers = r.uv_layers.get_mut(&44).unwrap();
                let active = layers.document().active_layer;
                layers.edit(UvLayerOp::Select(0)).unwrap();
                layers.paint(0, vec![[0.; 4]; 1024 * 1024]).unwrap();
                layers.edit(UvLayerOp::Select(active)).unwrap();
                r.sync_active_layer(44);
            }
            world.run_system_once(upload_mesh_dirty_tiles).unwrap();
            let mut r = world.resource_mut::<MeshPaintingResource>();
            let surface = r.uv_surfaces.get_mut(&44).unwrap();
            surface.atlas.surface_mut().set_pixel(
                1023,
                1023,
                if scenario == "erased_empty" {
                    [0.; 4]
                } else {
                    [0.3, 0.1, 0.2, 0.5]
                },
            );
            surface.atlas.mark_dirty(1023, 1023);
            let expected = full_reference(&world, entity);
            let mut baseline = Vec::new();
            for _ in 0..7 {
                let start = Instant::now();
                for _ in 0..8 {
                    black_box(full_reference(black_box(&world), entity));
                }
                baseline.push(start.elapsed().as_secs_f64() * 1000. / 8.);
            }
            let mut partial = Vec::new();
            for _ in 0..7 {
                let start = Instant::now();
                for _ in 0..8 {
                    world.resource_scope(|world, r: Mut<MeshPaintingResource>| {
                        let texture = world.get::<MeshPaintTexture>(entity).unwrap().clone();
                        let images = world.resource::<Assets<Image>>();
                        black_box(compose_uv_tiles(&r, images, 44, &texture));
                    });
                }
                partial.push(start.elapsed().as_secs_f64() * 1000. / 8.);
            }
            baseline.sort_by(f64::total_cmp);
            partial.sort_by(f64::total_cmp);
            // The timed calls only compose; show the result once to check it.
            world.run_system_once(upload_mesh_dirty_tiles).unwrap();
            assert_display(&world, entity, &expected);
            let checksum: u64 = expected.iter().map(|&b| b as u64).sum();
            println!(
                "layered_uv_upload,scenario={scenario},atlas=1024x1024,layers=2,dirty_tiles=1,baseline_median_ms={:.6},partial_median_ms={:.6},checksum={checksum}",
                baseline[3], partial[3]
            );
        }
    }
}
