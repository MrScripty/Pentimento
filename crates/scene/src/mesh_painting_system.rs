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
use painting::types::{BlendMode, MeshHit, MeshStorageMode};
use painting::uv_layers::UvPaintTarget;
use painting::{SurfaceAtlas, SurfaceBrush, SurfacePaint, SurfacePoint, SurfaceStroke};
use std::sync::Arc;

use crate::mesh_paint_mode::{MeshPaintEvent, PaintableMesh};
use crate::mesh_uv_history::{UvEntry, UvHistory, same_pixels};
use crate::painting_system::{DirtyTileUpload, DirtyTileUploadBuffer};
use crate::surface_cache::SurfaceCache;

struct UvProjectionPreview {
    mesh_id: u32,
    layer: u32,
    target: UvPaintTarget,
    pixels: Vec<[f32; 4]>,
}

struct ActiveMeshStroke {
    entity: Entity,
    mesh_id: u32,
    before: Option<Vec<[f32; 4]>>,
    dimensions: (u32, u32),
    before_bound: bool,
    layer: Option<u32>,
    target: UvPaintTarget,
    preset: BrushPreset,
    path: SurfaceStroke,
    /// Object geometry for the whole stroke; edits to it end the stroke.
    surface: Option<(Arc<SurfaceAtlas>, Mat3)>,
    color: [f32; 4],
    blend: BlendMode,
}

#[derive(Clone, PartialEq, Eq)]
struct MeshOwner {
    entity: Entity,
    mesh: bevy::asset::AssetId<Mesh>,
    storage: MeshStorageMode,
    image: bevy::asset::AssetId<Image>,
}

/// Resource holding painting surfaces for each paintable mesh
#[derive(Resource)]
pub struct MeshPaintingResource {
    /// UV-based surfaces indexed by mesh_id
    uv_surfaces: HashMap<u32, MeshUvSurface>,
    pub(crate) uv_layers: HashMap<u32, painting::uv_layers::UvLayers>,
    pub(crate) shared_display_bytes: HashMap<u32, Vec<u8>>,
    pub(crate) shared_original_bytes: HashMap<u32, Option<Vec<u8>>>,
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
    image_conflicts: HashSet<u32>,
    display_bound: HashMap<u32, bool>,
    /// Mesh contents that each object's undo history was painted on.
    painted_geometry: HashMap<u32, u64>,
    surface_brush: SurfaceBrush,
}

impl Default for MeshPaintingResource {
    fn default() -> Self {
        Self::new()
    }
}

impl MeshPaintingResource {
    pub(crate) fn restore_uv_surface(&mut self, surface: MeshUvSurface) {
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
            image_conflicts: HashSet::new(),
            display_bound: HashMap::new(),
            painted_geometry: HashMap::new(),
            surface_brush: SurfaceBrush::default(),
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
    fn discard_uv_redo(&mut self) {
        self.history.redo.clear();
        for layers in self.uv_layers.values_mut() {
            layers.clear_redo();
        }
    }
    fn trim_shared_history(&mut self, keep: u32) {
        while self.history_bytes() > crate::mesh_uv_history::MAX_HISTORY_BYTES
            || self.history.undo.len()
                + self.history.redo.len()
                + self
                    .uv_layers
                    .values()
                    .map(|l| l.undo_count() + l.redo_count())
                    .sum::<usize>()
                > 128
        {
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
        surface
            .atlas
            .surface_mut()
            .pixels_mut()
            .copy_from_slice(&layers.active().working_pixels());
        let (w, h) = surface.dimensions();
        surface.atlas.mark_region_dirty(0, 0, w, h);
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
            self.discard_uv_redo();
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
            self.discard_uv_redo();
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
            return Err("UV preview exceeds the 32 MiB pending payload limit".into());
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
            self.discard_uv_redo();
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
    pub fn has_active_stroke(&self) -> bool {
        self.active_stroke.is_some()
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
        crate::mesh_uv_history::MAX_HISTORY_BYTES
    }
    pub fn history_conflicted(&self, id: u32) -> bool {
        self.blocked.contains(&id)
    }
    pub fn pending_history_bytes(&self) -> usize {
        self.active_stroke
            .as_ref()
            .and_then(|s| s.before.as_ref())
            .map_or(0, |p| p.len() * 16)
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
            if changed {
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
    fn begin(&mut self, entity: Entity, paintable: &PaintableMesh, before_bound: bool) -> bool {
        if self.has_active_stroke()
            || self.has_projection_preview()
            || self.blocked.contains(&paintable.mesh_id)
            || self
                .uv_layers
                .get(&paintable.mesh_id)
                .is_some_and(|l| l.paintable().is_err())
        {
            return false;
        }
        let (before, dimensions) = match paintable.storage_mode {
            MeshStorageMode::UvAtlas { resolution } => {
                let Some(surface) = self.uv_surfaces.get(&paintable.mesh_id) else {
                    return false;
                };
                if surface.dimensions() != resolution
                    || !surface
                        .atlas
                        .surface()
                        .pixels()
                        .iter()
                        .flatten()
                        .all(|p| p.is_finite() && (0.0..=1.0).contains(p))
                {
                    return false;
                }
                let count = surface.atlas.surface().pixels().len();
                if count.saturating_mul(32) > crate::mesh_uv_history::MAX_HISTORY_BYTES {
                    return false;
                }
                (Some(surface.atlas.surface().pixels().to_vec()), resolution)
            }
            MeshStorageMode::Ptex { .. } => (None, (0, 0)),
        };
        let target = self
            .uv_layers
            .get(&paintable.mesh_id)
            .map_or(UvPaintTarget::Color, |l| l.active().meta.paint_target);
        let color = if target == UvPaintTarget::Mask {
            let gray = painting::uv_layers::uv_luminance(self.brush_color);
            [gray, gray, gray, self.brush_color[3]]
        } else {
            self.brush_color
        };
        self.active_stroke = Some(ActiveMeshStroke {
            entity,
            mesh_id: paintable.mesh_id,
            before,
            dimensions,
            before_bound,
            layer: self
                .uv_layers
                .get(&paintable.mesh_id)
                .map(|l| l.document().active_layer),
            preset: self.brush_preset.clone(),
            path: SurfaceStroke::default(),
            surface: None,
            target,
            color,
            blend: self.blend_mode,
        });
        true
    }
    fn finish(&mut self, cancel: bool) {
        let Some(active) = self.active_stroke.take() else {
            return;
        };
        let Some(before) = active.before else {
            return;
        };
        let Some(surface) = self.uv_surfaces.get_mut(&active.mesh_id) else {
            return;
        };
        if surface.dimensions() != active.dimensions {
            self.history.clear_mesh(active.mesh_id);
            return;
        }
        let valid = surface
            .atlas
            .surface()
            .pixels()
            .iter()
            .flatten()
            .all(|p| p.is_finite() && (0.0..=1.0).contains(p));
        if cancel || !valid {
            surface
                .atlas
                .surface_mut()
                .pixels_mut()
                .copy_from_slice(&before);
            surface
                .atlas
                .mark_region_dirty(0, 0, active.dimensions.0, active.dimensions.1);
            self.display_bound
                .insert(active.mesh_id, active.before_bound);
            return;
        }
        if same_pixels(&before, surface.atlas.surface().pixels()) {
            return;
        }
        if let Some(layer_id) = active.layer {
            let result = self.uv_layers.get_mut(&active.mesh_id).unwrap().paint_on(
                layer_id,
                active.target,
                surface.atlas.surface().pixels().to_vec(),
            );
            if result.is_err() {
                surface
                    .atlas
                    .surface_mut()
                    .pixels_mut()
                    .copy_from_slice(&before);
                surface
                    .atlas
                    .mark_region_dirty(0, 0, active.dimensions.0, active.dimensions.1);
            }
            if matches!(result, Ok(true)) {
                self.discard_uv_redo();
            }
            self.trim_shared_history(active.mesh_id);
            self.sync_active_layer(active.mesh_id);
            return;
        }
        let entry = UvEntry::capture(
            active.mesh_id,
            active.dimensions,
            &before,
            surface.atlas.surface().pixels(),
            active.before_bound,
        );
        self.discard_uv_redo();
        self.history.reserve(entry.bytes());
        self.display_bound.insert(active.mesh_id, true);
        self.history.undo.push_back(entry);
        self.trim_shared_history(active.mesh_id);
    }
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
        app.init_resource::<MeshPaintingResource>()
            .init_resource::<SurfaceCache>()
            .add_systems(
                Update,
                (
                    setup_mesh_paint_textures,
                    sync_mesh_paint_owners,
                    process_mesh_paint_events,
                    upload_mesh_dirty_tiles,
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
    if redo { r.redo(id) } else { r.undo(id) }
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

/// Conservative conflict admission: a changed mesh invalidates that object's local
/// history. Entity/storage/texture replacement and duplicate IDs also invalidate it.
pub(crate) fn sync_mesh_paint_owners(world: &mut World) {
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
    let mut owners = HashMap::new();
    let mut blocked = HashSet::new();
    for (entity, p, mesh, texture, handle) in world
        .query::<(
            Entity,
            &PaintableMesh,
            &Mesh3d,
            &MeshPaintTexture,
            Option<&MeshMaterial3d<StandardMaterial>>,
        )>()
        .iter(world)
    {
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
            if (pending && !r.uv_layers.contains_key(&p.mesh_id))
                || material.is_none_or(|m| {
                    crate::uv_layer_scene::validate_display(world, entity, m).is_err()
                })
            {
                blocked.insert(p.mesh_id);
            }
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
                .unwrap_or_default(),
        );
        painting_res.shared_original_bytes.insert(
            paintable.mesh_id,
            original_texture
                .as_ref()
                .and_then(|h| images.get(h))
                .and_then(|i| i.data.clone()),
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
            needs_full_upload: false, // Don't upload until we have paint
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

fn apply_mesh_paint_events(
    mut mesh_paint_events: MessageReader<MeshPaintEvent>,
    mut painting_res: ResMut<MeshPaintingResource>,
    mesh_query: Query<(&PaintableMesh, &MeshPaintTexture)>,
    geometry: Query<(&Mesh3d, &GlobalTransform)>,
    meshes: Res<Assets<Mesh>>,
    mut cache: ResMut<SurfaceCache>,
) {
    for event in mesh_paint_events.read() {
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
                if paintable.mesh_id != *mesh_id
                    || !painting_res.begin(*mesh_entity, paintable, texture.has_paint)
                {
                    continue;
                }
                if let MeshStorageMode::UvAtlas { resolution } = paintable.storage_mode
                    && let Ok((mesh, transform)) = geometry.get(*mesh_entity)
                {
                    if let Some(contents) = cache.contents(&meshes, mesh.0.id()) {
                        painting_res.painted_geometry.insert(*mesh_id, contents);
                    }
                    painting_res.active_stroke.as_mut().unwrap().surface = cache
                        .atlas(&meshes, mesh.0.id(), resolution)
                        .map(|atlas| (atlas, Mat3::from(transform.affine().matrix3)));
                }
                painting_res.apply_stroke_input(hit, pressure);
            }
            MeshPaintEvent::StrokeMove {
                hit,
                pressure,
                speed: _,
            } => {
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
                painting_res.finish(false);
                debug!("Mesh stroke end");
            }
            MeshPaintEvent::StrokeCancel => {
                painting_res.finish(true);
                debug!("Mesh stroke cancelled");
            }
            MeshPaintEvent::StrokeBreak => {
                if let Some(active) = painting_res.active_stroke.as_mut() {
                    active.path.lift();
                }
            }
            MeshPaintEvent::History { mesh_entity, redo } => {
                if let Ok((p, _)) = mesh_query.get(*mesh_entity) {
                    if !painting_res.blocked.contains(&p.mesh_id)
                        && matches!(p.storage_mode, MeshStorageMode::UvAtlas { .. })
                    {
                        let _ = painting_res.exchange(p.mesh_id, *redo);
                    }
                }
            }
        }
    }
}

impl MeshPaintingResource {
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
        let mesh = atlas.mesh().clone();
        if hit.face_id as usize >= mesh.face_count() || !hit.barycentric.is_finite() {
            return;
        }
        let weights = hit.barycentric.max(Vec3::ZERO);
        let weights = weights / weights.element_sum().max(f32::MIN_POSITIVE);
        let p = mesh.face_positions(hit.face_id);
        let point = SurfacePoint {
            face: hit.face_id,
            barycentric: weights,
            position: p[0] * weights.x + p[1] * weights.y + p[2] * weights.z,
        };
        let Some(surface) = self.uv_surfaces.get_mut(&id) else {
            return;
        };
        let paint = SurfacePaint {
            color: active.color,
            blend: active.blend,
            discard_transparent_color: self.uv_layers.contains_key(&id),
        };
        let brush = &mut self.surface_brush;
        active
            .path
            .extend(&mesh, linear, &active.preset, point, pressure, |dab| {
                brush.apply(&atlas, linear, &dab, &paint, &mut surface.atlas);
            });
    }
}

/// Show changed paint on the objects, compositing it over their original look.
pub(crate) fn upload_mesh_dirty_tiles(
    mut painting_res: ResMut<MeshPaintingResource>,
    mut images: ResMut<Assets<Image>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut uploads: Option<ResMut<DirtyTileUploadBuffer>>,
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
        // Once the paint texture is on the material, only its changed tiles need
        // to reach the GPU. Everything else goes through a normal asset change,
        // which also rebuilds the material binding.
        let incremental =
            !display.full && display.bound && paint_texture.has_paint && uploads.is_some();
        let image = if incremental {
            images.bypass_change_detection().get_mut_untracked(image_id)
        } else {
            images.get_mut(image_id).map(|image| image.into_inner())
        };
        let Some(image) = image else {
            continue;
        };
        let bytes = image.data.get_or_insert_with(Vec::new);
        bytes.resize(display.byte_count, 0);
        // The witness is patched alongside so outside edits are still detected.
        let witness = painting_res.shared_display_bytes.entry(id).or_default();
        witness.resize(display.byte_count, 0);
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
        } else {
            // The asset change carries every pixel; older tiles must not follow it.
            if let Some(uploads) = uploads.as_mut() {
                uploads.discard(image_id);
            }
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
        painting_res
            .uv_surfaces
            .get_mut(&id)
            .unwrap()
            .atlas
            .take_dirty_tiles();
    }
    painting_res.image_tick = Some(images.last_changed());
}

type Region = (u32, u32, u32, u32);
/// Rows composed together when the whole atlas is needed.
const FULL_BAND: u32 = 64;

struct UvDisplay {
    patches: Vec<(Region, Vec<u8>)>,
    width: usize,
    byte_count: usize,
    full: bool,
    /// Whether the object should show paint at all.
    bound: bool,
}

fn copy_region(bytes: &mut [u8], width: usize, (x, y, w, h): Region, patch: &[u8]) {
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
            .is_none_or(|data| data.len() != byte_count)
        // The first paint also has to fill in the untouched original.
        || !texture.has_paint;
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
    let active = surface.atlas.surface().pixels();
    let document = painting.uv_layers.get(&mesh_id).map(|l| l.document());
    let compose = |region: Region| {
        let (x, y, w, h) = region;
        let pixels = match document {
            Some(document) => document.composite_active_region(Some(active), x, y, w, h),
            None => (y..y + h)
                .flat_map(|y| {
                    let start = y as usize * width as usize + x as usize;
                    active[start..start + w as usize].iter().copied()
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
    let patches = if full {
        crate::projection_mapping::in_parallel(regions.len(), |band| vec![compose(regions[band])])
    } else {
        regions.into_iter().map(compose).collect()
    };
    let bound = match document {
        Some(document) => document.has_visible_paint(Some(active)),
        None => painting
            .display_bound
            .get(&mesh_id)
            .copied()
            .unwrap_or(true),
    };
    Some(UvDisplay {
        patches,
        width: width as usize,
        byte_count,
        full,
        bound,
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

    fn legacy_commit(r: &mut MeshPaintingResource, size: u32, value: f32) {
        let p = PaintableMesh {
            mesh_id: 44,
            storage_mode: MeshStorageMode::UvAtlas {
                resolution: (size, size),
            },
        };
        assert!(r.begin(Entity::PLACEHOLDER, &p, false));
        r.uv_surfaces
            .get_mut(&44)
            .unwrap()
            .atlas
            .surface_mut()
            .pixels_mut()
            .fill([value, 0., 0., 1.]);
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
            assert!(r.begin(Entity::PLACEHOLDER, &p, true));
            r.finish(false); // no-op
            assert!(r.begin(Entity::PLACEHOLDER, &p, true));
            r.uv_surfaces
                .get_mut(&44)
                .unwrap()
                .atlas
                .surface_mut()
                .pixels_mut()[0] = [0.4, 0., 0., 1.];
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
    fn legacy_commit_enforces_combined_shared_history_byte_limit() {
        let mut r = MeshPaintingResource::default();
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
                .shared_display_bytes[&44],
            expected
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
