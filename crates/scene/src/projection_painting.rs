//! Canvas-to-UV projection. Each canvas owns a replaceable projection layer, so
//! live edits, erase, cancel, and undo never accumulate the same paint twice.
//! Target texels sample the source canvas through visible mesh geometry. This
//! inverse mapping avoids holes when an atlas is larger than the canvas image.

use bevy::asset::{AssetEventSystems, RenderAssetUsages};
use bevy::camera::visibility::VisibilitySystems;
use bevy::ecs::system::SystemParam;
use bevy::mesh::UvChannel;
use bevy::mesh::VertexAttributeValues;
use bevy::prelude::*;
use bevy::render::render_resource::{
    Extent3d, Face, PrimitiveTopology, TextureDimension, TextureFormat,
};
use bevy::transform::TransformSystems;
use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use painting::srgb::{linear_to_srgb, srgb_to_linear};
use painting::{
    FaceSides, MeshStorageMode,
    projection_target::{ProjectionTargetStorage, UvAtlasTarget},
};

use crate::camera::MainCamera;
use crate::canvas_plane::{ActiveCanvasPlane, CanvasPlane};
use crate::painting_system::{CanvasTexture, PaintingResource};
use crate::projection_mapping::{
    ProjectionContext, ProjectionMapping, ProjectionMesh, Receiver, SOURCE_TILE, build_mapping,
};
use crate::projection_mode::{ProjectionEvent, ProjectionMode, ProjectionTarget};
use crate::surface_cache::{SurfaceCache, visible_sides};

pub(crate) type ProjectionLayer = (u32, painting::plane::Plane<[f32; 4]>);

#[derive(Resource, Default)]
pub struct ProjectionTargets {
    /// Failure to prepare a pass is reported to its caller before any paint changes.
    unavailable: Option<String>,
    targets: HashMap<Entity, UvAtlasTarget>,
    textures: HashMap<Entity, Handle<Image>>,
    // Ascending plane IDs preserve canvas creation/layer order.
    layers: BTreeMap<u32, HashMap<Entity, painting::plane::Plane<[f32; 4]>>>,
    sessions: HashMap<u32, ProjectionSession>,
    appearances: HashMap<Entity, ProjectionAppearance>,
}

impl ProjectionTargets {
    pub(crate) fn document_material(
        &self,
        entity: Entity,
        handle: &Handle<StandardMaterial>,
        current: &StandardMaterial,
        materials: &Assets<StandardMaterial>,
    ) -> Result<StandardMaterial, String> {
        let Some(a) = self
            .appearances
            .get(&entity)
            .filter(|a| a.painted_handle.as_ref() == Some(handle))
        else {
            return Ok(current.clone());
        };
        if current.base_color != Color::WHITE
            || current.base_color_texture.as_ref() != self.textures.get(&entity)
        {
            return Err("Projected receiver base appearance was edited outside projection; clear/reapply projection before saving.".into());
        }
        let original = materials
            .get(&a.original_handle)
            .ok_or("Missing original projection material asset")?;
        let mut document = current.clone();
        document.base_color = original.base_color;
        document.base_color_texture = original.base_color_texture.clone();
        Ok(document)
    }
    #[cfg(feature = "mesh_painting")]
    pub(crate) fn validate_layer_migration(
        &self,
        world: &World,
        entity: Entity,
    ) -> Result<(), String> {
        let appearance = self
            .appearances
            .get(&entity)
            .ok_or("Missing acknowledged projection owner")?;
        if appearance.migration_conflicted {
            return Err("Projection display had an external edit before a partial upload; reopen its owned project".into());
        }
        let handle = world
            .get::<MeshMaterial3d<StandardMaterial>>(entity)
            .ok_or("Missing projection material")?;
        if appearance.painted_handle.as_ref() != Some(&handle.0) {
            return Err("The receiver is not owned by its published projection".into());
        }
        let material = world
            .resource::<Assets<StandardMaterial>>()
            .get(&handle.0)
            .ok_or("Missing projection material asset")?;
        if material.base_color != Color::WHITE
            || material.base_color_texture.as_ref() != self.textures.get(&entity)
        {
            return Err("Projection material was edited externally".into());
        }
        let images = world.resource::<Assets<Image>>();
        let target = self.get(entity).ok_or("Missing projection atlas")?;
        let resolution = target.resolution();
        let image = self
            .get_texture(entity)
            .and_then(|h| images.get(h))
            .ok_or("Missing projection display")?;
        crate::project_assets::ImageDocument::capture(image)?
            .validate_direct_uv(resolution.0, resolution.1)?;
        if image.data.as_ref() != appearance.published_bytes.as_ref()
            || appearance.published_bytes.is_none()
        {
            return Err("Projection display is pending or externally changed".into());
        }
        if appearance
            .original
            .base_color_texture
            .as_ref()
            .and_then(|h| images.get(h))
            .and_then(|i| i.data.as_ref())
            != appearance.original_bytes.as_ref()
        {
            return Err("Projection original image was edited externally".into());
        }
        let mut expected = vec![[0.; 4]; resolution.0 as usize * resolution.1 as usize];
        for layer in self
            .layers
            .values()
            .filter_map(|layers| layers.get(&entity))
        {
            for (dst, src) in expected.iter_mut().zip(layer.iter()) {
                *dst = over(*src, *dst);
            }
        }
        if !painting::uv_layers::same_uv_pixels(&expected, target.surface().surface().pixels()) {
            return Err("Projection atlas changed outside its raw source layers".into());
        }
        Ok(())
    }
    /// Borrow the exact mapped source pixels retained by a legacy Canvas layer.
    pub fn projection_layer_pixels(&self, plane_id: u32, entity: Entity) -> Option<&[[f32; 4]]> {
        self.layers
            .get(&plane_id)?
            .get(&entity)
            .map(|pixels| &pixels[..])
    }
    pub(crate) fn document_layers(&self, entity: Entity) -> Vec<ProjectionLayer> {
        self.layers
            .iter()
            .filter_map(|(&plane, layers)| {
                layers.get(&entity).map(|pixels| (plane, pixels.clone()))
            })
            .collect()
    }
    pub(crate) fn restore_document_layers(
        &mut self,
        entity: Entity,
        resolution: (u32, u32),
        layers: Vec<ProjectionLayer>,
    ) {
        // Every eligible mesh has a resolution, even if it has never received
        // paint. Keep those atlases lazy, just like newly added meshes.
        if layers.is_empty() {
            return;
        }
        self.get_or_create(entity, resolution);
        for (plane, pixels) in layers {
            self.layers.entry(plane).or_default().insert(entity, pixels);
        }
        self.composite_entity(entity);
    }
    pub fn get_or_create(&mut self, entity: Entity, resolution: (u32, u32)) -> &mut UvAtlasTarget {
        self.targets.entry(entity).or_insert_with(|| {
            let mut target = UvAtlasTarget::new(resolution.0, resolution.1);
            // The first image must include unpainted original-material texels.
            target.clear([0.0; 4]);
            target
        })
    }
    pub fn get(&self, entity: Entity) -> Option<&UvAtlasTarget> {
        self.targets.get(&entity)
    }
    pub fn get_mut(&mut self, entity: Entity) -> Option<&mut UvAtlasTarget> {
        self.targets.get_mut(&entity)
    }
    pub fn set_texture(&mut self, entity: Entity, handle: Handle<Image>) {
        self.textures.insert(entity, handle);
    }
    pub fn get_texture(&self, entity: Entity) -> Option<&Handle<Image>> {
        self.textures.get(&entity)
    }
    pub fn iter(&self) -> impl Iterator<Item = (Entity, &UvAtlasTarget)> {
        self.targets.iter().map(|(e, t)| (*e, t))
    }
    pub fn iter_mut(&mut self) -> impl Iterator<Item = (Entity, &mut UvAtlasTarget)> {
        self.targets.iter_mut().map(|(e, t)| (*e, t))
    }

    fn composite_layers(&mut self) {
        let entities: Vec<_> = self.targets.keys().copied().collect();
        for entity in entities {
            self.composite_entity(entity);
        }
    }

    fn composite_entity(&mut self, entity: Entity) {
        let Some(target) = self.targets.get_mut(&entity) else {
            return;
        };
        let layers = self.layers.values();
        let mut layers = layers.filter_map(|layers| layers.get(&entity)).peekable();
        // Most objects are never painted from a canvas.
        if layers.peek().is_none() && target.is_blank() {
            return;
        }
        let mut pixels = vec![[0.0; 4]; target.surface().surface().pixel_count()];
        for layer in layers {
            for (dst, src) in pixels.iter_mut().zip(layer.iter()) {
                *dst = over(*src, *dst);
            }
        }
        target.replace_pixels(&pixels);
    }

    fn composite_texels(&mut self, entity: Entity, texels: &[u32]) {
        let layers: Vec<_> = self
            .layers
            .values()
            .filter_map(|layers| layers.get(&entity))
            .collect();
        let Some(target) = self.targets.get_mut(&entity) else {
            return;
        };
        target.replace_texels(texels.iter().map(|&texel| {
            let pixel = layers
                .iter()
                .filter_map(|layer| layer.get(texel as usize))
                .fold([0.0; 4], |dst, src| over(*src, dst));
            (texel, pixel)
        }));
    }

    /// Original material and atlas size of an object showing canvas paint.
    #[cfg(feature = "mesh_painting")]
    pub(crate) fn painted_over(
        &self,
        entity: Entity,
    ) -> Option<(Handle<StandardMaterial>, (u32, u32))> {
        let appearance = self.appearances.get(&entity)?;
        let painted = self
            .layers
            .values()
            .filter_map(|layers| layers.get(&entity))
            .any(|pixels| pixels.iter().any(|p| p[3] > 0.0));
        painted.then(|| {
            (
                appearance.original_handle.clone(),
                self.targets[&entity].resolution(),
            )
        })
    }

    /// Whether paint from this canvas is on any object.
    #[cfg(feature = "atmosphere")]
    pub(crate) fn shows_plane(&self, plane_id: u32) -> bool {
        self.layers
            .get(&plane_id)
            .is_some_and(|layers| !layers.is_empty())
    }

    /// Whether canvas paint is what this object currently shows.
    #[cfg(feature = "mesh_painting")]
    pub(crate) fn displays(&self, entity: Entity) -> bool {
        self.appearances
            .get(&entity)
            .is_some_and(|a| a.painted_handle.is_some())
            && self.layers.values().any(|l| l.contains_key(&entity))
    }

    #[cfg(feature = "mesh_painting")]
    pub(crate) fn detach_shared(&mut self, entity: Entity, resolution: (u32, u32)) {
        for layers in self.layers.values_mut() {
            layers.remove(&entity);
        }
        self.appearances.remove(&entity);
        self.targets.remove(&entity);
        self.get_or_create(entity, resolution);
        self.sessions.clear();
    }
    fn clear(&mut self, entity: Option<Entity>) {
        for layer in self.layers.values_mut() {
            if let Some(entity) = entity {
                layer.remove(&entity);
            } else {
                layer.clear();
            }
        }
        // Keep source snapshots: a clear stays clear until the user edits or
        // explicitly projects again, even while live projection is enabled.
        self.composite_layers();
    }
}

struct ProjectionAppearance {
    original_handle: Handle<StandardMaterial>,
    original: StandardMaterial,
    painted_handle: Option<Handle<StandardMaterial>>,
    warned_unreadable: bool,
    migration_conflicted: bool,
    published_bytes: Option<Vec<u8>>,
    original_bytes: Option<Vec<u8>>,
}

#[derive(Clone, PartialEq)]
struct MeshStamp {
    entity: Entity,
    mesh: AssetId<Mesh>,
    /// Identity of the mesh's geometry and UVs, so edits in place are noticed.
    contents: Option<u64>,
    /// The present state of a surface that is moved by its painted height.
    displaced: Option<u64>,
    transform: Mat4,
    visible: bool,
    cull_mode: Option<Face>,
    resolution: Option<(u32, u32)>,
}
#[cfg(feature = "mesh_painting")]
#[derive(Resource, Default)]
pub(crate) struct PendingUvApplies(Vec<std::sync::Arc<UvApplyAdmission>>);
#[cfg(feature = "mesh_painting")]
struct UvApplyAdmission {
    source: Entity,
    receiver: Entity,
    layer: u32,
    paint_target: painting::uv_layers::UvPaintTarget,
    context: ProjectionContext,
    geometry: Vec<MeshStamp>,
    pixels: Vec<[f32; 4]>,
}
#[cfg(feature = "mesh_painting")]
impl PendingUvApplies {
    pub(crate) fn bytes(&self) -> usize {
        self.0
            .iter()
            .enumerate()
            .filter(|(i, v)| !self.0[..*i].iter().any(|p| std::sync::Arc::ptr_eq(p, v)))
            .map(|(_, v)| v.pixels.len() * 16 + v.geometry.len() * std::mem::size_of::<MeshStamp>())
            .sum()
    }
}
#[cfg(feature = "mesh_painting")]
#[derive(Resource, Default)]
pub(crate) struct LiveUvPreview {
    admission: Option<std::sync::Arc<UvApplyAdmission>>,
    rendered: bool,
}
#[cfg(feature = "mesh_painting")]
impl LiveUvPreview {
    pub(crate) fn bytes(&self) -> usize {
        self.admission.as_ref().map_or(0, |a| {
            a.pixels.len() * 16 + a.geometry.len() * std::mem::size_of::<MeshStamp>()
        })
    }
    pub(crate) fn unshared_bytes(&self, pending: Option<&PendingUvApplies>) -> usize {
        if self.admission.as_ref().is_some_and(|a| {
            pending.is_some_and(|p| p.0.iter().any(|v| std::sync::Arc::ptr_eq(v, a)))
        }) {
            0
        } else {
            self.bytes()
        }
    }
    pub(crate) fn active(&self) -> bool {
        self.admission.is_some()
    }
}
#[cfg(feature = "mesh_painting")]
pub(crate) fn begin_uv_preview(world: &mut World) -> Result<(), String> {
    if crate::brush_presets::active(world)
        || world
            .get_resource::<crate::FrontendScenePointerInput>()
            .is_some_and(|p| p.has_scene_press())
    {
        return Err("Finish or cancel the source stroke before live UV preview".into());
    }
    if world.resource::<crate::PaintMode>().target != pentimento_ipc::PaintTarget::Canvas {
        return Err("Choose Canvas projection before live UV preview".into());
    }
    if world
        .get_resource::<LiveUvPreview>()
        .is_some_and(|p| p.active())
    {
        return Ok(());
    }
    if world
        .get_resource::<PendingUvApplies>()
        .is_some_and(|p| !p.0.is_empty())
    {
        return Err("Wait for pending UV Apply".into());
    }
    crate::mesh_painting_system::sync_mesh_paint_owners(world);
    admit_uv_apply(world)?;
    let admission = world.resource_mut::<PendingUvApplies>().0.pop().unwrap();
    let id = world
        .get::<crate::PaintableMesh>(admission.receiver)
        .ok_or("Missing receiver")?
        .mesh_id;
    world
        .resource_mut::<crate::MeshPaintingResource>()
        .begin_projection_preview(id)?;
    world.insert_resource(LiveUvPreview {
        admission: Some(admission),
        rendered: false,
    });
    let mut mode = world.resource_mut::<ProjectionMode>();
    mode.live_projection = true;
    mode.enabled = true;
    world.resource_mut::<crate::PaintMode>().target_notice=Some("Live UV preview is staged on the selected layer. Apply commits once and pauses live; Cancel preview discards it while retaining Canvas edits.".into());
    Ok(())
}
#[cfg(feature = "mesh_painting")]
pub(crate) fn cancel_uv_preview(world: &mut World) {
    if !world
        .get_resource::<LiveUvPreview>()
        .is_some_and(|p| p.active())
    {
        return;
    }
    // UI can run after the ordinary Update owner guard. Recheck exact current
    // image bytes synchronously before scheduling any baseline rollback.
    crate::mesh_painting_system::sync_mesh_paint_owners(world);
    world
        .resource_mut::<crate::MeshPaintingResource>()
        .cancel_projection_preview();
    world.insert_resource(LiveUvPreview::default());
    if let Some(mut p) = world.get_resource_mut::<PendingUvApplies>() {
        p.0.clear();
    }
    if let Some(mut events) = world.get_resource_mut::<Messages<ProjectionEvent>>() {
        events.clear();
    }
    if let Some(mut mode) = world.get_resource_mut::<ProjectionMode>() {
        mode.live_projection = false;
        mode.enabled = false;
    }
    world.resource_mut::<crate::PaintMode>().target_notice =
        Some("UV preview cancelled. Canvas edits retained.".into());
}
#[cfg(feature = "mesh_painting")]
fn stop_uv_preview(
    shared: &mut crate::MeshPaintingResource,
    live: &mut LiveUvPreview,
    mode: &mut ProjectionMode,
) {
    shared.cancel_projection_preview();
    *live = LiveUvPreview::default();
    mode.live_projection = false;
    mode.enabled = false;
}
#[cfg(feature = "mesh_painting")]
pub(crate) fn admit_uv_apply(world: &mut World) -> Result<(), String> {
    if !world.contains_resource::<bevy::ecs::message::Messages<ProjectionEvent>>() {
        return Err("Canvas projection is unavailable in this editor build".into());
    }
    let receiver = world
        .resource::<crate::PaintMode>()
        .direct_target
        .ok_or("Select a UV receiver")?;
    let id = world
        .get::<crate::PaintableMesh>(receiver)
        .ok_or("Missing UV receiver")?
        .mesh_id;
    let layer = world
        .resource::<crate::MeshPaintingResource>()
        .uv_layers(id)
        .ok_or("Enable UV layers")?
        .document()
        .active_layer;
    let paint_target = world
        .resource::<crate::MeshPaintingResource>()
        .uv_layers(id)
        .unwrap()
        .active()
        .meta
        .paint_target;
    let source = world
        .resource::<ActiveCanvasPlane>()
        .entity
        .ok_or("Choose a source canvas")?;
    let plane = world
        .get::<CanvasPlane>(source)
        .ok_or("Missing source canvas")?;
    let plane_id = plane.plane_id;
    let canvas = world
        .get::<GlobalTransform>(source)
        .ok_or("Wait for canvas transform settlement")?;
    let context_base = (
        canvas.to_matrix().inverse(),
        Vec2::new(plane.world_width, plane.world_height),
        UVec2::new(plane.width, plane.height),
        plane.paint_camera_pos,
    );
    let (camera, invert_culling) = world
        .query_filtered::<(&GlobalTransform, Option<&Camera>), With<MainCamera>>()
        .single(world)
        .map(|(t, c)| (t.translation(), c.is_some_and(|c| c.invert_culling)))
        .map_err(|_| "Wait for the main camera")?;
    let context = ProjectionContext {
        camera: context_base.3.unwrap_or(camera),
        invert_culling,
        world_to_canvas: context_base.0,
        size: context_base.1,
        resolution: context_base.2,
    };
    world.init_resource::<SurfaceCache>();
    // The canvas paints every object it covers. Ready them before their geometry
    // is pinned, since that can rearrange their UVs.
    if world
        .get_resource::<PendingUvApplies>()
        .is_none_or(|p| p.0.is_empty())
        && !world
            .get_resource::<LiveUvPreview>()
            .is_some_and(|p| p.active())
        && world.contains_resource::<ProjectionTargets>()
    {
        prepare_targets(world, true)?;
    }
    let mut query = world.query_filtered::<(
        Entity,
        &Mesh3d,
        &GlobalTransform,
        Option<&ProjectionTarget>,
        Option<&InheritedVisibility>,
        &MeshMaterial3d<StandardMaterial>,
        MovedBy,
    ), (Without<CanvasPlane>, Whole)>();
    let mut geometry: Vec<_> =
        world.resource_scope(|world, mut cache: Mut<SurfaceCache>| -> Result<_, String> {
            let meshes = world
                .get_resource_ref::<Assets<Mesh>>()
                .ok_or("Mesh assets unavailable")?;
            let materials = world.resource::<Assets<StandardMaterial>>();
            Ok(query
                .iter(world)
                .filter_map(
                    |(entity, mesh, transform, target, visible, material, moved)| {
                        Some(geometry_stamp(
                            &mut cache,
                            &meshes,
                            entity,
                            mesh.0.id(),
                            transform.to_matrix(),
                            visible.is_none_or(|v| v.get()),
                            materials.get(&material.0)?,
                            target,
                            moved,
                        ))
                    },
                )
                .collect())
        })?;
    geometry.sort_unstable_by_key(|g| g.entity.to_bits());
    if let Some(pin) = world
        .get_resource::<LiveUvPreview>()
        .and_then(|p| p.admission.as_ref())
    {
        if pin.source != source
            || pin.receiver != receiver
            || pin.layer != layer
            || pin.paint_target != paint_target
            || pin.context != context
            || pin.geometry != geometry
        {
            return Err("UV preview mapping changed; cancel preview before retrying".into());
        }
    }
    if let Some(previous) = world
        .get_resource::<PendingUvApplies>()
        .and_then(|p| p.0.last())
        .cloned()
    {
        if previous.source != source
            || previous.receiver != receiver
            || previous.layer != layer
            || previous.paint_target != paint_target
            || previous.context != context
            || previous.geometry != geometry
        {
            return Err("Wait for pending Apply before changing its source or mapping".into());
        }
        let mut pending = world.resource_mut::<PendingUvApplies>();
        if pending.0.len() >= 128 {
            return Err("Wait until the pictures applied before are on their object".into());
        }
        pending.0.push(previous);
        return Ok(());
    }
    let mut painting = world.resource_mut::<PaintingResource>();
    let pipeline = painting
        .get_pipeline_mut(plane_id)
        .ok_or("Wait for source canvas setup")?;
    pipeline.layers.composite();
    let source_pixels = pipeline.layers.composited_surface().surface().pixels();
    let bytes = size_of_val(source_pixels).saturating_add(size_of_val(&geometry[..]));
    painting::memory::room_for(bytes as u64)
        .map_err(|e| format!("Cannot project this canvas. {e}"))?;
    let mut pixels = Vec::new();
    pixels
        .try_reserve_exact(source_pixels.len())
        .map_err(|e| format!("Cannot allocate the projected paint. {e}"))?;
    pixels.extend_from_slice(source_pixels);
    let admission = UvApplyAdmission {
        source,
        receiver,
        layer,
        paint_target,
        context,
        geometry,
        pixels,
    };
    let admission = std::sync::Arc::new(admission);
    // Apply and live provenance share this bounded source snapshot. Replace
    // the older live snapshot only after its pinned mapping validates.
    if let Some(mut live) = world.get_resource_mut::<LiveUvPreview>() {
        if live.active() {
            live.admission = Some(admission.clone());
        }
    }
    world.init_resource::<PendingUvApplies>();
    world.resource_mut::<PendingUvApplies>().0.push(admission);
    Ok(())
}

/// The latest projection of one canvas.
struct ProjectionSession {
    context: ProjectionContext,
    geometry: Vec<MeshStamp>,
    mapping: ProjectionMapping,
    /// Canvas pixels last projected, and the composite revision they came from.
    source: Vec<[f32; 4]>,
    revision: u64,
    /// Projected atlas of each receiver, kept current with `source`.
    values: HashMap<Entity, painting::plane::Plane<[f32; 4]>>,
}

impl ProjectionSession {
    /// Take over changed canvas pixels; returns the canvas tiles that differ.
    fn refresh_source(&mut self, layers: &painting::layer::LayerStack) -> Vec<UVec2> {
        let pixels = layers.composited_surface().surface().pixels();
        let (candidates, revision) = layers.composite_changes(self.revision);
        self.revision = revision;
        if self.source.len() != pixels.len() {
            self.source = pixels.to_vec();
            return candidates.into_iter().map(UVec2::from).collect();
        }
        let size = self.context.resolution;
        let mut changed = Vec::new();
        for tile in candidates.into_iter().map(UVec2::from) {
            let low = tile * SOURCE_TILE;
            let high = (low + SOURCE_TILE).min(size);
            let mut differs = false;
            for y in low.y..high.y {
                let row = (y * size.x + low.x) as usize..(y * size.x + high.x) as usize;
                let (old, new) = (&mut self.source[row.clone()], &pixels[row]);
                if old != new {
                    old.copy_from_slice(new);
                    differs = true;
                }
            }
            if differs {
                changed.push(tile);
            }
        }
        changed
    }
}

/// The painted height that moves a surface, and what keeps its pieces apart from the
/// objects of the scene.
#[cfg(feature = "mesh_painting")]
type MovedBy<'a> = Option<&'a crate::painted_height::Displaced>;
#[cfg(feature = "mesh_painting")]
type Whole = Without<crate::painted_height::HeightPiece>;
#[cfg(not(feature = "mesh_painting"))]
type MovedBy<'a> = ();
#[cfg(not(feature = "mesh_painting"))]
type Whole = ();

#[cfg(feature = "mesh_painting")]
fn revision(displaced: MovedBy) -> Option<u64> {
    displaced.filter(|d| d.is_shown()).map(|d| d.revision())
}
#[cfg(not(feature = "mesh_painting"))]
fn revision((): MovedBy) -> Option<u64> {
    None
}

/// The surface that is seen, if it is not that of the mesh, and its texture layout.
#[cfg(feature = "mesh_painting")]
fn moved_surface(displaced: MovedBy) -> Option<std::sync::Arc<painting::SurfaceMesh>> {
    displaced.and_then(|d| d.whole())
}
#[cfg(not(feature = "mesh_painting"))]
fn moved_surface((): MovedBy) -> Option<std::sync::Arc<painting::SurfaceMesh>> {
    None
}

#[allow(clippy::too_many_arguments)]
fn geometry_stamp(
    cache: &mut SurfaceCache,
    meshes: &impl crate::surface_cache::MeshAssets,
    entity: Entity,
    mesh: AssetId<Mesh>,
    transform: Mat4,
    visible: bool,
    material: &StandardMaterial,
    target: Option<&ProjectionTarget>,
    displaced: MovedBy,
) -> MeshStamp {
    MeshStamp {
        entity,
        mesh,
        // Hidden geometry cannot affect the projection until it is shown.
        contents: visible.then(|| cache.contents(meshes, mesh)).flatten(),
        displaced: revision(displaced),
        transform,
        visible,
        cull_mode: material.cull_mode,
        resolution: target.and_then(|target| match target.storage_mode {
            MeshStorageMode::UvAtlas { resolution } => Some(resolution),
            _ => None,
        }),
    }
}

// Apply runs after Update uploads. A plugin/external edit may happen later in
// that frame, so validate exact current owners again at the commit boundary.
#[cfg(feature = "mesh_painting")]
fn validate_pending_uv_owners(world: &mut World) {
    if world
        .get_resource::<LiveUvPreview>()
        .is_some_and(|p| p.active())
        || world
            .get_resource::<PendingUvApplies>()
            .is_some_and(|p| p.bytes() > 0)
    {
        crate::mesh_painting_system::sync_mesh_paint_owners(world);
    }
}

/// Save may arrive in Update before transform propagation and live projection.
/// Compare authoring inputs to the existing mapping snapshot without replaying it.
pub(crate) fn document_projection_settled(world: &mut World) -> bool {
    if !world
        .get_resource::<ProjectionMode>()
        .is_some_and(|m| m.live_projection)
    {
        return true;
    }
    let Some(entity) = world
        .get_resource::<ActiveCanvasPlane>()
        .and_then(|a| a.entity)
    else {
        return true;
    };
    let Some(plane) = world.get::<CanvasPlane>(entity) else {
        return false;
    };
    let plane_id = plane.plane_id;
    let Some(transform) = world.get::<Transform>(entity) else {
        return false;
    };
    if world.get::<ChildOf>(entity).is_some() {
        return false;
    }
    let mut context = ProjectionContext {
        camera: plane.paint_camera_pos.unwrap_or(Vec3::ZERO),
        invert_culling: false,
        world_to_canvas: GlobalTransform::from(*transform).to_matrix().inverse(),
        size: Vec2::new(plane.world_width, plane.world_height),
        resolution: UVec2::new(plane.width, plane.height),
    };
    let pinned_camera = plane.paint_camera_pos.is_some();
    let mut camera_query = world.query_filtered::<(
        &GlobalTransform,
        Option<&crate::OrbitCamera>,
        Option<&Camera>,
    ), With<MainCamera>>();
    let Ok((camera, orbit, view)) = camera_query.single(world) else {
        return false;
    };
    if !pinned_camera {
        context.camera = orbit.map_or_else(|| camera.translation(), |o| o.calculate_position());
    }
    context.invert_culling = view.is_some_and(|v| v.invert_culling);
    let mut query = world.query_filtered::<(
        Entity,
        &Mesh3d,
        &GlobalTransform,
        Option<&Transform>,
        Option<&ChildOf>,
        Option<&ProjectionTarget>,
        Option<&InheritedVisibility>,
        Option<&Visibility>,
        &MeshMaterial3d<StandardMaterial>,
        MovedBy,
    ), (Without<CanvasPlane>, Whole)>();
    world.init_resource::<SurfaceCache>();
    // Asset edits can precede publication of their Modified messages, so stamps
    // identify the actual contents, including UV-less occluders.
    let geometry = world.resource_scope(|world, mut cache: Mut<SurfaceCache>| {
        let meshes = world.get_resource_ref::<Assets<Mesh>>()?;
        let materials = world.get_resource::<Assets<StandardMaterial>>()?;
        let mut geometry = Vec::new();
        for (entity, mesh, global, local, parent, target, inherited, visibility, material, moved) in
            query.iter(world)
        {
            // Project v1 rejects parented authoring objects rather than using stale globals.
            if parent.is_some() {
                return None;
            }
            let Some(material) = materials.get(&material.0) else {
                continue;
            };
            geometry.push(geometry_stamp(
                &mut cache,
                &meshes,
                entity,
                mesh.0.id(),
                local.map_or_else(
                    || global.to_matrix(),
                    |t| GlobalTransform::from(*t).to_matrix(),
                ),
                visibility.map_or_else(
                    || inherited.is_none_or(|v| v.get()),
                    |v| *v != Visibility::Hidden,
                ),
                material,
                target,
                moved,
            ));
        }
        geometry.sort_unstable_by_key(|stamp| stamp.entity.to_bits());
        Some(geometry)
    });
    let Some(geometry) = geometry else {
        return false;
    };
    let Some(pipeline) = world
        .get_resource::<PaintingResource>()
        .and_then(|p| p.get_pipeline(plane_id))
    else {
        return false;
    };
    let source = pipeline.layers.document_composite_pixels();
    world
        .get_resource::<ProjectionTargets>()
        .and_then(|t| t.sessions.get(&plane_id))
        .is_some_and(|s| s.source == source && s.context == context && s.geometry == geometry)
}

/// Source-over for associated alpha, the form in which paint is stored.
/// Hidden color under zero alpha contributes nothing.
fn over(src: [f32; 4], dst: [f32; 4]) -> [f32; 4] {
    painting::uv_layers::uv_over(src, dst)
}

pub struct ProjectionPaintingPlugin;
impl Plugin for ProjectionPaintingPlugin {
    fn build(&self, app: &mut App) {
        #[cfg(feature = "mesh_painting")]
        app.init_resource::<LiveUvPreview>();
        app.init_resource::<ProjectionTargets>()
            .init_resource::<SurfaceCache>()
            .add_systems(
                PostUpdate,
                (
                    register_projection_targets,
                    prepare_projection_targets,
                    #[cfg(feature = "mesh_painting")]
                    validate_pending_uv_owners,
                    live_projection_system,
                    upload_projection_textures,
                    projection_native_inspection,
                )
                    .chain()
                    .after(TransformSystems::Propagate)
                    .after(VisibilitySystems::VisibilityPropagate)
                    .after(AssetEventSystems),
            );
    }
}

#[cfg(feature = "mesh_painting")]
type PaintStorage = Option<&'static crate::PaintableMesh>;
#[cfg(not(feature = "mesh_painting"))]
type PaintStorage = ();

type NewProjectionMeshes<'w, 's> = Query<
    'w,
    's,
    (
        Entity,
        &'static Mesh3d,
        &'static MeshMaterial3d<StandardMaterial>,
        PaintStorage,
    ),
    (Without<ProjectionTarget>, Without<CanvasPlane>, Paintable),
>;

/// Scenery cannot be selected. It hides what lies behind it, but takes no paint
/// from the canvas, just as strokes in 3D leave it alone.
#[cfg(all(feature = "selection", feature = "mesh_painting"))]
type Paintable = Or<(With<crate::Selectable>, With<crate::PaintableMesh>)>;
#[cfg(all(feature = "selection", not(feature = "mesh_painting")))]
type Paintable = With<crate::Selectable>;
#[cfg(not(feature = "selection"))]
type Paintable = ();

fn register_projection_targets(
    mut commands: Commands,
    meshes: Res<Assets<Mesh>>,
    materials: Res<Assets<StandardMaterial>>,
    images: Res<Assets<Image>>,
    query: NewProjectionMeshes,
) {
    for (entity, handle, material, storage) in &query {
        #[cfg(feature = "mesh_painting")]
        let painted = storage.and_then(|p| match p.storage_mode {
            MeshStorageMode::UvAtlas { resolution } => Some(resolution),
            _ => None,
        });
        #[cfg(not(feature = "mesh_painting"))]
        let ((), painted) = (storage, None);
        let Some(mesh) = meshes.get(&handle.0) else {
            continue;
        };
        if mesh.primitive_topology() != PrimitiveTopology::TriangleList {
            continue;
        }
        // Direct and projected paint share one atlas size, so they can be merged.
        let resolution = painted
            .or_else(|| {
                let texture = materials.get(&material.0)?.base_color_texture.as_ref()?;
                let size = images.get(texture)?.texture_descriptor.size;
                // Preserve long, narrow maps too. A tiny swatch can use the
                // working resolution of an untextured mesh.
                (size.width.max(size.height) >= 256).then_some((size.width, size.height))
            })
            .unwrap_or((DEFAULT_EDGE, DEFAULT_EDGE));
        commands
            .entity(entity)
            .insert(ProjectionTarget::uv_atlas(resolution));
    }
}

/// Atlas edge for objects without a texture of their own.
const DEFAULT_EDGE: u32 = 1024;

/// Create paint storage for the objects about to receive projected paint.
/// Nothing is allocated or changed until the user projects.
fn prepare_projection_targets(
    world: &mut World,
    mut cursor: Local<bevy::ecs::message::MessageCursor<ProjectionEvent>>,
) {
    let requested = world
        .get_resource::<Messages<ProjectionEvent>>()
        .is_some_and(|events| {
            cursor.read(events).fold(false, |wanted, event| {
                wanted
                    || matches!(
                        event,
                        ProjectionEvent::ProjectToScene
                            | ProjectionEvent::SetLiveProjection { enabled: true }
                    )
            })
        });
    let has_canvas = world
        .get_resource::<ActiveCanvasPlane>()
        .is_some_and(|active| active.entity.is_some());
    #[allow(unused_mut)]
    let mut wanted = has_canvas
        && (requested
            || world
                .get_resource::<ProjectionMode>()
                .is_some_and(|mode| mode.live_projection));
    // Those write only to their pinned layered receiver, whose mapping would be
    // rejected if other objects changed underneath it.
    #[cfg(feature = "mesh_painting")]
    if world
        .get_resource::<LiveUvPreview>()
        .is_some_and(|p| p.active())
        || world
            .get_resource::<PendingUvApplies>()
            .is_some_and(|p| !p.0.is_empty())
    {
        wanted = false;
    }
    let failure = prepare_targets(world, wanted).err();
    world.resource_mut::<ProjectionTargets>().unavailable = failure;
}

/// Give every visible object that can take projected paint an atlas for it if
/// `wanted`, and in any case those that hold some already.
/// A headless host exports the installed project before a first frame can
/// prepare the saved projection layers and upload their composite.
#[cfg(all(feature = "atmosphere", not(target_arch = "wasm32")))]
pub(crate) fn restore_appearance(world: &mut World) -> Result<(), String> {
    use bevy::ecs::system::RunSystemOnce;
    if !world.resource::<ProjectionTargets>().layers.is_empty() {
        prepare_targets(world, false)?;
        world
            .run_system_once(upload_projection_textures)
            .map_err(|e| e.to_string())?;
    }
    Ok(())
}

fn prepare_targets(world: &mut World, wanted: bool) -> Result<(), String> {
    let mut query = world.query_filtered::<(
        Entity,
        Ref<ProjectionTarget>,
        &MeshMaterial3d<StandardMaterial>,
        Option<&InheritedVisibility>,
    ), Without<CanvasPlane>>();
    let candidates: Vec<_> = query
        .iter(world)
        .map(|(entity, target, material, visible)| {
            (
                entity,
                target.storage_mode,
                material.0.clone(),
                visible.is_none_or(|v| v.get()),
                target.is_added(),
            )
        })
        .collect();
    let targets = world.resource::<ProjectionTargets>();
    let edge = crate::graphics_limits::texture_edge(world);
    let mut bytes = 0u64;
    let mut scratch = 0;
    for &(entity, storage, ref handle, visible, _) in &candidates {
        let MeshStorageMode::UvAtlas { resolution: (w, h) } = storage else {
            continue;
        };
        if targets.get_texture(entity).is_some()
            || !(wanted && visible
                || targets
                    .layers
                    .values()
                    .any(|layer| layer.contains_key(&entity)))
        {
            continue;
        }
        crate::graphics_limits::texture((w, h), edge)?;
        let texels = u64::from(w) * u64::from(h);
        // CPU paint and the display and baseline textures. UV layout is done
        // on one receiver at a time, so its workspace need only fit once.
        let material = world
            .get_resource::<Assets<StandardMaterial>>()
            .and_then(|materials| materials.get(handle));
        let source = material
            .and_then(|material| material.base_color_texture.as_ref())
            .and_then(|texture| world.get_resource::<Assets<Image>>()?.get(texture));
        let stride = if material
            .is_some_and(|m| crate::paint_pixels::extended(m.base_color.to_linear().to_f32_array()))
            || source
                .is_some_and(|image| image.texture_descriptor.format == TextureFormat::Rgba16Float)
        {
            8
        } else {
            4
        };
        let baseline = source
            .and_then(|image| image.data.as_ref())
            .map_or(0, |data| data.len() as u64);
        bytes = bytes
            .saturating_add(texels * (16 + 2 * stride))
            .saturating_add(baseline);
        scratch = scratch.max(texels * 96);
    }
    painting::memory::room_for(bytes.saturating_add(scratch))
        .map_err(|error| format!("Cannot prepare these projection targets. {error}"))?;
    for (entity, storage, material, visible, added) in candidates {
        #[cfg(feature = "mesh_painting")]
        if world
            .get_resource::<crate::MeshPaintingResource>()
            .is_some_and(|r| r.shared_id_for_entity(entity).is_some())
        {
            if let Some(texture) = world.get::<crate::MeshPaintTexture>(entity)
                && let MeshStorageMode::UvAtlas { resolution } = storage
            {
                let texture = texture.image_handle.clone();
                let mut targets = world.resource_mut::<ProjectionTargets>();
                targets.get_or_create(entity, resolution);
                targets.set_texture(entity, texture.clone());
                let mut target = world.get_mut::<ProjectionTarget>(entity).unwrap();
                if target.texture_handle.as_ref() != Some(&texture) {
                    target.texture_handle = Some(texture);
                }
            }
            continue;
        }
        let targets = world.resource::<ProjectionTargets>();
        let restored = targets.layers.values().any(|l| l.contains_key(&entity));
        if targets.get_texture(entity).is_some() || !(restored || wanted && visible) {
            continue;
        }
        let MeshStorageMode::UvAtlas { resolution } = storage else {
            if added {
                warn!(
                    "PTex projection is unsupported for {entity:?}; use a mesh with UV0 and a UV atlas target"
                );
            }
            continue;
        };
        if let Err(message) = create_target(world, entity, &material, resolution, restored) {
            debug!("{entity:?} cannot receive projected paint: {message}");
        }
    }
    Ok(())
}

fn create_target(
    world: &mut World,
    entity: Entity,
    material: &Handle<StandardMaterial>,
    (width, height): (u32, u32),
    restored: bool,
) -> Result<(), String> {
    crate::graphics_limits::texture((width, height), crate::graphics_limits::texture_edge(world))?;
    let original = world
        .get_resource::<Assets<StandardMaterial>>()
        .and_then(|m| m.get(material))
        .ok_or("material is not ready")?
        .clone();
    if original.base_color_channel != UvChannel::Uv0
        || original.uv_transform != bevy::math::Affine2::IDENTITY
    {
        return Err("projection needs untransformed UV0".into());
    }
    // Saved or existing paint already depends on the current layout. Objects whose
    // textures share stacked UVs keep them and repeat the paint the same way.
    #[cfg(feature = "mesh_painting")]
    let fixed_layout = restored || world.get::<crate::MeshPaintTexture>(entity).is_some();
    #[cfg(not(feature = "mesh_painting"))]
    let fixed_layout = restored;
    if !fixed_layout
        && let Err(message) = crate::uv_layout::separate(world, entity, &original, (width, height))
    {
        debug!("{entity:?} keeps its UV layout for projection: {message}");
    }
    let float = crate::paint_pixels::extended(original.base_color.to_linear().to_f32_array())
        || original
            .base_color_texture
            .as_ref()
            .and_then(|h| world.resource::<Assets<Image>>().get(h))
            .is_some_and(|i| i.texture_descriptor.format == TextureFormat::Rgba16Float);
    let image = Image::new_fill(
        Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        TextureDimension::D2,
        if float { &[0; 8] } else { &[0; 4] },
        if float {
            TextureFormat::Rgba16Float
        } else {
            TextureFormat::Rgba8UnormSrgb
        },
        RenderAssetUsages::MAIN_WORLD | RenderAssetUsages::RENDER_WORLD,
    );
    let mut images = world.resource_mut::<Assets<Image>>();
    let original_bytes = original
        .base_color_texture
        .as_ref()
        .and_then(|h| images.get(h))
        .and_then(|i| i.data.clone());
    let published_bytes = image.data.clone();
    let texture = images.add(image);
    let mut targets = world.resource_mut::<ProjectionTargets>();
    targets.get_or_create(entity, (width, height));
    targets.set_texture(entity, texture.clone());
    targets.appearances.insert(
        entity,
        ProjectionAppearance {
            original_handle: material.clone(),
            original,
            painted_handle: None,
            warned_unreadable: false,
            migration_conflicted: false,
            published_bytes,
            original_bytes,
        },
    );
    world
        .get_mut::<ProjectionTarget>(entity)
        .ok_or("missing projection target")?
        .texture_handle = Some(texture);
    Ok(())
}

type ProjectionMeshQuery<'w, 's> = Query<
    'w,
    's,
    (
        Entity,
        &'static Mesh3d,
        &'static GlobalTransform,
        Option<&'static ProjectionTarget>,
        Option<&'static InheritedVisibility>,
        &'static MeshMaterial3d<StandardMaterial>,
        MovedBy<'static>,
    ),
    (
        Without<CanvasPlane>,
        With<MeshMaterial3d<StandardMaterial>>,
        Whole,
    ),
>;

#[derive(SystemParam)]
struct ProjectionScene<'w, 's> {
    active: Res<'w, ActiveCanvasPlane>,
    canvases: Query<
        'w,
        's,
        (
            &'static CanvasPlane,
            &'static GlobalTransform,
            Option<&'static CanvasTexture>,
        ),
    >,
    mesh_query: ProjectionMeshQuery<'w, 's>,
    meshes: Res<'w, Assets<Mesh>>,
    materials: Res<'w, Assets<StandardMaterial>>,
    camera: Query<'w, 's, (&'static GlobalTransform, Option<&'static Camera>), With<MainCamera>>,
}

fn reject_projection(
    mode: &mut ProjectionMode,
    out: Option<&mut crate::OutboundUiMessages>,
    message: String,
) {
    mode.enabled = false;
    mode.live_projection = false;
    if let Some(out) = out {
        out.send(pentimento_ipc::BevyToUi::Error {
            code: "uv_projection_rejected".into(),
            message,
        });
    } else {
        warn!("{message}");
    }
}

fn live_projection_system(
    #[cfg(feature = "mesh_painting")] mut shared: Option<ResMut<crate::MeshPaintingResource>>,
    #[cfg(feature = "mesh_painting")] mut paint_mode: Option<ResMut<crate::PaintMode>>,
    mut outbound: Option<ResMut<crate::OutboundUiMessages>>,
    #[cfg(feature = "mesh_painting")] mut live_preview: Option<ResMut<LiveUvPreview>>,
    #[cfg(feature = "mesh_painting")] pending_applies: Option<ResMut<PendingUvApplies>>,
    window_events: Option<Res<Messages<bevy::window::WindowEvent>>>,
    primary_window: Query<(Entity, &Window), With<bevy::window::PrimaryWindow>>,
    mut window_cursor: Local<bevy::ecs::message::MessageCursor<bevy::window::WindowEvent>>,
    mut events: MessageReader<ProjectionEvent>,
    mut projection_mode: ResMut<ProjectionMode>,
    mut painting: ResMut<PaintingResource>,
    scene: ProjectionScene,
    mut targets: ResMut<ProjectionTargets>,
    mut cache: ResMut<SurfaceCache>,
) {
    let ProjectionScene {
        active,
        canvases,
        mesh_query,
        meshes,
        materials,
        camera,
    } = scene;
    #[cfg(feature = "mesh_painting")]
    let admissions = pending_applies
        .map(|mut p| std::mem::take(&mut p.0))
        .unwrap_or_default();
    let mut explicitly_requested = false;
    let mut explicit_count = 0usize;
    let mut enabling_requested = false;
    let mut trailing_clears = Vec::new();
    for event in events.read() {
        match event {
            ProjectionEvent::ProjectToScene => {
                explicitly_requested = true;
                explicit_count += 1;
                trailing_clears.clear();
            }
            ProjectionEvent::SetLiveProjection { enabled } => {
                // UI commands can arrive after the Update mode handler. Apply
                // the final toggle here too, before deciding whether to project.
                projection_mode.live_projection = *enabled;
                projection_mode.enabled = *enabled;
                enabling_requested = *enabled;
                if *enabled {
                    trailing_clears.clear();
                }
            }
            ProjectionEvent::ClearProjection { mesh_entity } => {
                targets.clear(Some(*mesh_entity));
                trailing_clears.push(Some(*mesh_entity));
            }
            ProjectionEvent::ClearAllProjections => {
                targets.clear(None);
                trailing_clears.push(None);
            }
        }
    }
    #[cfg(feature = "mesh_painting")]
    let shared_target = paint_mode
        .as_ref()
        .and_then(|p| p.direct_target)
        .and_then(|e| {
            shared
                .as_ref()
                .and_then(|r| r.shared_id_for_entity(e))
                .map(|id| (e, id))
        });
    #[cfg(feature = "mesh_painting")]
    let preview_active = live_preview.as_ref().is_some_and(|p| p.active());
    // Consume both message buffers every frame: native events arrive before
    // PreUpdate rotates them, unlike UI projection commands written in Update.
    let focus_lost = window_events.as_ref().is_some_and(|events| {
        window_cursor.read(events).fold(false, |lost, event| {
            let current = match event {
                bevy::window::WindowEvent::KeyboardFocusLost(_) => true,
                bevy::window::WindowEvent::WindowFocused(e) => {
                    !e.focused && primary_window.iter().any(|(w, _)| w == e.window)
                }
                _ => false,
            };
            lost || current
        })
    }) || primary_window.iter().any(|(_, w)| !w.focused);
    #[cfg(feature = "mesh_painting")]
    if preview_active {
        let pin = live_preview.as_ref().unwrap().admission.as_ref().unwrap();
        if focus_lost
            || Some(pin.source) != active.entity
            || Some(pin.receiver) != shared_target.map(|p| p.0)
            || !shared.as_ref().is_some_and(|r| r.preview_valid())
            || paint_mode
                .as_ref()
                .is_none_or(|p| !p.active || p.target != pentimento_ipc::PaintTarget::Canvas)
            || !projection_mode.live_projection
            || !canvases.contains(pin.source)
        {
            stop_uv_preview(
                shared.as_mut().unwrap(),
                live_preview.as_mut().unwrap(),
                &mut projection_mode,
            );
            if let Some(p) = paint_mode.as_mut() {
                p.target_notice =
                    Some("UV preview aborted without a commit. Canvas edits retained.".into());
            }
            if let Some(out) = outbound.as_mut() {
                out.send(pentimento_ipc::BevyToUi::Error {
                    code: "uv_preview_rejected".into(),
                    message:
                        "UV preview source or owner changed; preview aborted without committing"
                            .into(),
                });
            }
            return;
        }
    }
    #[cfg(feature = "mesh_painting")]
    if shared_target.is_some() && !preview_active {
        projection_mode.live_projection = false;
        enabling_requested = false;
    }
    #[cfg(feature = "mesh_painting")]
    if !admissions.is_empty()
        && (admissions.iter().any(|a| {
            Some(a.source) != active.entity
                || Some(a.receiver) != paint_mode.as_ref().and_then(|p| p.direct_target)
        }))
    {
        if let Some(out) = outbound.as_mut() {
            out.send(pentimento_ipc::BevyToUi::Error {code:"uv_projection_rejected".into(),message:"UV Apply source or receiver changed before commit; retry after scene settlement".into()});
        }
        return;
    }
    let requested = explicitly_requested || enabling_requested;
    #[cfg(feature = "mesh_painting")]
    let requested = requested || (preview_active && !live_preview.as_ref().unwrap().rendered);
    if !requested && !projection_mode.live_projection {
        return;
    }
    if let Some(reason) = targets.unavailable.take() {
        reject_projection(&mut projection_mode, outbound.as_deref_mut(), reason);
        return;
    }
    let Some(entity) = active.entity else {
        return;
    };
    #[cfg(feature = "mesh_painting")]
    let entity_of_source = entity;
    let Ok((plane, transform, canvas_texture)) = canvases.get(entity) else {
        return;
    };
    let Ok((camera, view)) = camera.single() else {
        return;
    };
    #[cfg(feature = "mesh_painting")]
    let source_active = painting.has_active_stroke();
    let Some(pipeline) = painting.get_pipeline_mut(plane.plane_id) else {
        return;
    };
    // The canvas upload composites in Update. Only repeat it for sources that
    // have no CanvasTexture (headless callers), or edits after that upload.
    if canvas_texture.is_none() {
        pipeline.layers.composite();
    } else if pipeline.has_dirty_tiles() {
        pipeline.layers.composite_dirty();
    }
    let context = ProjectionContext {
        // Keep a painted canvas tied to its saved projection view when the
        // user unlocks/orbits the scene to inspect the result.
        camera: plane.paint_camera_pos.unwrap_or(camera.translation()),
        invert_culling: view.is_some_and(|camera| camera.invert_culling),
        world_to_canvas: transform.to_matrix().inverse(),
        size: Vec2::new(plane.world_width, plane.world_height),
        resolution: UVec2::new(plane.width, plane.height),
    };
    let mut geometry: Vec<MeshStamp> = mesh_query
        .iter()
        .filter_map(
            |(entity, mesh, transform, target, visibility, material, moved)| {
                Some(geometry_stamp(
                    &mut cache,
                    &meshes,
                    entity,
                    mesh.0.id(),
                    transform.to_matrix(),
                    visibility.is_none_or(|v| v.get()),
                    materials.get(&material.0)?,
                    target,
                    moved,
                ))
            },
        )
        .collect();
    geometry.sort_unstable_by_key(|stamp| stamp.entity.to_bits());
    #[cfg(feature = "mesh_painting")]
    if preview_active {
        let pin = live_preview.as_ref().unwrap().admission.as_ref().unwrap();
        if pin.context != context || pin.geometry != geometry {
            stop_uv_preview(
                shared.as_mut().unwrap(),
                live_preview.as_mut().unwrap(),
                &mut projection_mode,
            );
            if let Some(p) = paint_mode.as_mut() {
                p.target_notice =
                    Some("UV preview aborted without a commit. Canvas edits retained.".into());
            }
            if let Some(out) = outbound.as_mut() {
                out.send(pentimento_ipc::BevyToUi::Error {
                    code: "uv_preview_rejected".into(),
                    message:
                        "UV preview mapping or geometry changed; preview aborted without committing"
                            .into(),
                });
            }
            return;
        }
    }
    let mapping_changed = targets
        .sessions
        .get(&plane.plane_id)
        .is_none_or(|session| session.context != context || session.geometry != geometry);
    if mapping_changed {
        let sizes = geometry
            .iter()
            .filter(|s| s.visible && targets.get(s.entity).is_some())
            .filter_map(|s| s.resolution);
        if let Err(reason) = crate::projection_mapping::check_room(context.resolution, sizes) {
            reject_projection(&mut projection_mode, outbound.as_deref_mut(), reason);
            return;
        }
        let scene_meshes: Vec<_> = geometry
            .iter()
            .filter(|stamp| stamp.visible)
            .filter_map(|stamp| {
                let transform = GlobalTransform::from(stamp.transform);
                let mut sides = visible_sides(stamp.cull_mode, &transform);
                if context.invert_culling {
                    sides = match sides {
                        FaceSides::Both => FaceSides::Both,
                        FaceSides::Front => FaceSides::Back,
                        FaceSides::Back => FaceSides::Front,
                    };
                }
                let moved = mesh_query.get(stamp.entity).ok();
                let moved = moved.and_then(|object| moved_surface(object.6));
                Some(ProjectionMesh {
                    entity: stamp.entity,
                    receiver: stamp
                        .resolution
                        .filter(|_| targets.get(stamp.entity).is_some())
                        .map(|resolution| Receiver {
                            resolution,
                            atlas: match &moved {
                                Some(moved) => {
                                    let (w, h) = resolution;
                                    painting::surface_brush::SurfaceAtlas::new(moved.clone(), w, h)
                                        .map(Arc::new)
                                }
                                None => cache.atlas(&meshes, stamp.mesh, resolution),
                            },
                        }),
                    surface: match moved {
                        Some(moved) => moved,
                        None => cache.surface(&meshes, stamp.mesh)?,
                    },
                    transform,
                    sides,
                })
            })
            .collect();
        let mapping = build_mapping(&context, &scene_meshes);
        targets.sessions.insert(
            plane.plane_id,
            ProjectionSession {
                context: context.clone(),
                geometry: geometry.clone(),
                mapping,
                source: Vec::new(),
                revision: 0,
                values: HashMap::new(),
            },
        );
    }
    let mut session = targets.sessions.remove(&plane.plane_id).unwrap();
    let tiles = session.refresh_source(&pipeline.layers);
    if !requested && !mapping_changed && tiles.is_empty() {
        targets.sessions.insert(plane.plane_id, session);
        return;
    }
    // A live preview shows on the selected object alone.
    #[cfg(feature = "mesh_painting")]
    let only = shared_target
        .map(|(entity, _)| entity)
        .filter(|_| !explicitly_requested);
    #[cfg(not(feature = "mesh_painting"))]
    let only: Option<Entity> = None;
    // Drop the shared references held by layers so that updates happen in place.
    // An entity missing here was cleared, and is projected afresh.
    let mut shown = if only.is_none() {
        targets.layers.remove(&plane.plane_id).unwrap_or_default()
    } else {
        HashMap::new()
    };
    let mut updates: HashMap<Entity, Option<Vec<u32>>> = HashMap::new();
    for (&entity, receiver) in &session.mapping.receivers {
        if only.is_some_and(|only| only != entity) {
            // Its layer keeps the older canvas; start over when it is next used.
            session.values.remove(&entity);
            continue;
        }
        let was_shown = shown.remove(&entity).is_some();
        let mut texels = Vec::new();
        if let Some(values) = session.values.get_mut(&entity) {
            let values: &mut [[f32; 4]] = values;
            session
                .mapping
                .changed(entity, &session.source, &tiles, |texel, color| {
                    let value = &mut values[texel as usize];
                    if *value != color {
                        *value = color;
                        texels.push(texel);
                    }
                });
            updates.insert(entity, was_shown.then_some(texels));
        } else {
            let (width, height) = receiver.resolution;
            let mut values = vec![[0.0; 4]; width as usize * height as usize];
            session
                .mapping
                .all(entity, &session.source, |texel, color| {
                    values[texel as usize] = color;
                });
            session.values.insert(entity, values.into());
            updates.insert(entity, None);
        }
    }
    // Objects no longer reached by this canvas lose its previous paint.
    updates.extend(shown.into_keys().map(|entity| (entity, None)));
    let layer = session.values.clone();
    targets.sessions.insert(plane.plane_id, session);
    #[cfg(feature = "mesh_painting")]
    if let Some((entity, id)) = shared_target {
        if (source_active && explicitly_requested)
            || shared.as_ref().is_some_and(|r| r.has_active_stroke())
        {
            if let Some(out) = outbound.as_mut() {
                out.send(pentimento_ipc::BevyToUi::Error {
                    code: "uv_projection_rejected".into(),
                    message: "Finish or cancel painting before UV Apply".into(),
                });
            }
            return;
        }
        if preview_active && !explicitly_requested {
            let result = layer
                .get(&entity)
                .ok_or_else(|| {
                    "The selected UV receiver has no visible projection coverage".to_string()
                })
                .and_then(|pixels| {
                    shared
                        .as_mut()
                        .unwrap()
                        .update_projection_preview(id, pixels)
                });
            match result {
                Ok(()) => live_preview.as_mut().unwrap().rendered = true,
                Err(message) => {
                    stop_uv_preview(
                        shared.as_mut().unwrap(),
                        live_preview.as_mut().unwrap(),
                        &mut projection_mode,
                    );
                    if let Some(out) = outbound.as_mut() {
                        out.send(pentimento_ipc::BevyToUi::Error {
                            code: "uv_preview_rejected".into(),
                            message,
                        });
                    }
                }
            }
            return;
        }
        if admissions.len() != explicit_count
            || admissions.iter().any(|a| {
                a.source != entity_of_source
                    || a.receiver != entity
                    || a.layer
                        != shared
                            .as_ref()
                            .unwrap()
                            .uv_layers(id)
                            .unwrap()
                            .document()
                            .active_layer
                    || a.paint_target
                        != shared
                            .as_ref()
                            .unwrap()
                            .uv_layers(id)
                            .unwrap()
                            .active()
                            .meta
                            .paint_target
                    || a.context != context
                    || a.geometry != geometry
                    || !painting::uv_layers::same_uv_pixels(
                        &a.pixels,
                        &targets.sessions[&plane.plane_id].source,
                    )
            })
        {
            if let Some(out) = outbound.as_mut() {
                out.send(pentimento_ipc::BevyToUi::Error {code:"uv_projection_rejected".into(),message:"UV Apply source or mapping changed before commit; retry after scene settlement".into()});
            }
            return;
        }
        if preview_active {
            let result = layer
                .get(&entity)
                .ok_or_else(|| {
                    "The selected UV receiver has no visible projection coverage".to_string()
                })
                .and_then(|pixels| {
                    shared
                        .as_mut()
                        .unwrap()
                        .update_projection_preview(id, pixels)
                })
                .and_then(|_| shared.as_mut().unwrap().commit_projection_preview());
            stop_uv_preview(
                shared.as_mut().unwrap(),
                live_preview.as_mut().unwrap(),
                &mut projection_mode,
            );
            if let Some(p) = paint_mode.as_mut() {
                p.target_notice=Some(match &result {
                    Ok(true)=>"UV preview applied once. Live is paused; enable it for the next staged edit.".into(),
                    Ok(false)=>"UV preview matched the layer; no edit recorded. Live is paused.".into(),
                    Err(message)=>message.clone(),
                });
            }
            if let Err(message) = result {
                if let Some(out) = outbound.as_mut() {
                    out.send(pentimento_ipc::BevyToUi::Error {
                        code: "uv_projection_rejected".into(),
                        message,
                    });
                }
            }
        }
    }
    // Every layered object the canvas covers takes it on its active layer.
    #[cfg(feature = "mesh_painting")]
    if explicitly_requested && let Some(shared) = shared.as_mut() {
        let mut covered: Vec<_> = layer
            .iter()
            .filter(|(entity, pixels)| {
                // A preview was committed above.
                !(preview_active && shared_target.is_some_and(|(e, _)| e == **entity))
                    && pixels.iter().any(|p| p[3] > 0.0)
            })
            .map(|(entity, pixels)| (*entity, shared.shared_id_for_entity(*entity), pixels))
            .collect();
        covered.sort_unstable_by_key(|(entity, ..)| entity.to_bits());
        let mut refused = Vec::new();
        for &(entity, id, pixels) in &covered {
            let Some(id) = id else { continue };
            for _ in 0..explicit_count {
                if let Err(message) = shared.project_uv_layer(id, pixels) {
                    refused.push((entity, message));
                    break;
                }
            }
        }
        let message = if covered.is_empty() && !preview_active {
            Some("The canvas has no paint in front of an object.".to_string())
        } else if let [(_, message)] = &refused[..] {
            Some(message.clone())
        } else if let [(_, message), ..] = &refused[..] {
            Some(format!(
                "{} objects were not painted: {message}",
                refused.len()
            ))
        } else {
            None
        };
        if let Some(message) = message {
            if let Some(p) = paint_mode.as_mut() {
                p.target_notice = Some(message.clone());
            }
            if let Some(out) = outbound.as_mut() {
                out.send(pentimento_ipc::BevyToUi::Error {
                    code: "uv_projection_rejected".into(),
                    message,
                });
            }
        }
    }
    // The rest keep it as paint of the canvas until they get layers.
    #[cfg(feature = "mesh_painting")]
    let layer: HashMap<_, _> = layer
        .into_iter()
        .filter(|(e, _)| {
            shared
                .as_ref()
                .is_none_or(|r| r.shared_id_for_entity(*e).is_none())
        })
        .collect();
    targets.layers.insert(plane.plane_id, layer);
    for (entity, texels) in updates {
        match texels {
            Some(texels) => targets.composite_texels(entity, &texels),
            None => targets.composite_entity(entity),
        }
    }
    // A Clear received after Project in the same frame must remain the final
    // action, even if that frame also changed source pixels in live mode.
    for entity in trailing_clears {
        targets.clear(entity);
    }
    // A manual projection can leave the same pixels as a live update. Record
    // its completion separately from changes to the receiver textures.
    if explicitly_requested && std::env::var_os("PENTIMENTO_NATIVE_DIAGNOSTICS").is_some() {
        let painted = targets
            .layers
            .get(&plane.plane_id)
            .into_iter()
            .flat_map(|layer| layer.values())
            .filter(|pixels| pixels.iter().any(|p| p[3] > 0.0))
            .count();
        info!(
            "Manual projection processed: requests={explicit_count} painted_canvas_receivers={painted}"
        );
    }
}

fn original_pixel(
    material: &StandardMaterial,
    images: &Assets<Image>,
    uv: Vec2,
) -> Option<[f32; 4]> {
    let color = material.base_color.to_linear();
    let mut result = [color.red, color.green, color.blue, color.alpha];
    if let Some(handle) = &material.base_color_texture {
        let image = images.get(handle)?;
        let format = image.texture_descriptor.format;
        if !matches!(
            format,
            TextureFormat::Rgba8UnormSrgb
                | TextureFormat::Rgba8Unorm
                | TextureFormat::Bgra8UnormSrgb
                | TextureFormat::Bgra8Unorm
                | TextureFormat::Rgba16Float
        ) {
            return None;
        }
        let data = image.data.as_ref()?;
        let float = format == TextureFormat::Rgba16Float;
        let stride = if float { 8 } else { 4 };
        if data.len() < image.width() as usize * image.height() as usize * stride {
            return None;
        }
        let x = ((uv.x * image.width() as f32) as u32).min(image.width().checked_sub(1)?);
        let y = ((uv.y * image.height() as f32) as u32).min(image.height().checked_sub(1)?);
        let offset = (y as usize * image.width() as usize + x as usize) * stride;
        let pixel = data.get(offset..offset + stride)?;
        if float {
            let original = crate::paint_pixels::decode(pixel.try_into().ok()?);
            return Some(crate::paint_pixels::tint(original, result));
        }
        let channels = if matches!(
            format,
            TextureFormat::Bgra8UnormSrgb | TextureFormat::Bgra8Unorm
        ) {
            [2, 1, 0]
        } else {
            [0, 1, 2]
        };
        let [r, g, b] = channels.map(|channel| {
            if format.is_srgb() {
                srgb_to_linear(pixel[channel])
            } else {
                pixel[channel] as f32 / 255.
            }
        });
        let source = [r, g, b, pixel[3] as f32 / 255.];
        if crate::paint_pixels::extended(result) {
            return Some(crate::paint_pixels::tint(source, result));
        }
        for (c, input) in result.iter_mut().zip(source) {
            *c *= input;
        }
    }
    Some(result)
}

fn upload_projection_textures(
    #[cfg(feature = "mesh_painting")] shared: Option<Res<crate::MeshPaintingResource>>,
    mut targets: ResMut<ProjectionTargets>,
    mut images: ResMut<Assets<Image>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut query: Query<(
        Entity,
        &mut MeshMaterial3d<StandardMaterial>,
        &mut ProjectionTarget,
    )>,
) {
    for (entity, mut handle, mut component) in &mut query {
        #[cfg(feature = "mesh_painting")]
        if shared
            .as_ref()
            .is_some_and(|r| r.shared_id_for_entity(entity).is_some())
        {
            continue;
        }
        let Some(target) = targets.get(entity) else {
            continue;
        };
        if !target.has_dirty_regions() {
            continue;
        }
        let Some(appearance) = targets.appearances.get(&entity) else {
            continue;
        };
        let original = appearance.original.clone();
        let resolution = target.resolution();
        let has_paint = target
            .surface()
            .surface()
            .pixels()
            .iter()
            .any(|p| p[3] > 0.0);
        let foreign = images
            .get(self::ProjectionTargets::get_texture(&targets, entity).unwrap())
            .and_then(|i| i.data.as_ref())
            != appearance.published_bytes.as_ref();
        let original_handle = appearance.original_handle.clone();
        if foreign {
            targets
                .appearances
                .get_mut(&entity)
                .unwrap()
                .migration_conflicted = true;
        }
        if !has_paint {
            handle.0 = original_handle;
        }
        // Keep unsupported/GPU-only base textures unchanged, with dirty paint
        // retained for retry when the original image becomes CPU-readable.
        if original_pixel(&original, &images, Vec2::splat(0.5)).is_none() {
            let appearance = targets.appearances.get_mut(&entity).unwrap();
            if has_paint && !appearance.warned_unreadable {
                warn!(
                    "Projection for {entity:?} is waiting for a CPU-readable RGBA8, BGRA8 or RGBA16F base texture"
                );
                appearance.warned_unreadable = true;
            }
            continue;
        }
        targets
            .appearances
            .get_mut(&entity)
            .unwrap()
            .warned_unreadable = false;
        let texture = targets.get_texture(entity).unwrap().clone();
        let float = images
            .get(&texture)
            .is_some_and(|i| i.texture_descriptor.format == TextureFormat::Rgba16Float);
        let stride = if float { 8 } else { 4 };
        let regions = targets.get_mut(entity).unwrap().take_dirty_regions();
        // Kept in step with our own writes only, so foreign edits still show.
        let mut published = targets
            .appearances
            .get_mut(&entity)
            .and_then(|a| a.published_bytes.take());
        // Update only changed CPU image rectangles. Bevy manages reliable Image
        // extraction/upload, including images that were not GPU-ready this frame.
        for region in regions {
            let mut data =
                Vec::with_capacity(region.size.0 as usize * region.size.1 as usize * stride);
            for y in region.offset.1..region.offset.1 + region.size.1 {
                for x in region.offset.0..region.offset.0 + region.size.0 {
                    let uv = Vec2::new(
                        (x as f32 + 0.5) / resolution.0 as f32,
                        (y as f32 + 0.5) / resolution.1 as f32,
                    );
                    let [r, g, b, a] = original_pixel(&original, &images, uv).unwrap();
                    let base = [r * a, g * a, b * a, a];
                    let paint = targets
                        .get(entity)
                        .unwrap()
                        .surface()
                        .surface()
                        .get_pixel(x, y)
                        .unwrap();
                    if float {
                        data.extend(crate::paint_pixels::over(paint, [r, g, b, a]));
                        continue;
                    }
                    let pixel = over(paint, base);
                    // Textures hold straight color.
                    let straight = |c: usize| {
                        if pixel[3] > 0.0 {
                            linear_to_srgb(pixel[c] / pixel[3])
                        } else {
                            0
                        }
                    };
                    data.extend([
                        straight(0),
                        straight(1),
                        straight(2),
                        (pixel[3].clamp(0.0, 1.0) * 255.0).round() as u8,
                    ]);
                }
            }
            if let Some(mut image) = images.get_mut(&texture)
                && let Some(bytes) = &mut image.data
            {
                let row_bytes = region.size.0 as usize * stride;
                for row in 0..region.size.1 as usize {
                    let offset = (((region.offset.1 as usize + row) * resolution.0 as usize)
                        + region.offset.0 as usize)
                        * stride;
                    let row = &data[row * row_bytes..(row + 1) * row_bytes];
                    bytes[offset..offset + row_bytes].copy_from_slice(row);
                    if let Some(published) = &mut published {
                        published[offset..offset + row_bytes].copy_from_slice(row);
                    }
                }
            }
        }
        let appearance = targets.appearances.get_mut(&entity).unwrap();
        if has_paint {
            let painted = appearance.painted_handle.get_or_insert_with(|| {
                let mut material = original.clone();
                material.base_color = Color::WHITE;
                material.base_color_texture = Some(texture.clone());
                materials.add(material)
            });
            // Replacing Image data can replace its GPU texture view. A material
            // added directly to Assets has to rebuild its texture bind group,
            // otherwise the renderer may keep sampling the previous GPU image.
            if let Some(mut material) = materials.get_mut(&*painted) {
                material.base_color_texture = Some(texture.clone());
            }
            handle.0 = painted.clone();
        } else {
            handle.0 = appearance.original_handle.clone();
        }
        appearance.published_bytes = published;
        component.dirty = false;
    }
}

/// Read-only evidence from actual UV storage, bound Image and receiver geometry.
/// Enabled only for native qualification; it never dispatches editor commands.
fn projection_native_inspection(
    targets: Res<ProjectionTargets>,
    images: Res<Assets<Image>>,
    meshes: Res<Assets<Mesh>>,
    materials: Res<Assets<StandardMaterial>>,
    painting: Res<PaintingResource>,
    scene: ProjectionScene,
    names: Query<&Name>,
    visibility: Query<&InheritedVisibility>,
    mut previous: Local<HashMap<Entity, String>>,
) {
    if std::env::var_os("PENTIMENTO_NATIVE_DIAGNOSTICS").is_none() {
        return;
    }
    let Some(canvas_entity) = scene.active.entity else {
        return;
    };
    let Ok((canvas, canvas_transform, _)) = scene.canvases.get(canvas_entity) else {
        return;
    };
    let Some(pipeline) = painting.get_pipeline(canvas.plane_id) else {
        return;
    };
    let Ok((camera_transform, Some(camera))) = scene.camera.single() else {
        return;
    };
    let pixels = pipeline.layers.composited_surface().surface().pixels();
    let mut min = UVec2::splat(u32::MAX);
    let mut max = UVec2::ZERO;
    for (i, pixel) in pixels.iter().enumerate().filter(|(_, p)| p[3] > 0.0) {
        let _ = pixel;
        let xy = UVec2::new(i as u32 % canvas.width, i as u32 / canvas.width);
        min = min.min(xy);
        max = max.max(xy + UVec2::ONE);
    }
    let source_bounds = (min.x != u32::MAX
        && visibility.get(canvas_entity).ok().is_none_or(|v| v.get()))
    .then(|| {
        diagnostic_bounds(
            camera,
            camera_transform,
            [
                min.as_vec2(),
                Vec2::new(max.x as f32, min.y as f32),
                max.as_vec2(),
                Vec2::new(min.x as f32, max.y as f32),
            ]
            .into_iter()
            .map(|pixel| {
                let uv = pixel / Vec2::new(canvas.width as f32, canvas.height as f32);
                canvas_transform.transform_point(Vec3::new(
                    (uv.x - 0.5) * canvas.world_width,
                    (0.5 - uv.y) * canvas.world_height,
                    0.,
                ))
            }),
        )
    })
    .flatten();
    for (entity, handle, transform, _, _, material_handle, _) in &scene.mesh_query {
        let Some(target) = targets.get(entity) else {
            continue;
        };
        let Some(texture) = targets.get_texture(entity) else {
            continue;
        };
        let Some(image) = images.get(texture).and_then(|image| image.data.as_ref()) else {
            continue;
        };
        let Some(mesh) = meshes.get(&handle.0) else {
            continue;
        };
        let atlas = target.surface().surface().pixels();
        let texels = atlas.iter().filter(|p| p[3] > 0.).count();
        let atlas_hash = diagnostic_hash(bytemuck::cast_slice(atlas));
        let image_hash = diagnostic_hash(image);
        let geometry = format!(
            "{:?}|{:?}|{:?}",
            mesh.attribute(Mesh::ATTRIBUTE_POSITION),
            mesh.attribute(Mesh::ATTRIBUTE_UV_0),
            mesh.indices()
        );
        let geometry_hash = diagnostic_hash(geometry.as_bytes());
        let bound = materials
            .get(&material_handle.0)
            .is_some_and(|m| m.base_color_texture.as_ref() == Some(texture));
        let bounds = match mesh.attribute(Mesh::ATTRIBUTE_POSITION) {
            Some(VertexAttributeValues::Float32x3(positions)) => diagnostic_bounds(
                camera,
                camera_transform,
                positions
                    .iter()
                    .map(|p| transform.transform_point(Vec3::from(*p))),
            ),
            _ => None,
        };
        let receipt = format!(
            "entity={} name={:?} texels={} atlas={:016x} image={:016x} geometry={:016x} bound={} undo={} redo={} active={} source_bounds={:?} target_bounds={:?}",
            entity.to_bits(),
            names.get(entity).map(Name::as_str).unwrap_or("unnamed"),
            texels,
            atlas_hash,
            image_hash,
            geometry_hash,
            bound,
            pipeline.undo_count(),
            pipeline.redo_count(),
            pipeline.is_stroking(),
            source_bounds,
            bounds
        );
        if previous.get(&entity) != Some(&receipt) {
            info!("Projection target receipt: {}", receipt);
            previous.insert(entity, receipt);
        }
    }
}

fn diagnostic_hash(bytes: &[u8]) -> u64 {
    use std::hash::Hasher;
    let mut hash = std::hash::DefaultHasher::new();
    hash.write(bytes);
    hash.finish()
}

fn diagnostic_bounds(
    camera: &Camera,
    transform: &GlobalTransform,
    positions: impl IntoIterator<Item = Vec3>,
) -> Option<[f32; 4]> {
    let mut min = Vec2::splat(f32::INFINITY);
    let mut max = Vec2::splat(f32::NEG_INFINITY);
    for point in positions {
        if let Ok(point) = camera.world_to_viewport(transform, point) {
            min = min.min(point);
            max = max.max(point);
        }
    }
    min.is_finite().then_some([min.x, min.y, max.x, max.y])
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    #[test]
    fn material_cull_mode_reaches_live_mapping_and_changes_invalidate_occlusion() {
        for cull_mode in [Some(Face::Back), Some(Face::Front), None] {
            let (mut app, target, original) = test_app();
            app.world_mut()
                .get_mut::<Transform>(target)
                .unwrap()
                .scale
                .x = -1.0;
            app.world_mut()
                .resource_mut::<Assets<StandardMaterial>>()
                .get_mut(&original)
                .unwrap()
                .cull_mode = cull_mode;
            set_canvas(&mut app, &[[1.0, 0.0, 0.0, 1.0]; 4]);
            app.update();
            let pixels = output(&app, target);
            assert!(pixels.chunks_exact(4).all(|pixel| pixel
                == if cull_mode == Some(Face::Back) {
                    [255, 255, 255, 255]
                } else {
                    [255, 0, 0, 255]
                }));
        }
        let (mut app, target, _) = test_app();
        let mut mesh = Rectangle::new(4.0, 4.0).mesh().build();
        mesh.remove_attribute(Mesh::ATTRIBUTE_UV_0);
        let mesh = app.world_mut().resource_mut::<Assets<Mesh>>().add(mesh);
        let material = app
            .world_mut()
            .resource_mut::<Assets<StandardMaterial>>()
            .add(StandardMaterial::default());
        app.world_mut().spawn((
            Mesh3d(mesh),
            MeshMaterial3d(material.clone()),
            Transform::from_xyz(0.0, 0.0, 0.5).with_scale(Vec3::new(-1.0, 1.0, 1.0)),
            InheritedVisibility::VISIBLE,
        ));
        set_canvas(&mut app, &[[1.0, 0.0, 0.0, 1.0]; 4]);
        app.update();
        assert!(
            output(&app, target)
                .chunks_exact(4)
                .all(|pixel| pixel == [255, 0, 0, 255])
        );
        // double_sided changes lighting only; cull_mode=None changes visibility.
        app.world_mut()
            .resource_mut::<Assets<StandardMaterial>>()
            .get_mut(&material)
            .unwrap()
            .cull_mode = None;
        app.update();
        assert!(
            output(&app, target)
                .chunks_exact(4)
                .all(|pixel| pixel == [255, 255, 255, 255])
        );
    }

    pub(crate) fn test_app() -> (App, Entity, Handle<StandardMaterial>) {
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, AssetPlugin::default(), TransformPlugin));
        app.init_asset::<Mesh>()
            .init_asset::<Image>()
            .init_asset::<StandardMaterial>();
        app.init_resource::<PaintingResource>()
            .init_resource::<ActiveCanvasPlane>()
            .insert_resource(ProjectionMode {
                enabled: true,
                live_projection: true,
            })
            .add_message::<ProjectionEvent>()
            .add_plugins(ProjectionPaintingPlugin);
        app.world_mut()
            .spawn((MainCamera, Transform::from_xyz(0.0, 0.0, 2.0)));
        let canvas = app
            .world_mut()
            .spawn((
                CanvasPlane::new(0, 2, 2, 2.0, 2.0),
                Transform::from_xyz(0.0, 0.0, 1.0),
            ))
            .id();
        app.world_mut().resource_mut::<ActiveCanvasPlane>().entity = Some(canvas);
        let mesh = app
            .world_mut()
            .resource_mut::<Assets<Mesh>>()
            .add(Rectangle::new(4.0, 4.0));
        let material = app
            .world_mut()
            .resource_mut::<Assets<StandardMaterial>>()
            .add(StandardMaterial {
                base_color: Color::WHITE,
                ..default()
            });
        let target = app
            .world_mut()
            .spawn((
                Mesh3d(mesh),
                MeshMaterial3d(material.clone()),
                Transform::default(),
                InheritedVisibility::VISIBLE,
                ProjectionTarget::uv_atlas((8, 8)),
            ))
            .id();
        app.world_mut()
            .resource_mut::<PaintingResource>()
            .get_or_create_pipeline(0, 2, 2);
        (app, target, material)
    }

    pub(crate) fn set_canvas(app: &mut App, colors: &[[f32; 4]]) {
        let mut painting = app.world_mut().resource_mut::<PaintingResource>();
        let pipeline = painting.get_pipeline_mut(0).unwrap();
        pipeline
            .layers
            .active_layer_mut()
            .unwrap()
            .surface
            .surface_mut()
            .pixels_mut()
            .copy_from_slice(colors);
    }

    pub(crate) fn output(app: &App, target: Entity) -> Vec<u8> {
        let targets = app.world().resource::<ProjectionTargets>();
        app.world()
            .resource::<Assets<Image>>()
            .get(targets.get_texture(target).unwrap())
            .unwrap()
            .data
            .clone()
            .unwrap()
    }

    #[test]
    fn live_projection_updates_material_image_and_is_idempotent() {
        let (mut app, target, original) = test_app();
        let colors = [
            [1.0, 0.0, 0.0, 1.0],
            [0.0, 1.0, 0.0, 1.0],
            [0.0, 0.0, 1.0, 1.0],
            [0.0; 4],
        ];
        set_canvas(&mut app, &colors);
        app.update();
        let pixels = output(&app, target);
        assert_eq!(&pixels[0..4], &[255, 0, 0, 255]);
        assert_eq!(&pixels[28..32], &[0, 255, 0, 255]);
        assert_eq!(&pixels[224..228], &[0, 0, 255, 255]);
        assert_eq!(&pixels[252..256], &[255, 255, 255, 255]); // Original white, not transparent black.
        let material = &app
            .world()
            .get::<MeshMaterial3d<StandardMaterial>>(target)
            .unwrap()
            .0;
        assert_ne!(material, &original);
        assert!(
            app.world()
                .resource::<Assets<StandardMaterial>>()
                .get(&original)
                .unwrap()
                .base_color_texture
                .is_none()
        );
        app.update();
        assert_eq!(output(&app, target), pixels);
        assert!(
            !app.world()
                .resource::<ProjectionTargets>()
                .get(target)
                .unwrap()
                .has_dirty_regions()
        );
        // Erase and undo-to-empty replace the layer, restoring original material.
        set_canvas(&mut app, &[[0.0; 4]; 4]);
        app.update();
        assert_eq!(
            &app.world()
                .get::<MeshMaterial3d<StandardMaterial>>(target)
                .unwrap()
                .0,
            &original
        );
        assert!(
            output(&app, target)
                .chunks_exact(4)
                .all(|p| p == [255, 255, 255, 255])
        );
    }

    #[test]
    fn explicit_project_and_clear_work_without_live_mode() {
        let (mut app, target, original) = test_app();
        app.world_mut()
            .resource_mut::<ProjectionMode>()
            .live_projection = false;
        set_canvas(&mut app, &[[1.0, 0.0, 0.0, 0.5]; 4]);
        app.world_mut()
            .write_message(ProjectionEvent::ProjectToScene);
        app.update();
        let once = output(&app, target);
        app.world_mut()
            .write_message(ProjectionEvent::ProjectToScene);
        app.update();
        assert_eq!(output(&app, target), once);
        app.world_mut()
            .write_message(ProjectionEvent::ClearProjection {
                mesh_entity: target,
            });
        app.update();
        assert_eq!(
            &app.world()
                .get::<MeshMaterial3d<StandardMaterial>>(target)
                .unwrap()
                .0,
            &original
        );
    }

    #[test]
    fn source_stroke_undo_updates_live_projection() {
        let (mut app, target, original) = test_app();
        {
            let mut resource = app.world_mut().resource_mut::<PaintingResource>();
            let pipeline = resource.get_pipeline_mut(0).unwrap();
            pipeline.set_color([1.0, 0.0, 0.0, 1.0]);
            pipeline.begin_stroke(0, 1, 0);
            pipeline.stroke_to(0.5, 0.5, 1.0);
            pipeline.end_stroke();
        }
        app.update();
        assert_ne!(
            &app.world()
                .get::<MeshMaterial3d<StandardMaterial>>(target)
                .unwrap()
                .0,
            &original
        );
        assert!(app.world_mut().resource_mut::<PaintingResource>().undo(0));
        app.update();
        assert_eq!(
            &app.world()
                .get::<MeshMaterial3d<StandardMaterial>>(target)
                .unwrap()
                .0,
            &original
        );
    }
    #[test]
    fn layered_source_redo_and_cancel_restore_actual_target_image_and_preserve_geometry() {
        let (mut app, target, original_material) = test_app();
        app.update();
        let mesh_handle = app.world().get::<Mesh3d>(target).unwrap().0.clone();
        let before_mesh = format!(
            "{:?}",
            app.world()
                .resource::<Assets<Mesh>>()
                .get(&mesh_handle)
                .unwrap()
        );
        let pristine = output(&app, target);
        for id in 1..=2 {
            let mut painting = app.world_mut().resource_mut::<PaintingResource>();
            let p = painting.get_pipeline_mut(0).unwrap();
            p.set_color([1., 0., 1., 0.4]);
            p.begin_stroke(0, id, 0);
            p.stroke_to(0.5, 0.5, 1.);
            p.end_stroke();
            drop(painting);
            app.update();
        }
        let painted = output(&app, target);
        assert_ne!(painted, pristine);
        for _ in 0..3 {
            assert!(app.world_mut().resource_mut::<PaintingResource>().undo(0));
            app.update();
            let first = output(&app, target);
            assert_ne!(first, painted);
            {
                let mut painting = app.world_mut().resource_mut::<PaintingResource>();
                let p = painting.get_pipeline_mut(0).unwrap();
                p.set_color([0., 1., 0., 1.]);
                p.begin_stroke(0, 99, 0);
                p.stroke_to(1.5, 1.5, 1.);
            }
            app.update();
            assert_ne!(output(&app, target), first);
            app.world_mut()
                .resource_mut::<PaintingResource>()
                .get_pipeline_mut(0)
                .unwrap()
                .cancel_stroke();
            app.update();
            assert_eq!(output(&app, target), first);
            assert!(app.world_mut().resource_mut::<PaintingResource>().redo(0));
            app.update();
            assert_eq!(output(&app, target), painted);
        }
        assert!(app.world_mut().resource_mut::<PaintingResource>().undo(0));
        assert!(app.world_mut().resource_mut::<PaintingResource>().undo(0));
        app.update();
        assert_eq!(output(&app, target), pristine);
        assert_eq!(
            app.world()
                .get::<MeshMaterial3d<StandardMaterial>>(target)
                .unwrap()
                .0,
            original_material
        );
        assert_eq!(
            format!(
                "{:?}",
                app.world()
                    .resource::<Assets<Mesh>>()
                    .get(&mesh_handle)
                    .unwrap()
            ),
            before_mesh
        );
        assert!(app.world_mut().resource_mut::<PaintingResource>().redo(0));
        assert!(app.world_mut().resource_mut::<PaintingResource>().redo(0));
        app.update();
        assert_eq!(output(&app, target), painted);
    }

    #[test]
    fn modified_mesh_invalidates_live_coverage() {
        let (mut app, target, original) = test_app();
        set_canvas(&mut app, &[[1.0, 0.0, 0.0, 1.0]; 4]);
        app.update();
        let mesh = app.world().get::<Mesh3d>(target).unwrap().0.clone();
        {
            let mut assets = app.world_mut().resource_mut::<Assets<Mesh>>();
            let mut mesh = assets.get_mut(&mesh).unwrap();
            let VertexAttributeValues::Float32x3(positions) =
                mesh.attribute_mut(Mesh::ATTRIBUTE_POSITION).unwrap()
            else {
                panic!("positions");
            };
            for position in positions {
                position[0] += 100.0;
            }
        }
        app.update();
        assert_eq!(
            &app.world()
                .get::<MeshMaterial3d<StandardMaterial>>(target)
                .unwrap()
                .0,
            &original
        );
    }

    #[test]
    fn ptex_target_is_not_silently_treated_as_a_uv_atlas() {
        let (mut app, target, original) = test_app();
        app.world_mut()
            .entity_mut(target)
            .insert(ProjectionTarget::ptex(32));
        set_canvas(&mut app, &[[1.0, 0.0, 0.0, 1.0]; 4]);
        app.update();
        assert!(
            app.world()
                .resource::<ProjectionTargets>()
                .get(target)
                .is_none()
        );
        assert_eq!(
            &app.world()
                .get::<MeshMaterial3d<StandardMaterial>>(target)
                .unwrap()
                .0,
            &original
        );
    }

    #[test]
    fn distinct_canvases_keep_independent_projection_layers() {
        let (mut app, target, _) = test_app();
        set_canvas(&mut app, &[[1.0, 0.0, 0.0, 1.0]; 4]);
        app.update();
        let canvas = app
            .world_mut()
            .spawn((
                CanvasPlane::new(1, 2, 2, 2.0, 2.0),
                Transform::from_xyz(0.0, 0.0, 1.0),
            ))
            .id();
        app.world_mut().resource_mut::<ActiveCanvasPlane>().entity = Some(canvas);
        {
            let mut painting = app.world_mut().resource_mut::<PaintingResource>();
            let pipeline = painting.get_or_create_pipeline(1, 2, 2);
            pipeline.clear([0.0, 0.0, 1.0, 1.0]);
        }
        app.update();
        assert!(
            output(&app, target)
                .chunks_exact(4)
                .all(|p| p == [0, 0, 255, 255])
        );
        app.world_mut()
            .resource_mut::<PaintingResource>()
            .get_pipeline_mut(1)
            .unwrap()
            .clear([0.0; 4]);
        app.update();
        assert!(
            output(&app, target)
                .chunks_exact(4)
                .all(|p| p == [255, 0, 0, 255])
        );
    }

    #[test]
    fn projection_keeps_extended_linear_color() {
        let (mut app, target, original) = test_app();
        let source = crate::paint_pixels::encode([3., -0.5, 0.125, 1.]);
        let image = Image::new_fill(
            Extent3d {
                width: 2,
                height: 1,
                depth_or_array_layers: 1,
            },
            TextureDimension::D2,
            &source,
            TextureFormat::Rgba16Float,
            RenderAssetUsages::MAIN_WORLD,
        );
        let texture = app.world_mut().resource_mut::<Assets<Image>>().add(image);
        app.world_mut()
            .resource_mut::<Assets<StandardMaterial>>()
            .get_mut(&original)
            .unwrap()
            .base_color_texture = Some(texture);
        set_canvas(&mut app, &[[0.5, 0., 0., 0.5]; 4]);
        app.update();
        let display = output(&app, target);
        assert_eq!(display.len(), 8 * 8 * 8);
        for &pixel in display.as_chunks::<8>().0 {
            assert_eq!(crate::paint_pixels::decode(pixel), [2., -0.25, 0.0625, 1.]);
        }
    }

    #[test]
    fn base_texture_resolution_and_color_are_preserved() {
        let (mut app, target, original) = test_app();
        let image = Image::new_fill(
            Extent3d {
                width: 2,
                height: 1,
                depth_or_array_layers: 1,
            },
            TextureDimension::D2,
            &[0, 255, 0, 255],
            TextureFormat::Rgba8UnormSrgb,
            RenderAssetUsages::MAIN_WORLD,
        );
        let texture = app.world_mut().resource_mut::<Assets<Image>>().add(image);
        app.world_mut()
            .resource_mut::<Assets<StandardMaterial>>()
            .get_mut(&original)
            .unwrap()
            .base_color_texture = Some(texture.clone());
        set_canvas(
            &mut app,
            &[[1.0, 0.0, 0.0, 1.0], [0.0; 4], [0.0; 4], [0.0; 4]],
        );
        app.update();
        assert_eq!(&output(&app, target)[28..32], &[0, 255, 0, 255]);
        assert_eq!(
            app.world()
                .resource::<Assets<StandardMaterial>>()
                .get(&original)
                .unwrap()
                .base_color_texture,
            Some(texture)
        );
    }
    #[test]
    fn same_frame_clear_and_toggle_cancellation_respect_command_order() {
        let (mut app, target, original) = test_app();
        app.world_mut()
            .resource_mut::<ProjectionMode>()
            .live_projection = false;
        set_canvas(&mut app, &[[1.0, 0.0, 0.0, 1.0]; 4]);
        app.world_mut()
            .write_message(ProjectionEvent::SetLiveProjection { enabled: true });
        app.world_mut()
            .write_message(ProjectionEvent::SetLiveProjection { enabled: false });
        app.update();
        assert_eq!(
            &app.world()
                .get::<MeshMaterial3d<StandardMaterial>>(target)
                .unwrap()
                .0,
            &original
        );
        app.world_mut()
            .write_message(ProjectionEvent::ProjectToScene);
        app.world_mut()
            .write_message(ProjectionEvent::ClearAllProjections);
        app.update();
        assert_eq!(
            &app.world()
                .get::<MeshMaterial3d<StandardMaterial>>(target)
                .unwrap()
                .0,
            &original
        );
        app.world_mut()
            .write_message(ProjectionEvent::ClearAllProjections);
        app.world_mut()
            .write_message(ProjectionEvent::ProjectToScene);
        app.update();
        assert_ne!(
            &app.world()
                .get::<MeshMaterial3d<StandardMaterial>>(target)
                .unwrap()
                .0,
            &original
        );
    }
    #[test]
    fn image_updates_invalidate_the_material_gpu_binding() {
        let (mut app, target, _) = test_app();
        set_canvas(&mut app, &[[1.0, 0.0, 0.0, 1.0]; 4]);
        app.update();
        app.update();
        let material = app
            .world()
            .get::<MeshMaterial3d<StandardMaterial>>(target)
            .unwrap()
            .0
            .id();
        let mut cursor = app
            .world()
            .resource::<Messages<AssetEvent<StandardMaterial>>>()
            .get_cursor_current();
        set_canvas(&mut app, &[[0.0, 0.0, 1.0, 1.0]; 4]);
        app.update();
        app.update();
        assert!(
            cursor
                .read(
                    app.world()
                        .resource::<Messages<AssetEvent<StandardMaterial>>>()
                )
                .any(|event| matches!(event, AssetEvent::Modified { id } if *id == material)),
            "The material must rebuild its binding after the GPU image view is replaced"
        );
    }
}
