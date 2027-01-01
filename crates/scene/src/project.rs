//! The editable project document: capturing it from the scene, checking it, and
//! replacing the scene with it. Every load is prepared off-world.
use crate::project_assets::{ImageDocument, MaterialDocument, MeshDocument, TextureTable};
use crate::project_file::{self, FileIdentity, unsupported_version};
use crate::{
    CanvasPlane, CanvasPlaneIdGenerator, OutboundUiMessages, PaintingResource, ProjectionTarget,
    ProjectionTargets,
};
use bevy::{ecs::message::Messages, prelude::*};
use painting::{
    BrushPreset,
    layer::{LayerStack, LayerStackDocument},
    uv_layers::UvLayersDocument,
};
use pentimento_ipc::{BevyToUi, BlendMode, ProjectCommand, SculptBrushSettings};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashSet,
    io::Read,
    path::{Path, PathBuf},
    sync::Arc,
};

#[cfg(not(target_arch = "wasm32"))]
#[path = "project_desktop.rs"]
mod desktop;
#[cfg(all(test, not(target_arch = "wasm32")))]
pub(crate) use desktop::autosave_into;
#[cfg(not(target_arch = "wasm32"))]
pub use desktop::{DesktopOpen, DesktopProjectPlugin};

#[cfg(all(feature = "agent", not(target_arch = "wasm32")))]
#[path = "agent/mod.rs"]
pub mod agent;

#[cfg(all(feature = "atmosphere", not(target_arch = "wasm32")))]
#[path = "project_output.rs"]
pub(crate) mod output;
#[cfg(all(feature = "atmosphere", not(target_arch = "wasm32")))]
#[path = "project_sequence.rs"]
mod sequence;

#[path = "project_revision.rs"]
mod revision;
#[path = "project_workspace.rs"]
mod workspace;
pub use revision::{ProjectRevision, begin_project, project_has_unsaved_changes, project_revision};

/// The newest version that this editor reads.
const VERSION: u32 = 5;
/// From this version on, a file may leave out what follows from the recipe of a layer.
/// Files that leave out nothing keep the number before, so that older editors open them.
const RECIPES: u32 = 5;

/// Aggregate budgets for the original text formats.
struct Limits {
    /// Texels of four channels, which numbers of other planes count towards.
    pixels: usize,
    /// Mesh vertices and sculpt topology records.
    records: usize,
    image_bytes: usize,
}
/// Lights and look, which only the complete editor shows.
#[cfg(feature = "atmosphere")]
use crate::look::LookDocument;
#[cfg(not(feature = "atmosphere"))]
#[derive(Clone, Debug, Serialize, Deserialize)]
enum LookDocument {}

/// Limits of versions 1 to 3.
const TEXT_LIMITS: Limits = Limits {
    pixels: 16_777_216,
    records: 1_000_000,
    image_bytes: 32 * 1024 * 1024,
};
#[derive(Component, Clone, Copy, Debug)]
pub(crate) struct ProjectObjectId(pub u64);
#[derive(Resource, Default)]
pub struct ProjectState {
    path: Option<PathBuf>,
    /// Contents of the file at `path` that belong to this document.
    owned: Option<FileIdentity>,
    saved_revision: Option<ProjectRevision>,
    running: Option<Running>,
    waiting: Option<WaitingSave>,
    next_object_id: u64,
    notice: Option<String>,
    blocked: bool,
    pub(crate) generation: u64,
}
/// A save that waits until commands already sent, such as the end of a stroke, are done.
struct WaitingSave {
    path: String,
    /// Whether the user agreed to replace the file at `path`.
    replace: bool,
    since: web_time::Instant,
}
const LONGEST_SAVE_WAIT: std::time::Duration =
    std::time::Duration::from_millis(if cfg!(test) { 500 } else { 5000 });
/// A save or open that continues on its own thread.
struct Running {
    #[cfg(all(feature = "atmosphere", not(target_arch = "wasm32")))]
    sequence: Option<Arc<sequence::Monitor>>,
    operation: &'static str,
    task: std::sync::Mutex<std::sync::mpsc::Receiver<Finished>>,
    worker: Option<std::thread::JoinHandle<()>>,
}

impl Drop for Running {
    fn drop(&mut self) {
        #[cfg(all(feature = "atmosphere", not(target_arch = "wasm32")))]
        if let Some(sequence) = &self.sequence {
            sequence.cancel();
        }
        // A worker never waits on the scene. Joining at teardown keeps the
        // process alive until publication or cleanup has finished.
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}
enum Finished {
    Saved {
        path: PathBuf,
        /// The file, and what of the project is in it.
        file: Result<(FileIdentity, ProjectRevision), String>,
        assigned: Vec<(Entity, u64)>,
        next_object_id: u64,
        /// The user could go on editing while it was written.
        in_background: bool,
    },
    /// The project was compared with its recovery copy, and written if it differs.
    #[cfg(not(target_arch = "wasm32"))]
    Checked(Result<desktop::Checked, String>),
    Opened {
        replacing: Option<Result<ProjectRevision, String>>,
        path: PathBuf,
        project: Result<(Box<PreparedProject>, FileIdentity), String>,
    },
    /// Other file work, which brings along how to use its result.
    #[cfg(not(target_arch = "wasm32"))]
    Other {
        operation: &'static str,
        result: Result<Apply, String>,
    },
}
/// Changes the scene after file work, and returns what to tell the user.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) type Apply = Box<dyn FnOnce(&mut World) -> Result<String, String> + Send>;
impl Finished {
    fn operation(&self) -> &'static str {
        match self {
            Self::Saved { .. } => "Save",
            Self::Opened { .. } => "Open",
            #[cfg(not(target_arch = "wasm32"))]
            Self::Checked(_) => desktop::AUTOSAVE,
            #[cfg(not(target_arch = "wasm32"))]
            Self::Other { operation, .. } => operation,
        }
    }
}
impl ProjectState {
    /// Read-only native input boundary for document replacement.
    pub fn generation(&self) -> u64 {
        self.generation
    }
    #[cfg(test)]
    pub(crate) fn is_running(&self) -> bool {
        self.running.is_some() || self.waiting.is_some()
    }
    #[cfg(test)]
    pub(crate) fn notice(&self) -> &str {
        self.notice.as_deref().unwrap_or_default()
    }
}
pub fn project_generation(world: &World) -> u64 {
    world
        .get_resource::<ProjectState>()
        .map_or(0, |s| s.generation)
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ProjectDocument {
    format: String,
    version: u32,
    next_object_id: u64,
    next_plane_id: u32,
    next_mesh_id: u32,
    next_stroke_id: u64,
    object_counter: u64,
    /// Revisions share unedited objects, including their mesh, animation and paint.
    /// Serde writes each object by value so no process-local identity reaches disk.
    objects: Vec<Arc<ObjectDocument>>,
    /// Images that the materials of objects refer to by number.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    textures: Vec<ImageDocument>,
    brush: BrushDocument,
    active_canvas: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    uv_receiver: Option<u64>,
    live_projection: bool,
    view: Option<ViewDocument>,
    lighting: Option<pentimento_ipc::LightingSettings>,
    ambient_occlusion: Option<pentimento_ipc::AmbientOcclusionSettings>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    mesh_brush: Option<MeshBrushDocument>,
    /// Lights and look, unless they are those of a new scene.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    look: Option<LookDocument>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct MeshBrushDocument {
    preset: BrushPreset,
    color: [f32; 4],
    blend: BlendMode,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
struct ViewDocument {
    target: [f32; 3],
    distance: f32,
    yaw: f32,
    pitch: f32,
    orbit_sensitivity: f32,
    pan_sensitivity: f32,
    zoom_sensitivity: f32,
    min_distance: f32,
    max_distance: f32,
}
impl ViewDocument {
    fn capture(c: &crate::OrbitCamera) -> Self {
        Self {
            target: c.target.to_array(),
            distance: c.distance,
            yaw: c.yaw,
            pitch: c.pitch,
            orbit_sensitivity: c.orbit_sensitivity,
            pan_sensitivity: c.pan_sensitivity,
            zoom_sensitivity: c.zoom_sensitivity,
            min_distance: c.min_distance,
            max_distance: c.max_distance,
        }
    }
    fn restore(&self) -> crate::OrbitCamera {
        crate::OrbitCamera {
            target: Vec3::from_array(self.target),
            distance: self.distance,
            yaw: self.yaw,
            pitch: self.pitch,
            orbit_sensitivity: self.orbit_sensitivity,
            pan_sensitivity: self.pan_sensitivity,
            zoom_sensitivity: self.zoom_sensitivity,
            min_distance: self.min_distance,
            max_distance: self.max_distance,
        }
    }
    fn valid(&self) -> bool {
        let position = self.restore().calculate_position();
        let direction = position - Vec3::from_array(self.target);
        position.is_finite()
            && direction.length_squared().is_finite()
            && direction.length_squared() > 0.0
            && self
                .target
                .iter()
                .chain(&[
                    self.distance,
                    self.yaw,
                    self.pitch,
                    self.orbit_sensitivity,
                    self.pan_sensitivity,
                    self.zoom_sensitivity,
                    self.min_distance,
                    self.max_distance,
                ])
                .all(|v| v.is_finite())
            && self.min_distance > 0.
            && self.max_distance >= self.min_distance
            && self.distance >= self.min_distance
            && self.distance <= self.max_distance
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct BrushDocument {
    paint: BrushPreset,
    color: [f32; 4],
    blend: BlendMode,
    sculpt: Option<(SculptBrushSettings, Option<f32>)>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ObjectDocument {
    id: u64,
    name: Option<String>,
    selectable: Option<String>,
    translation: [f32; 3],
    rotation: [f32; 4],
    scale: [f32; 3],
    hidden: bool,
    /// Absent if the mesh follows from `surface`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    // A move, rename or brush change must not copy untouched vertex, rig
    // or paint data. These owners serialize to the original value format.
    mesh: Option<Arc<MeshDocument>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    animation: Option<Arc<crate::animation::Animation>>,
    material: MaterialDocument,
    canvas: Option<CanvasDocument>,
    projection: Option<ProjectionDocument>,
    paintable: Option<(u32, StorageDocument)>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    mesh_uv: Option<crate::project_uv::DirectUvDocument>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    uv_layers: Option<Arc<UvLayersDocument>>,
    /// The sculpted surface in versions 1 to 3.
    #[cfg(feature = "sculpting")]
    #[serde(default, skip_serializing)]
    sculpt: Option<sculpting::chunking::ChunkedDocument>,
    /// The sculpted surface since version 4.
    #[cfg(feature = "sculpting")]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    surface: Option<SurfaceDocument>,
    /// The polygons whose triangles are in `mesh`, if it was modeled.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    polygons: Option<painting::poly_mesh::document::Polygons>,
    /// Lines drawn on the object for remeshing.
    #[cfg(feature = "sculpting")]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    guides: Option<crate::sculpt_mode::SculptGuides>,
    /// How painted height is shown, unless it is as relief.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    painted_height: Option<pentimento_ipc::PaintedHeightSettings>,
    /// The nodes that the material is made of, if it was made of some.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    material_graph: Option<painting::procedural::MaterialGraph>,
}
/// A sculpted surface, which is saved as flat arrays.
#[cfg(feature = "sculpting")]
#[derive(Clone, Debug)]
struct SurfaceDocument(sculpting::ChunkedMesh);
#[cfg(feature = "sculpting")]
impl Serialize for SurfaceDocument {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.0.data().serialize(serializer)
    }
}
#[cfg(feature = "sculpting")]
impl<'de> Deserialize<'de> for SurfaceDocument {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let data = sculpting::ChunkData::deserialize(deserializer)?;
        sculpting::ChunkedMesh::from_data(data)
            .map(Self)
            .map_err(serde::de::Error::custom)
    }
}
impl ObjectDocument {
    fn has_uv0(&self) -> bool {
        // The mesh of a sculpted surface always has texture coordinates.
        self.mesh.as_deref().is_none_or(MeshDocument::has_uv0)
    }
    fn vertex_count(&self) -> usize {
        #[cfg(feature = "sculpting")]
        if let Some(SurfaceDocument(mesh)) = &self.surface {
            return mesh.total_vertex_count() + mesh.level_records();
        }
        self.mesh.as_ref().map_or(0, |mesh| mesh.positions.len())
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
enum StorageDocument {
    Uv(u32, u32),
    Ptex(u32),
}
impl StorageDocument {
    fn capture(v: painting::MeshStorageMode) -> Self {
        match v {
            painting::MeshStorageMode::UvAtlas { resolution: (w, h) } => Self::Uv(w, h),
            painting::MeshStorageMode::Ptex { face_resolution } => Self::Ptex(face_resolution),
        }
    }
    fn restore(&self) -> painting::MeshStorageMode {
        match *self {
            Self::Uv(w, h) => painting::MeshStorageMode::UvAtlas { resolution: (w, h) },
            Self::Ptex(face_resolution) => painting::MeshStorageMode::Ptex { face_resolution },
        }
    }
    fn validate(&self) -> Result<(), String> {
        if match *self {
            Self::Uv(w, h) => !painting::valid_extent(w, h),
            Self::Ptex(r) => r == 0 || r > 64,
        } {
            Err("Invalid project mesh paint storage".into())
        } else {
            Ok(())
        }
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct CanvasDocument {
    plane_id: u32,
    world_width: f32,
    world_height: f32,
    camera_position: Option<[f32; 3]>,
    camera_target: Option<[f32; 3]>,
    layers: LayerStackDocument,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ProjectionDocument {
    resolution: (u32, u32),
    layers: Vec<crate::projection_painting::ProjectionLayer>,
}
struct PreparedObject {
    document: ObjectDocument,
    mesh: Mesh,
    #[cfg(feature = "sculpting")]
    sculpt: Option<crate::sculpt_mode::SculptSurface>,
    #[cfg(feature = "mesh_editing")]
    polygons: Option<crate::ModelPolygons>,
}
struct PreparedProject {
    document: ProjectDocument,
    objects: Vec<PreparedObject>,
    painting: PaintingResource,
}

fn capture_mesh_brush(world: &mut World) -> Option<MeshBrushDocument> {
    #[cfg(feature = "mesh_painting")]
    if world
        .query::<&crate::PaintableMesh>()
        .iter(world)
        .next()
        .is_none()
    {
        return None;
    }
    #[cfg(feature = "mesh_painting")]
    return world
        .get_resource::<crate::MeshPaintingResource>()
        .map(|r| MeshBrushDocument {
            preset: r.brush_preset.clone(),
            color: r.brush_color,
            blend: match r.blend_mode {
                painting::BlendMode::Normal => BlendMode::Normal,
                painting::BlendMode::Erase => BlendMode::Erase,
            },
        });
    #[cfg(not(feature = "mesh_painting"))]
    {
        let _ = world;
        None
    }
}
fn idle(world: &World) -> Result<(), String> {
    if world
        .get_resource::<ProjectState>()
        .is_some_and(|s| s.running.is_some() || s.waiting.is_some())
    {
        return Err("Wait until the project file is finished.".into());
    }
    #[cfg(feature = "mesh_painting")]
    if world
        .get_resource::<crate::MeshPaintingResource>()
        .is_some_and(|r| r.has_active_stroke())
    {
        return Err(
            "Finish or cancel the current DirectUV stroke before project operations".into(),
        );
    }
    if crate::brush_presets::active(world)
        || world
            .get_resource::<crate::GizmoState>()
            .is_some_and(|s| s.is_active)
    {
        return Err(
            "Finish or cancel the current stroke/transform before project operations.".into(),
        );
    }
    #[cfg(feature = "mesh_editing")]
    if crate::mesh_edit::is_busy(world) {
        return Err("Apply or cancel the running tool first.".into());
    }
    #[cfg(feature = "sculpting")]
    if crate::sculpt_mode::is_changing(world) {
        return Err("Wait until the sculpted object is ready.".into());
    }
    #[cfg(feature = "mesh_painting")]
    if world
        .get_resource::<crate::MeshPaintState>()
        .is_some_and(|s| s.current_stroke.is_some())
    {
        return Err("Finish the current mesh paint stroke first.".into());
    }
    Ok(())
}
fn document_entities(world: &mut World) -> Vec<Entity> {
    world
        .query_filtered::<Entity, With<Mesh3d>>()
        .iter(world)
        .filter(|e| {
            #[cfg(feature = "sculpting")]
            if world
                .get::<crate::sculpt_mode::SculptChunkDisplay>(*e)
                .is_some()
            {
                return false;
            }
            #[cfg(feature = "mesh_editing")]
            if world.get::<crate::mesh_edit::ModelDisplay>(*e).is_some() {
                return false;
            }
            #[cfg(feature = "mesh_painting")]
            if world
                .get::<crate::painted_height::HeightPiece>(*e)
                .is_some()
            {
                return false;
            }
            #[cfg(feature = "selection")]
            if world.get::<crate::outline::IdBufferMirror>(*e).is_some() {
                return false;
            }
            true
        })
        .collect()
}
fn storage_version(objects: &[Arc<ObjectDocument>]) -> u32 {
    let mut layers = objects.iter().filter_map(|o| o.uv_layers.as_deref());
    if layers.any(UvLayersDocument::is_unfinished) {
        RECIPES
    } else {
        RECIPES - 1
    }
}

fn capture(world: &mut World) -> Result<(ProjectDocument, Vec<(Entity, u64)>), String> {
    #[cfg(feature = "mesh_painting")]
    if world
        .get_resource::<crate::projection_painting::LiveUvPreview>()
        .is_some_and(|p| p.active())
    {
        return Err("Apply or cancel the UV projection preview before saving".into());
    }
    idle(world)?;
    #[cfg(feature = "mesh_editing")]
    crate::mesh_edit::prepare_save(world)?;
    // Adding a selection outline or bounds can move an entity between tables.
    // Capture in persistent ID order, then stable entity index order for new
    // objects, before assigning IDs and numbering shared texture entries.
    let mut entities = document_entities(world);
    entities.sort_unstable_by_key(|e| {
        (
            world.get::<ProjectObjectId>(*e).map_or(u64::MAX, |id| id.0),
            e.index_u32(),
        )
    });
    let mesh_brush = capture_mesh_brush(world);
    #[cfg(feature = "atmosphere")]
    let look = crate::look::capture(world);
    #[cfg(not(feature = "atmosphere"))]
    let look = None;
    let cameras: Vec<_> = world
        .query_filtered::<&crate::OrbitCamera, With<crate::MainCamera>>()
        .iter(world)
        .map(ViewDocument::capture)
        .collect();
    if cameras.len() > 1 {
        return Err("Project v1 supports one main orbit camera".into());
    }
    let painting = world
        .get_resource::<PaintingResource>()
        .ok_or("Painting state unavailable")?;
    let mut next = world
        .get_resource::<ProjectState>()
        .map_or(1, |s| s.next_object_id.max(1));
    for e in &entities {
        if let Some(id) = world.get::<ProjectObjectId>(*e) {
            next = next.max(id.0.checked_add(1).ok_or("Project object IDs exhausted")?);
        }
    }
    let mut assigned = Vec::new();
    let mut objects = Vec::new();
    let meshes = world
        .get_resource::<Assets<Mesh>>()
        .ok_or("Mesh assets unavailable")?;
    let materials = world
        .get_resource::<Assets<StandardMaterial>>()
        .ok_or("Material assets unavailable")?;
    let images = world
        .get_resource::<Assets<Image>>()
        .ok_or("Image assets unavailable")?;
    let shown = entities.iter().filter_map(|e| {
        let handle = world.get::<MeshMaterial3d<StandardMaterial>>(*e)?;
        materials.get(&handle.0)
    });
    let mut textures = TextureTable::new(shown);
    for entity in entities {
        if world.get::<ChildOf>(entity).is_some() {
            return Err(
                "Project v1 requires root scene objects; parented objects are unsupported".into(),
            );
        }
        let id = if let Some(id) = world.get::<ProjectObjectId>(entity) {
            id.0
        } else {
            let id = next;
            next = next.checked_add(1).ok_or("Project object IDs exhausted")?;
            assigned.push((entity, id));
            id
        };
        let transform = world.get::<Transform>(entity).copied().unwrap_or_default();
        let mesh_handle = world.get::<Mesh3d>(entity).unwrap();
        let mesh = meshes
            .get(&mesh_handle.0)
            .ok_or("Missing project mesh asset")?;
        #[cfg(feature = "sculpting")]
        let surface = {
            let active = world
                .get_resource::<crate::SculptState>()
                .is_some_and(|s| s.active && s.target_entity == Some(entity));
            if active {
                let chunks = world
                    .get_resource::<crate::sculpt_mode::SculptingData>()
                    .and_then(|s| s.chunked_mesh.as_ref())
                    .ok_or("Missing active sculpt geometry")?;
                Some(SurfaceDocument(chunks.clone()))
            } else if let Some(saved) = world.get::<crate::sculpt_mode::SculptSurface>(entity) {
                let chunks = saved.current(mesh).ok_or("Sculpt geometry changed outside its owner; re-enter/exit sculpt mode before saving.")?;
                Some(SurfaceDocument(chunks.clone()))
            } else {
                None
            }
        };
        #[cfg(feature = "sculpting")]
        let derived = surface.is_some();
        #[cfg(not(feature = "sculpting"))]
        let derived = false;
        #[cfg(feature = "mesh_editing")]
        let polygons = world
            .get::<crate::ModelPolygons>(entity)
            .filter(|polygons| !derived && polygons.current(mesh).is_some())
            .map(crate::ModelPolygons::document);
        #[cfg(not(feature = "mesh_editing"))]
        let polygons = None;
        let mesh = (!derived)
            .then(|| MeshDocument::capture(mesh))
            .transpose()?;
        let canvas = world
            .get::<CanvasPlane>(entity)
            .map(|c| {
                if c.width == 0
                    || c.height == 0
                    || c.width > CanvasPlane::MAX_RESOLUTION
                    || c.height > CanvasPlane::MAX_RESOLUTION
                {
                    return Err("Invalid canvas dimensions before project capture".to_string());
                }
                let layers = painting
                    .get_pipeline(c.plane_id)
                    .map(|p| p.layers.document())
                    .unwrap_or_else(|| LayerStack::new(c.width, c.height).document());
                if layers.width != c.width || layers.height != c.height {
                    return Err("Canvas pipeline dimensions disagree with the scene".into());
                }
                Ok(CanvasDocument {
                    plane_id: c.plane_id,
                    world_width: c.world_width,
                    world_height: c.world_height,
                    camera_position: c.paint_camera_pos.map(|v| v.to_array()),
                    camera_target: c.paint_camera_target.map(|v| v.to_array()),
                    layers,
                })
            })
            .transpose()?;
        let targets = world.get_resource::<ProjectionTargets>();
        let projection = world
            .get::<ProjectionTarget>(entity)
            .map(|t| {
                let painting::MeshStorageMode::UvAtlas { resolution } = t.storage_mode else {
                    return Err("Project v1 does not support PTex projection targets".to_string());
                };
                Ok(ProjectionDocument {
                    resolution,
                    layers: targets
                        .map(|t| t.document_layers(entity))
                        .unwrap_or_default(),
                })
            })
            .transpose()?;
        let current = materials
            .get(
                &world
                    .get::<MeshMaterial3d<StandardMaterial>>(entity)
                    .ok_or("Missing or unsupported project material component")?
                    .0,
            )
            .ok_or("Missing project material asset")?;
        let mut material = if let Some(targets) = targets {
            targets.document_material(
                entity,
                &world
                    .get::<MeshMaterial3d<StandardMaterial>>(entity)
                    .ok_or("Missing or unsupported project material component")?
                    .0,
                current,
                materials,
            )?
        } else {
            current.clone()
        };
        #[cfg(feature = "mesh_painting")]
        let shared = crate::uv_layer_scene::capture(world, entity, current)?;
        #[cfg(feature = "mesh_painting")]
        let (uv_layers, mesh_uv) = if let Some((layers, original)) = shared {
            material = original;
            (Some(layers), None)
        } else {
            (None, crate::project_uv::capture(world, entity, &material)?)
        };
        #[cfg(feature = "mesh_painting")]
        let mesh_uv = mesh_uv.map(|(data, original)| {
            material = original;
            data
        });
        #[cfg(not(feature = "mesh_painting"))]
        let mesh_uv = None;
        #[cfg(not(feature = "mesh_painting"))]
        let uv_layers = None;
        #[cfg(feature = "mesh_painting")]
        if let Some(shown) = world.get::<crate::surface_shading::ShownShading>(entity) {
            shown.unpainted(&mut material);
        }
        if canvas.is_some() {
            if material.base_color != Color::WHITE {
                return Err("Canvas base color was externally edited; restore its white display material before saving.".into());
            }
            if let Some(texture) = world.get::<crate::CanvasTexture>(entity) {
                if material.base_color_texture.as_ref() != Some(&texture.image_handle) {
                    return Err(
                        "Canvas display texture no longer belongs to its layer pipeline".into(),
                    );
                }
            }
            material.base_color_texture = None;
        }
        #[cfg(feature = "selection")]
        let selectable = world.get::<crate::Selectable>(entity).map(|s| s.id.clone());
        #[cfg(not(feature = "selection"))]
        let selectable = None;
        #[cfg(feature = "mesh_painting")]
        let paintable = world
            .get::<crate::PaintableMesh>(entity)
            .map(|p| (p.mesh_id, StorageDocument::capture(p.storage_mode)));
        #[cfg(not(feature = "mesh_painting"))]
        let paintable = None;
        objects.push(Arc::new(ObjectDocument {
            animation: world.get(entity).cloned().map(Arc::new),
            id,
            name: world.get::<Name>(entity).map(|v| v.as_str().to_string()),
            selectable,
            translation: transform.translation.to_array(),
            rotation: transform.rotation.to_array(),
            scale: transform.scale.to_array(),
            hidden: world
                .get::<Visibility>(entity)
                .is_some_and(|v| *v == Visibility::Hidden),
            mesh: mesh.map(Arc::new),
            material: MaterialDocument::capture(&material, images, &mut textures)?
                .with_waves(crate::waves::Waves::of_object(world, entity)),
            canvas,
            projection,
            paintable,
            mesh_uv,
            uv_layers: uv_layers.map(Arc::new),
            #[cfg(feature = "sculpting")]
            sculpt: None,
            #[cfg(feature = "sculpting")]
            surface,
            polygons,
            #[cfg(feature = "sculpting")]
            guides: world
                .get::<crate::sculpt_mode::SculptGuides>(entity)
                .cloned(),
            #[cfg(feature = "mesh_painting")]
            painted_height: crate::painted_height::saved(world, entity),
            #[cfg(not(feature = "mesh_painting"))]
            painted_height: None,
            #[cfg(feature = "mesh_painting")]
            material_graph: world
                .get::<crate::surface_shading::OwnSurface>(entity)
                .map(|own| (*own.graph).clone()),
            #[cfg(not(feature = "mesh_painting"))]
            material_graph: None,
        }));
    }
    objects.sort_by_key(|o| o.id);
    let next_plane = world
        .get_resource::<CanvasPlaneIdGenerator>()
        .map_or(0, CanvasPlaneIdGenerator::document_next_id)
        .max(
            objects
                .iter()
                .filter_map(|o| o.canvas.as_ref().map(|c| c.plane_id.saturating_add(1)))
                .max()
                .unwrap_or(0),
        );
    let next_mesh = objects
        .iter()
        .filter_map(|o| o.paintable.as_ref().map(|p| p.0.saturating_add(1)))
        .max()
        .unwrap_or(0);
    #[cfg(feature = "mesh_painting")]
    let next_mesh = next_mesh.max(
        world
            .get_resource::<crate::MeshIdGenerator>()
            .map_or(0, crate::MeshIdGenerator::document_next_id),
    );
    let active_canvas = world
        .get_resource::<crate::ActiveCanvasPlane>()
        .and_then(|a| a.entity)
        .and_then(|e| world.get::<CanvasPlane>(e))
        .map(|c| c.plane_id);
    #[cfg(feature = "sculpting")]
    let sculpt_brush = world
        .get_resource::<crate::SculptState>()
        .map(|s| (crate::sculpt_mode::sculpt_snapshot(s), s.brush_autosmooth));
    #[cfg(not(feature = "sculpting"))]
    let sculpt_brush = None;
    let version = storage_version(&objects);
    let document = ProjectDocument {
        format: "pentimento-project".into(),
        version,
        next_object_id: next,
        next_plane_id: next_plane,
        next_mesh_id: next_mesh,
        next_stroke_id: world
            .get_resource::<crate::StrokeIdGenerator>()
            .map_or(0, crate::StrokeIdGenerator::document_next_id),
        object_counter: crate::add_object::project_counter(world).max(
            objects
                .iter()
                .filter_map(|o| {
                    o.selectable
                        .as_ref()
                        .and_then(|s| s.strip_prefix("object_"))
                        .and_then(|s| s.parse::<u64>().ok())
                })
                .max()
                .unwrap_or(0),
        ),
        uv_receiver: world
            .get_resource::<crate::PaintMode>()
            .and_then(|p| p.direct_target)
            .and_then(|e| {
                world.get::<ProjectObjectId>(e).map(|id| id.0).or_else(|| {
                    assigned
                        .iter()
                        .find_map(|(entity, id)| (*entity == e).then_some(*id))
                })
            })
            .filter(|_| objects.iter().any(|o| o.uv_layers.is_some()))
            .filter(|id| {
                objects.iter().any(|o| {
                    o.id == *id
                        && matches!(o.paintable.as_ref(), Some((_, StorageDocument::Uv(..))))
                })
            }),
        objects,
        textures: textures.documents,
        brush: BrushDocument {
            paint: painting.brush_preset.clone(),
            color: painting.brush_color,
            blend: match painting.blend_mode {
                painting::BlendMode::Normal => BlendMode::Normal,
                painting::BlendMode::Erase => BlendMode::Erase,
            },
            sculpt: sculpt_brush,
        },
        active_canvas,
        live_projection: world
            .get_resource::<crate::ProjectionMode>()
            .is_some_and(|p| p.live_projection),
        view: cameras.into_iter().next(),
        lighting: world
            .get_resource::<crate::SceneLighting>()
            .map(|s| s.settings.clone()),
        ambient_occlusion: world
            .get_resource::<crate::SceneAmbientOcclusion>()
            .map(|s| s.settings.clone()),
        mesh_brush,
        look,
    };
    Ok((document, assigned))
}
pub(crate) fn validate_lighting(l: &pentimento_ipc::LightingSettings) -> Result<(), String> {
    let single = [
        l.sun_intensity,
        l.ambient_intensity,
        l.time_of_day,
        l.azimuth_angle,
    ];
    let vectors = l.sun_direction.iter().chain(&l.sun_color);
    let mut values = vectors.chain(&l.ambient_color).chain(&single);
    let direction = Vec3::from_array(l.sun_direction).length_squared();
    let valid = values.all(|v| v.is_finite())
        && direction.is_finite()
        && direction > 0.0
        && l.sun_intensity >= 0.0
        && l.ambient_intensity >= 0.0
        && (0.0..=24.0).contains(&l.time_of_day)
        && [l.cloudiness, l.moon_phase, l.pollution]
            .iter()
            .all(|v| (0.0..=1.0).contains(v));
    valid.then_some(()).ok_or("Invalid project lighting".into())
}

pub(crate) fn validate_ambient_occlusion(
    a: &pentimento_ipc::AmbientOcclusionSettings,
) -> Result<(), String> {
    (a.quality_level <= 3 && (0.0625..=4.0).contains(&a.constant_object_thickness))
        .then_some(())
        .ok_or("Invalid project ambient occlusion".into())
}

/// Apply the same invariant before an edit is committed or a document is opened.
/// Check the quaternion before asking the math library for an affine matrix.
pub(crate) fn validate_transform(transform: &Transform) -> Result<(), String> {
    let rotation = transform.rotation;
    if !transform.translation.is_finite()
        || !rotation.is_finite()
        || !transform.scale.is_finite()
        || (rotation.length_squared() - 1.0).abs() > 1e-4
    {
        return Err(
            "Invalid project transform. Use finite coordinates and a unit quaternion.".into(),
        );
    }
    let affine = transform.compute_affine();
    let determinant = affine.matrix3.determinant();
    if !affine.is_finite() || !determinant.is_finite() || determinant == 0. {
        return Err(
            "Invalid project transform. Use nonzero scale and a finite, invertible transform."
                .into(),
        );
    }
    Ok(())
}

#[cfg(any(
    feature = "mesh_editing",
    all(feature = "agent", not(target_arch = "wasm32"))
))]
pub(crate) fn validate_rename(name: &str) -> Result<(), String> {
    if name.trim().is_empty() || name.contains('\0') {
        return Err("Use a nonempty object name without a NUL character.".into());
    }
    Ok(())
}

impl ProjectDocument {
    fn validate(&self) -> Result<(), String> {
        self.validate_after(None)
    }

    /// Only the session can supply a previously validated revision. Reuse
    /// local checks on its unchanged allocations, never identity, allocation
    /// counter, version, transform, reference or cross-owner checks. Opening
    /// and saving always verify the complete document.
    fn validate_after(&self, previous: Option<&Self>) -> Result<(), String> {
        if self.format != "pentimento-project" {
            return Err("Not a Pentimento project".into());
        }
        if !(1..=VERSION).contains(&self.version) {
            return Err(unsupported_version(self.version));
        }
        let text = self.version < 4;
        if self.view.as_ref().is_some_and(|v| {
            !v.valid()
                || !v.restore().calculate_position().is_finite()
                || !Transform::from_translation(v.restore().calculate_position())
                    .looking_at(Vec3::from_array(v.target), Vec3::Y)
                    .compute_affine()
                    .is_finite()
        }) {
            return Err("Invalid project camera".into());
        }
        if let Some(lighting) = &self.lighting {
            validate_lighting(lighting)?;
        }
        if let Some(shading) = &self.ambient_occlusion {
            validate_ambient_occlusion(shading)?;
        }
        #[cfg(feature = "atmosphere")]
        if let Some(look) = &self.look {
            if text {
                return Err("Version-incompatible project lights".into());
            }
            look.validate()?;
        }
        if self.object_counter == u64::MAX
            || self.next_stroke_id == u64::MAX
            || self.next_object_id == u64::MAX
            || self.next_plane_id == u32::MAX
            || self.next_mesh_id == u32::MAX
        {
            return Err("Invalid or exhausted project counters".into());
        }
        if !crate::brush_presets::valid_project_brushes(
            &self.brush.paint,
            self.brush.color,
            self.brush.blend,
            self.brush.sculpt.as_ref().map(|(s, a)| (s, *a)),
        ) {
            return Err("Invalid project brush parameters".into());
        }
        #[cfg(not(feature = "sculpting"))]
        if self.brush.sculpt.is_some() {
            return Err("This build cannot open sculpt project data".into());
        }
        if let Some(brush) = &self.mesh_brush {
            if self.version < 2
                || !crate::brush_presets::valid_project_brushes(
                    &brush.preset,
                    brush.color,
                    brush.blend,
                    None,
                )
            {
                return Err("Invalid/version-incompatible DirectUV brush state".into());
            }
        }
        #[cfg(not(feature = "mesh_painting"))]
        if self.mesh_brush.is_some()
            || self
                .objects
                .iter()
                .any(|o| o.mesh_uv.is_some() || o.uv_layers.is_some())
        {
            return Err("This build cannot restore DirectUV paint data".into());
        }
        let mut ids = HashSet::new();
        let mut planes = HashSet::new();
        let mut mesh_ids = HashSet::new();
        let mut selections = HashSet::new();
        let mut pixels = 0usize;
        let mut records = 0usize;
        let mut image_bytes = 0usize;
        #[cfg(feature = "atmosphere")]
        if let Some(look) = &self.look {
            image_bytes = look.byte_count();
        }
        if text && !self.textures.is_empty() {
            return Err("Invalid project textures".into());
        }
        for texture in &self.textures {
            texture.validate()?;
            image_bytes = image_bytes.saturating_add(texture.byte_count());
        }
        let previous = previous.filter(|old| !text && old.version == self.version);
        for (index, o) in self.objects.iter().enumerate() {
            // Reordering or deleting an object can invalidate the index hint.
            // A missed match only costs an extra check.
            let prior = previous
                .and_then(|old| old.objects.get(index))
                .filter(|old| old.id == o.id);
            if o.id == 0
                || o.id >= self.next_object_id
                || !ids.insert(o.id)
                || (text && o.name.as_ref().is_some_and(|s| s.len() > 256))
                || o.selectable.as_ref().is_some_and(|s| {
                    s.is_empty() || (text && s.len() > 256) || !selections.insert(s)
                })
            {
                return Err("Invalid/duplicate project object identity".into());
            }
            validate_transform(&Transform {
                translation: Vec3::from_array(o.translation),
                rotation: Quat::from_array(o.rotation),
                scale: Vec3::from_array(o.scale),
            })?;
            if o.selectable
                .as_ref()
                .and_then(|s| s.strip_prefix("object_"))
                .and_then(|s| s.parse::<u64>().ok())
                .is_some_and(|n| n > self.object_counter)
            {
                return Err("Invalid selectable object allocation counter".into());
            }
            #[cfg(feature = "sculpting")]
            if (text && o.surface.is_some()) || (!text && o.sculpt.is_some()) {
                return Err("Version-incompatible sculpt data".into());
            }
            #[cfg(feature = "sculpting")]
            if let Some(guides) = &o.guides {
                guides.validate()?;
            }
            if o.painted_height.is_some_and(|height| !height.is_valid()) {
                return Err("The project has invalid settings for painted height.".into());
            }
            #[cfg(feature = "sculpting")]
            let derived = o.surface.is_some();
            #[cfg(not(feature = "sculpting"))]
            let derived = false;
            let same_mesh = o
                .mesh
                .as_ref()
                .zip(prior.and_then(|p| p.mesh.as_ref()))
                .is_some_and(|(a, b)| Arc::ptr_eq(a, b));
            match &o.mesh {
                Some(mesh) if !derived && text => mesh.validate_text()?,
                Some(mesh) if !derived => {
                    if !same_mesh {
                        mesh.validate()?;
                    }
                }
                None if derived => {}
                _ => return Err("Missing or duplicate project mesh".into()),
            }
            if let Some(animation) = &o.animation {
                if text || derived || o.canvas.is_some() || o.polygons.is_some() {
                    return Err(
                        "Animation requires a plain triangle mesh in a binary project".into(),
                    );
                }
                let mesh = o.mesh.as_ref().ok_or("The animated mesh is missing")?;
                if !same_mesh
                    || prior
                        .and_then(|p| p.animation.as_ref())
                        .is_none_or(|a| !Arc::ptr_eq(a, animation))
                {
                    animation.check_mesh(&mesh.positions)?;
                }
            }
            if o.polygons.is_some() && (derived || o.canvas.is_some()) {
                return Err("Project polygons belong to no mesh".into());
            }
            o.material.validate()?;
            #[cfg(feature = "mesh_painting")]
            if let Some(graph) = &o.material_graph {
                crate::surface_shading::OwnSurface::of(graph.clone())?;
            }
            if !o.material.has_textures(&self.textures) || text && !o.material.is_plain() {
                return Err("Invalid project material textures".into());
            }
            records = records.saturating_add(o.vertex_count());
            image_bytes = image_bytes
                .saturating_add(o.material.texture.as_ref().map_or(0, |i| i.byte_count()));
            if let Some(c) = &o.canvas {
                if prior.is_none_or(|old| !Arc::ptr_eq(old, o)) {
                    c.layers.validate()?;
                }
                if c.plane_id >= self.next_plane_id
                    || !planes.insert(c.plane_id)
                    || !c.world_width.is_finite()
                    || !c.world_height.is_finite()
                    || c.world_width <= 0.0
                    || c.world_height <= 0.0
                    || c.camera_position
                        .iter()
                        .chain(&c.camera_target)
                        .flatten()
                        .any(|v| !v.is_finite())
                {
                    return Err("Invalid project canvas identity/view".into());
                }
                pixels = pixels.saturating_add(
                    c.layers
                        .layers
                        .iter()
                        .map(|l| l.pixels.len())
                        .sum::<usize>(),
                );
            }
            if let Some((id, storage)) = &o.paintable {
                storage.validate()?;
                if *id >= self.next_mesh_id || !mesh_ids.insert(*id) {
                    return Err("Invalid project mesh paint identity".into());
                }
            }
            if let Some(layers) = &o.uv_layers {
                if prior
                    .and_then(|p| p.uv_layers.as_ref())
                    .is_none_or(|d| !Arc::ptr_eq(d, layers))
                {
                    layers.validate()?;
                }
                if self.version < 3
                    || self.version < RECIPES && layers.has_recipes()
                    || o.mesh_uv.is_some()
                    || o.canvas.is_some()
                    || !o.has_uv0()
                    || self.mesh_brush.is_none()
                {
                    return Err("Version-incompatible or duplicate UV layer owner".into());
                }
                match &o.paintable {
                    Some((_, StorageDocument::Uv(w, h)))
                        if (*w, *h) == (layers.width, layers.height) => {}
                    _ => return Err("UV layer dimensions/storage disagree".into()),
                }
                if o.projection.as_ref().is_some_and(|p| {
                    !p.layers.is_empty() || p.resolution != (layers.width, layers.height)
                }) {
                    return Err("UV layer receiver has a competing projection owner".into());
                }
                pixels = pixels.saturating_add(layers.value_count().div_ceil(4));
            }
            match (&o.paintable, &o.mesh_uv) {
                (Some((_, StorageDocument::Uv(w, h))), Some(uv)) if self.version >= 2 => {
                    uv.validate_after((*w, *h), prior.and_then(|p| p.mesh_uv.as_ref()))?;
                    if self.mesh_brush.is_none() || o.canvas.is_some() || !o.has_uv0() {
                        return Err(
                            "Missing DirectUV brush/mesh UV0 or incompatible canvas owner".into(),
                        );
                    }
                    if o.projection.as_ref().is_some_and(|p| !p.layers.is_empty())
                        && !uv
                            .pixels
                            .all(|pixels| pixels.iter().flatten().all(|p| p.to_bits() == 0))
                    {
                        return Err(
                            "Simultaneous DirectUV/projection paint ownership is unsupported"
                                .into(),
                        );
                    }
                    pixels = pixels.saturating_add(uv.pixels.len());
                }
                (Some((_, StorageDocument::Uv(..))), None)
                    if self.version >= 2 && o.uv_layers.is_none() =>
                {
                    return Err("Missing required v2 DirectUV surface".into());
                }
                (_, Some(_)) => {
                    return Err("DirectUV surface requires v2 UV-atlas paintable ownership".into());
                }
                _ => {}
            }
            #[cfg(not(feature = "mesh_painting"))]
            if o.paintable.is_some() {
                return Err("This build cannot restore mesh painting components".into());
            }
            #[cfg(not(feature = "selection"))]
            if o.selectable.is_some() {
                return Err("This build cannot restore selectable objects".into());
            }
            #[cfg(feature = "sculpting")]
            if let Some(s) = &o.sculpt {
                records = records.saturating_add(s.record_count());
            }
        }
        if self.active_canvas.is_some_and(|p| !planes.contains(&p)) {
            return Err("Missing active project canvas".into());
        }
        for o in &self.objects {
            if let Some(p) = &o.projection {
                let (w, h) = p.resolution;
                let n = (w as usize)
                    .checked_mul(h as usize)
                    .ok_or("Projection size overflow")?;
                let mut layer_ids = HashSet::new();
                if !painting::valid_extent(w, h) || p.layers.len() > planes.len() {
                    return Err("Invalid project projection dimensions/count".into());
                }
                for (plane, data) in &p.layers {
                    if !planes.contains(plane)
                        || !layer_ids.insert(*plane)
                        || data.len() != n
                        || data
                            .iter()
                            .flatten()
                            .any(|v| !v.is_finite() || !(0.0..=1.0).contains(v))
                    {
                        return Err("Invalid/missing project projection layer or canvas".into());
                    }
                    pixels = pixels.saturating_add(data.len());
                }
            }
        }
        if self.uv_receiver.is_some_and(|id| {
            self.version < 3
                || !self.objects.iter().any(|o| {
                    o.id == id && matches!(o.paintable.as_ref(), Some((_, StorageDocument::Uv(..))))
                })
        }) {
            return Err("Missing/version-incompatible active UV receiver".into());
        }
        if text && pixels > TEXT_LIMITS.pixels {
            return Err("This project has too much paint to save or open. \
                Merge layers or choose smaller texture sizes."
                .into());
        }
        if text && records > TEXT_LIMITS.records {
            return Err("This project has too much geometry for its file version".into());
        }
        if text && image_bytes > TEXT_LIMITS.image_bytes {
            return Err("This project has too many or too large pictures. \
                Use smaller ones."
                .into());
        }
        Ok(())
    }
    /// Everything `prepare` demands that `validate` does not see. Saving checks it as
    /// well, so a file that was written can be opened.
    fn check_paint(&self) -> Result<(), String> {
        for o in &self.objects {
            if let Some(uv) = &o.mesh_uv {
                let c = o.material.linear_color();
                if c.iter()
                    .zip(&uv.original_linear_color)
                    .any(|(a, b)| a.to_bits() != b.to_bits())
                {
                    return Err("DirectUV baseline color disagrees with original material".into());
                }
                if let Some(image) = o.material.color_image(&self.textures) {
                    image.validate_direct_uv(uv.width, uv.height)?;
                }
            }
            if let Some(layers) = &o.uv_layers
                && let Some(image) = o.material.color_image(&self.textures)
            {
                image.validate_direct_uv(layers.width, layers.height)?;
            }
        }
        Ok(())
    }
    fn prepare(mut self) -> Result<PreparedProject, String> {
        self.validate()?;
        self.check_paint()?;
        self.workspace().check().map_err(|e| {
            format!("Cannot rebuild the editable project in the available memory. {e}")
        })?;
        let mut painting = PaintingResource::new();
        painting.set_brush_preset(self.brush.paint.clone());
        painting.set_brush_color(self.brush.color);
        painting.set_blend_mode_ipc(self.brush.blend);
        let mut objects = Vec::new();
        objects
            .try_reserve_exact(self.objects.len())
            .map_err(|e| format!("Not enough memory for the project objects. {e}"))?;
        for stored in std::mem::take(&mut self.objects) {
            let mut document = Arc::unwrap_or_clone(stored);
            if let Some(c) = &document.canvas {
                painting.restore_document_layers(c.plane_id, c.layers.clone())?;
            }
            let raw = document
                .mesh
                .take()
                .map(Arc::unwrap_or_clone)
                .map(MeshDocument::restore);
            #[cfg(feature = "sculpting")]
            let sculpt = match (document.surface.take(), document.sculpt.take()) {
                (Some(SurfaceDocument(mesh)), _) => Some(mesh),
                (None, Some(old)) => Some(restore_sculpt(old, raw.as_ref())?),
                (None, None) => None,
            };
            #[cfg(feature = "sculpting")]
            let raw = raw.or_else(|| sculpt.as_ref().map(|mesh| mesh.to_bevy_mesh()));
            let mesh = raw.ok_or("Missing project mesh")?;
            #[cfg(feature = "mesh_editing")]
            let polygons = document
                .polygons
                .take()
                .map(|polygons| crate::ModelPolygons::restore(&polygons, &mesh))
                .transpose()
                .map_err(|error| format!("The project contains {error}"))?;
            objects.push(PreparedObject {
                #[cfg(feature = "mesh_editing")]
                polygons,
                #[cfg(feature = "sculpting")]
                sculpt: sculpt
                    .map(|surface| crate::sculpt_mode::SculptSurface::new(surface, &mesh)),
                document,
                mesh,
            });
        }
        Ok(PreparedProject {
            document: self,
            objects,
            painting,
        })
    }
}
/// The sculpted surface of a version 1 to 3 project, which also holds the mesh made
/// from it.
#[cfg(feature = "sculpting")]
fn restore_sculpt(
    document: sculpting::chunking::ChunkedDocument,
    rendered: Option<&Mesh>,
) -> Result<sculpting::ChunkedMesh, String> {
    let surface = document.restore()?;
    let rendered = rendered.ok_or("Missing project mesh")?;
    let own = MeshDocument::capture(&surface.to_bevy_mesh())?;
    // The mesh is the untouched original if sculpt mode was entered and left without
    // a change. Importing it again must then give the same surface.
    let matches = own.same_sculpt_surface(&MeshDocument::capture(rendered)?)
        || sculpting::ChunkedMesh::from_bevy_mesh(rendered)
            .ok()
            .and_then(|mesh| MeshDocument::capture(&mesh.to_bevy_mesh()).ok())
            .is_some_and(|mesh| own.same_sculpt_surface(&mesh));
    if !matches {
        return Err("Project sculpt geometry and render mesh disagree".into());
    }
    Ok(surface)
}
fn clear_messages<T: Message>(world: &mut World) {
    if let Some(mut m) = world.get_resource_mut::<Messages<T>>() {
        m.clear();
    }
}
fn queued<T: Message>(world: &World) -> bool {
    world
        .get_resource::<Messages<T>>()
        .is_some_and(|m| !m.is_empty())
}
fn pending_document_commands(world: &World) -> bool {
    let pending = queued::<crate::AddObjectEvent>(world)
        || queued::<crate::CanvasPlaneEvent>(world)
        || queued::<crate::PaintEvent>(world)
        || queued::<crate::ProjectionEvent>(world)
        || queued::<crate::EditModeEvent>(world);
    #[cfg(feature = "sculpting")]
    let pending = pending || queued::<crate::SculptEvent>(world);
    #[cfg(feature = "mesh_editing")]
    let pending = pending || queued::<crate::MeshEditEvent>(world);
    #[cfg(feature = "mesh_painting")]
    let pending = pending || queued::<crate::MeshPaintEvent>(world);
    pending
}
fn save_ready(world: &mut World) -> Result<(), String> {
    let pending = pending_document_commands(world);
    let projection_pending = !crate::projection_painting::document_projection_settled(world);
    if pending || projection_pending {
        Err("Wait for the scene and live projection to settle, then save again; no project file was changed.".into())
    } else {
        Ok(())
    }
}
fn new_document(world: &mut World) -> ProjectDocument {
    let painting = PaintingResource::default();
    ProjectDocument {
        format: "pentimento-project".into(),
        version: RECIPES - 1,
        next_object_id: 1,
        next_plane_id: 0,
        next_mesh_id: 0,
        next_stroke_id: 0,
        object_counter: 0,
        objects: Vec::new(),
        textures: Vec::new(),
        active_canvas: None,
        uv_receiver: None,
        live_projection: false,
        brush: BrushDocument {
            paint: painting.brush_preset,
            color: painting.brush_color,
            blend: BlendMode::Normal,
            sculpt: None,
        },
        mesh_brush: None,
        look: None,
        view: world
            .query_filtered::<Entity, With<crate::MainCamera>>()
            .iter(world)
            .next()
            .map(|_| ViewDocument::capture(&crate::OrbitCamera::default())),
        lighting: world
            .contains_resource::<crate::SceneLighting>()
            .then(pentimento_ipc::LightingSettings::default),
        ambient_occlusion: world
            .contains_resource::<crate::SceneAmbientOcclusion>()
            .then(pentimento_ipc::AmbientOcclusionSettings::default),
    }
}
fn install(world: &mut World, prepared: PreparedProject) -> Result<(), String> {
    idle(world)?;
    let most = crate::graphics_limits::largest_buffer(world);
    let edge = crate::graphics_limits::texture_edge(world);
    let textures = &prepared.document.textures;
    for image in textures {
        crate::graphics_limits::texture(image.dimensions(), edge)?;
    }
    for object in &prepared.objects {
        let doc = &object.document;
        if let Some(canvas) = &doc.canvas {
            crate::graphics_limits::texture((canvas.layers.width, canvas.layers.height), edge)?;
        }
        if let Some(projection) = &doc.projection
            && !projection.layers.is_empty()
        {
            crate::graphics_limits::texture(projection.resolution, edge)?;
        }
        if let Some((_, StorageDocument::Uv(w, h))) = &doc.paintable {
            crate::graphics_limits::texture((*w, *h), edge)?;
        }
        if let Some(image) = doc.material.color_image(textures) {
            crate::graphics_limits::texture(image.dimensions(), edge)?;
        }
        crate::graphics_limits::check(&object.mesh, most)
            .map_err(|e| format!("An object of the project is too large. {e}"))?;
    }
    if !world.contains_resource::<Assets<Mesh>>()
        || !world.contains_resource::<Assets<Image>>()
        || !world.contains_resource::<Assets<StandardMaterial>>()
    {
        return Err("Project assets unavailable; document unchanged".into());
    }
    let old = document_entities(world);
    if prepared.document.view.is_some()
        && world
            .query_filtered::<Entity, With<crate::MainCamera>>()
            .iter(world)
            .count()
            != 1
    {
        return Err("Project requires exactly one main orbit camera in this editor".into());
    }
    if prepared.document.lighting.is_some() && !world.contains_resource::<crate::SceneLighting>()
        || prepared.document.ambient_occlusion.is_some()
            && !world.contains_resource::<crate::SceneAmbientOcclusion>()
    {
        return Err("Project lighting resources unavailable".into());
    }
    // No fallible operations follow. Asset handles/Entity IDs are recreated locally.
    if let Some(mut out) = world.get_resource_mut::<OutboundUiMessages>() {
        out.messages.clear();
    }
    for entity in old {
        world.despawn(entity);
    }
    #[cfg(feature = "sculpting")]
    if let Some(mut s) = world.get_resource_mut::<crate::sculpt_mode::SculptingData>() {
        // The entities that showed the surface went with the object.
        *s = Default::default();
    }
    #[cfg(feature = "sculpting")]
    crate::sculpt_mode::reset_passage(world);
    #[cfg(feature = "atmosphere")]
    crate::look::install(world, prepared.document.look);
    crate::add_object::restore_project_counter(world, prepared.document.object_counter);
    world.insert_resource(prepared.painting);
    world.insert_resource(ProjectionTargets::default());
    #[cfg(feature = "mesh_painting")]
    world.insert_resource(crate::projection_painting::PendingUvApplies::default());
    #[cfg(feature = "mesh_painting")]
    world.insert_resource(crate::projection_painting::LiveUvPreview::default());
    if let Some(v) = &prepared.document.view {
        let e = world
            .query_filtered::<Entity, With<crate::MainCamera>>()
            .single(world)
            .expect("validated main camera");
        let orbit = v.restore();
        let transform = Transform::from_translation(orbit.calculate_position())
            .looking_at(orbit.target, Vec3::Y);
        world
            .entity_mut(e)
            .insert((orbit, transform, GlobalTransform::from(transform)));
    }
    if let Some(l) = &prepared.document.lighting {
        world.resource_mut::<crate::SceneLighting>().settings = l.clone();
    }
    if let Some(a) = &prepared.document.ambient_occlusion {
        world
            .resource_mut::<crate::SceneAmbientOcclusion>()
            .update(a.clone());
    }
    world.insert_resource(CanvasPlaneIdGenerator::from_document(
        prepared.document.next_plane_id,
    ));
    world.insert_resource(crate::StrokeIdGenerator::from_document(
        prepared.document.next_stroke_id,
    ));
    world.insert_resource(crate::PaintMode::default());
    world.insert_resource(crate::EditModeState::default());
    #[cfg(all(feature = "atmosphere", not(target_arch = "wasm32")))]
    crate::render_page::forget(world);
    world.insert_resource(crate::ActiveCanvasPlane::default());
    world.insert_resource(crate::GizmoState::default());
    if let Some(mut p) = world.get_resource_mut::<crate::FrontendScenePointerInput>() {
        p.clear();
    }
    #[cfg(feature = "selection")]
    world.insert_resource(crate::SelectionState::default());
    #[cfg(feature = "sculpting")]
    {
        world.insert_resource(crate::SculptState::default());
        if let Some((settings, autosmooth)) = &prepared.document.brush.sculpt {
            crate::sculpt_mode::restore_saved_brush(world, settings, *autosmooth, true)
                .expect("validated detached project brush");
        }
        clear_messages::<crate::SculptEvent>(world);
    }
    #[cfg(feature = "mesh_editing")]
    {
        world.insert_resource(crate::MeshEditState::default());
        clear_messages::<crate::MeshEditEvent>(world);
        world.insert_resource(crate::camera::ViewHold::default());
    }
    #[cfg(feature = "mesh_painting")]
    {
        world.insert_resource(crate::MeshPaintState::default());
        let mut mesh_painting = crate::MeshPaintingResource::default();
        if let Some(b) = &prepared.document.mesh_brush {
            mesh_painting.set_brush_preset(b.preset.clone());
            mesh_painting.set_brush_color(b.color);
            mesh_painting.set_blend_mode(match b.blend {
                BlendMode::Normal => painting::BlendMode::Normal,
                BlendMode::Erase => painting::BlendMode::Erase,
            });
        }
        world.insert_resource(mesh_painting);
        world.insert_resource(crate::MeshIdGenerator::from_document(
            prepared.document.next_mesh_id,
        ));
        clear_messages::<crate::MeshPaintEvent>(world);
    }
    clear_messages::<crate::PaintEvent>(world);
    clear_messages::<crate::CanvasPlaneEvent>(world);
    clear_messages::<crate::ProjectionEvent>(world);
    clear_messages::<crate::AddObjectEvent>(world);
    clear_messages::<crate::EditModeEvent>(world);
    clear_messages::<bevy::window::WindowEvent>(world);
    clear_messages::<bevy::window::CursorMoved>(world);
    clear_messages::<bevy::input::mouse::MouseMotion>(world);
    clear_messages::<bevy::input::mouse::MouseWheel>(world);
    clear_messages::<bevy::input::mouse::MouseButtonInput>(world);
    clear_messages::<bevy::input::keyboard::KeyboardInput>(world);
    if let Some(mut keys) = world.get_resource_mut::<ButtonInput<KeyCode>>() {
        keys.reset_all();
    }
    if let Some(mut buttons) = world.get_resource_mut::<ButtonInput<MouseButton>>() {
        buttons.reset_all();
    }
    if let Some(mut buffer) =
        world.get_resource_mut::<crate::painting_system::DirtyTileUploadBuffer>()
    {
        buffer.canvases.clear();
    }
    let mut active = None;
    let mut images = world.resource_mut::<Assets<Image>>();
    let textures: Vec<Handle<Image>> = prepared
        .document
        .textures
        .into_iter()
        .map(|texture| images.add(texture.restore()))
        .collect();
    for object in prepared.objects {
        let o = object.document;
        let waves = o.material.waves();
        let material = o
            .material
            .restore(&mut world.resource_mut::<Assets<Image>>(), &textures);
        let mh = world.resource_mut::<Assets<Mesh>>().add(object.mesh);
        let mat = world
            .resource_mut::<Assets<StandardMaterial>>()
            .add(material);
        // Project objects are roots. A headless host may have no visibility
        // or transform propagation pass before the next projection or export.
        let transform = Transform {
            translation: Vec3::from_array(o.translation),
            rotation: Quat::from_array(o.rotation),
            scale: Vec3::from_array(o.scale),
        };
        let mut entity = world.spawn((
            ProjectObjectId(o.id),
            Mesh3d(mh),
            MeshMaterial3d(mat.clone()),
            transform,
            GlobalTransform::from(transform),
            if o.hidden {
                InheritedVisibility::HIDDEN
            } else {
                InheritedVisibility::VISIBLE
            },
            if o.hidden {
                Visibility::Hidden
            } else {
                Visibility::Visible
            },
        ));
        if let Some(animation) = o.animation {
            entity.insert(Arc::unwrap_or_clone(animation));
        }
        if o.selectable.is_none() && o.canvas.is_none() {
            entity.insert(crate::Ground);
        }
        if let Some(name) = o.name {
            entity.insert(Name::new(name));
        }
        #[cfg(feature = "selection")]
        if let Some(id) = o.selectable {
            entity.insert(crate::Selectable { id });
        }
        #[cfg(feature = "mesh_painting")]
        if let Some((mesh_id, storage)) = &o.paintable {
            entity.insert(crate::PaintableMesh {
                mesh_id: *mesh_id,
                storage_mode: storage.restore(),
            });
        }
        #[cfg(feature = "mesh_painting")]
        if let Some(uv) = o.mesh_uv {
            let id = o.paintable.as_ref().unwrap().0;
            let entity_id = entity.id();
            crate::project_uv::install(world, entity_id, id, uv, mat.clone());
            entity = world.entity_mut(entity_id);
        }
        #[cfg(feature = "mesh_painting")]
        if let Some(layers) = o.uv_layers {
            let id = o.paintable.as_ref().unwrap().0;
            let entity_id = entity.id();
            crate::uv_layer_scene::install(
                world,
                entity_id,
                id,
                Arc::unwrap_or_clone(layers),
                mat.clone(),
            );
            entity = world.entity_mut(entity_id);
        }
        #[cfg(feature = "sculpting")]
        if let Some(surface) = object.sculpt {
            entity.insert(surface);
        }
        #[cfg(feature = "mesh_editing")]
        if let Some(polygons) = object.polygons {
            entity.insert(polygons);
        }
        #[cfg(feature = "sculpting")]
        if let Some(guides) = o.guides {
            entity.insert(guides);
        }
        #[cfg(feature = "mesh_painting")]
        if let Some(height) = o.painted_height {
            entity.insert(crate::painted_height::PaintedHeight(height));
        }
        waves.give(&mut entity);
        #[cfg(feature = "mesh_painting")]
        if let Some(graph) = o.material_graph
            && let Ok((own, _)) = crate::surface_shading::OwnSurface::of(graph)
        {
            entity.insert(own);
        }
        if let Some(c) = o.canvas {
            let mut plane = CanvasPlane::new(
                c.plane_id,
                c.layers.width,
                c.layers.height,
                c.world_width,
                c.world_height,
            );
            plane.paint_camera_pos = c.camera_position.map(Vec3::from_array);
            plane.paint_camera_target = c.camera_target.map(Vec3::from_array);
            plane.active = prepared.document.active_canvas == Some(c.plane_id);
            if plane.active {
                active = Some(entity.id());
            }
            entity.insert(plane);
        }
        if let Some(p) = o.projection {
            entity.insert(ProjectionTarget::uv_atlas(p.resolution));
            let id = entity.id();
            world
                .resource_mut::<ProjectionTargets>()
                .restore_document_layers(id, p.resolution, p.layers);
        }
    }
    #[cfg(feature = "mesh_painting")]
    if let Some(id) = prepared.document.uv_receiver {
        let entity = world
            .query::<(Entity, &ProjectObjectId)>()
            .iter(world)
            .find_map(|(e, i)| (i.0 == id).then_some(e));
        if let Some(mut mode) = world.get_resource_mut::<crate::PaintMode>() {
            mode.direct_target = entity;
        }
    }
    world.resource_mut::<crate::ActiveCanvasPlane>().entity = active;
    world.insert_resource(crate::ProjectionMode::default());
    world.resource_mut::<ProjectState>().next_object_id = prepared.document.next_object_id;
    world.resource_mut::<ProjectState>().generation =
        world.resource::<ProjectState>().generation.wrapping_add(1);
    if let Some(mut out) = world.get_resource_mut::<OutboundUiMessages>() {
        out.send(BevyToUi::EditModeChanged {
            mode: pentimento_ipc::EditMode::None,
        });
        out.send(BevyToUi::SelectionChanged {
            selected_ids: Vec::new(),
        });
    }
    let layers = crate::brush_ui::layer_message(world);
    if let Some(mut out) = world.get_resource_mut::<OutboundUiMessages>() {
        out.send(layers);
    }
    crate::brush_ui::send_brush_state(world);
    Ok(())
}
/// Read a project written as text. Versions 1 to 3 always are; later ones may be, for
/// tools that edit projects.
fn parse(bytes: &[u8]) -> Result<ProjectDocument, String> {
    // Header probe gives a useful unsupported-version error before interpreting v1 fields.
    #[derive(Deserialize)]
    struct Header {
        format: String,
        version: u32,
    }
    let h: Header =
        serde_json::from_slice(bytes).map_err(|e| format!("Invalid project JSON: {e}"))?;
    if h.format != "pentimento-project" {
        return Err("Not a Pentimento project".into());
    }
    if !(1..=VERSION).contains(&h.version) {
        return Err(unsupported_version(h.version));
    }
    // Room for the arrays of meshes, which `validate` limits on their own.
    let budget = TEXT_LIMITS.pixels + project_file::MAX_TEXT_BYTES as usize;
    painting::pixel_codec::with_budget(budget, || serde_json::from_slice(bytes))
        .map_err(|e| format!("Invalid project schema: {e}"))
}
/// Read and check a project file without touching the scene.
fn read_project(path: &Path) -> Result<(PreparedProject, FileIdentity), String> {
    let (document, identity) = read_document(path)?;
    Ok((document.prepare()?, identity))
}

fn read_document(path: &Path) -> Result<(ProjectDocument, FileIdentity), String> {
    let mut file = project_file::open_regular(path)?;
    let identity = FileIdentity::of(&mut file).map_err(|e| format!("Cannot read project: {e}"))?;
    let document = match project_file::decode::<ProjectDocument>(&mut file)? {
        Some((version, document)) if version == document.version => document,
        Some(_) => return Err(project_file::DAMAGED.into()),
        None => {
            let mut bytes = Vec::new();
            std::io::Seek::rewind(&mut file).map_err(|e| e.to_string())?;
            file.take(project_file::MAX_TEXT_BYTES + 1)
                .read_to_end(&mut bytes)
                .map_err(|e| e.to_string())?;
            if bytes.len() as u64 > project_file::MAX_TEXT_BYTES {
                return Err("Project text exceeds 64 MiB".into());
            }
            parse(&bytes)?
        }
    };
    Ok((document, identity))
}
/// Check and write a project file. What cannot be opened again is not written.
fn write_project(
    document: &ProjectDocument,
    path: &Path,
    expected: Option<&FileIdentity>,
) -> Result<FileIdentity, String> {
    validate_for_write(document)?;
    project_file::replace(path, expected, |file| {
        project_file::encode(file, document.version, document)
    })
}

fn validate_for_write(document: &ProjectDocument) -> Result<(), String> {
    document.validate()?;
    document.check_paint()?;
    #[cfg(feature = "sculpting")]
    for SurfaceDocument(mesh) in document.objects.iter().filter_map(|o| o.surface.as_ref()) {
        sculpting::validate_sculpt_surface(mesh).map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// Encode the current project for a host-owned store. A successful capture
/// assigns persistent object IDs but does not acknowledge durable storage.
pub fn project_bytes(world: &mut World) -> Result<Vec<u8>, String> {
    encode_project(world, |_, _| Ok(())).map(|(bytes, ())| bytes)
}

/// Capture one self-contained project and its content identity together.
/// After a successful write, a host that owns storage can pass the returned
/// token to [`ProjectState::acknowledge_save`] in the same world. An autosave
/// should never acknowledge a user-initiated save.
pub fn project_snapshot(world: &mut World) -> Result<(Vec<u8>, ProjectRevision), String> {
    encode_project(world, ProjectDocument::revision)
}

fn encode_project<T>(
    world: &mut World,
    identify: impl FnOnce(&ProjectDocument, u64) -> Result<T, String>,
) -> Result<(Vec<u8>, T), String> {
    save_ready(world)?;
    #[cfg(feature = "mesh_painting")]
    crate::uv_layer_scene::merge_mixed_paint(world)?;
    let (document, assigned) = capture(world)?;
    validate_for_write(&document)?;
    let token = identify(&document, project_generation(world))?;
    let bytes = project_file::encode(
        std::io::Cursor::new(Vec::new()),
        document.version,
        &document,
    )?
    .into_inner();
    for (entity, id) in assigned {
        world.entity_mut(entity).insert(ProjectObjectId(id));
    }
    world.init_resource::<ProjectState>();
    world.resource_mut::<ProjectState>().next_object_id = document.next_object_id;
    Ok((bytes, token))
}

/// Replace an idle editor with a detached project after the host has obtained
/// permission to discard the current document. The imported file has no path.
pub fn open_project_bytes(world: &mut World, bytes: Vec<u8>) -> Result<(), String> {
    save_ready(world)?;
    let document: ProjectDocument = if bytes.starts_with(&project_file::MAGIC) {
        let (version, document) =
            project_file::decode_stream::<ProjectDocument>(std::io::Cursor::new(bytes))?
                .ok_or("Invalid container")?;
        if version != document.version {
            return Err(project_file::DAMAGED.into());
        }
        document
    } else {
        if bytes.len() as u64 > project_file::MAX_TEXT_BYTES {
            return Err("Project text exceeds 64 MiB".into());
        }
        parse(&bytes)?
    };
    let prepared = document.prepare()?;
    world.init_resource::<ProjectState>();
    install(world, prepared)?;
    let revision = project_revision(world).ok();
    let mut state = world.resource_mut::<ProjectState>();
    state.path = None;
    state.owned = None;
    state.saved_revision = revision;
    state.blocked = false;
    state.notice = Some("Project opened. Save a copy to keep changes.".into());
    send_state(world);
    Ok(())
}

/// The document of a project file as JSON with all arrays in place, for tools and
/// tests. Written back as text, it opens like the original.
pub fn project_file_as_json(path: &Path) -> Result<serde_json::Value, String> {
    let mut file = project_file::open_regular(path)?;
    match project_file::decode::<ProjectDocument>(&mut file)? {
        Some((_, document)) => serde_json::to_value(&document).map_err(|e| e.to_string()),
        None => {
            let text = std::fs::read(path).map_err(|e| e.to_string())?;
            serde_json::from_slice(&text).map_err(|e| e.to_string())
        }
    }
}
/// Vertices and pixels up to which a project is written while the editor waits.
const QUICK_ELEMENTS: usize = 1 << 20;
/// File size up to which a project is opened while the editor waits.
const QUICK_BYTES: u64 = 8 << 20;
impl ProjectDocument {
    fn is_quick(&self) -> bool {
        let elements = self.objects.iter().map(|o| {
            let canvas = o
                .canvas
                .as_ref()
                .map_or(0, |c| c.layers.layers.iter().map(|l| l.pixels.len()).sum());
            let projection = o
                .projection
                .as_ref()
                .map_or(0, |p| p.layers.iter().map(|(_, pixels)| pixels.len()).sum());
            let image = o
                .material
                .texture
                .as_ref()
                .map_or(0, |i| i.byte_count() / 4);
            o.vertex_count()
                + image
                + canvas
                + projection
                + o.mesh_uv.as_ref().map_or(0, |uv| uv.pixels.len())
                + o.uv_layers
                    .as_ref()
                    .map_or(0, |uv| uv.stored_count().div_ceil(4))
        });
        let textures = self.textures.iter().map(|t| t.byte_count() / 4);
        #[cfg(feature = "atmosphere")]
        let textures = textures.chain(self.look.iter().map(|l| l.byte_count() / 4));
        elements.chain(textures).sum::<usize>() <= QUICK_ELEMENTS
    }
}
/// While a scene operation needs several frames, its receiver keeps the file
/// slot occupied. No background thread waits for the scene at shutdown.
#[cfg(all(feature = "atmosphere", not(target_arch = "wasm32")))]
#[path = "project_step.rs"]
mod step;
#[cfg(all(feature = "atmosphere", not(target_arch = "wasm32")))]
pub(crate) use step::FileStep;

fn file_worker(
    sender: std::sync::mpsc::Sender<Finished>,
    work: impl FnOnce() -> Finished + Send + 'static,
) -> Result<std::thread::JoinHandle<()>, String> {
    std::thread::Builder::new()
        .name("project file".into())
        .spawn(move || {
            let _ = sender.send(work());
        })
        .map_err(|e| format!("Cannot start the file operation: {e}"))
}

/// Run slow file work on its own thread. `finish_project_operation` completes it.
fn run_in_background(
    world: &mut World,
    operation: &'static str,
    notice: &str,
    work: impl FnOnce() -> Finished + Send + 'static,
) -> Result<(), String> {
    let (sender, receiver) = std::sync::mpsc::channel();
    let worker = file_worker(sender, work)?;
    let mut state = world.resource_mut::<ProjectState>();
    state.running = Some(Running {
        #[cfg(all(feature = "atmosphere", not(target_arch = "wasm32")))]
        sequence: None,
        operation,
        worker: Some(worker),
        task: std::sync::Mutex::new(receiver),
    });
    state.notice = Some(notice.into());
    Ok(())
}
/// Do file work other than saving and opening on its own thread. Until it is
/// finished, no other file operation begins.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn run_file_work(
    world: &mut World,
    operation: &'static str,
    notice: &str,
    work: impl FnOnce() -> Result<Apply, String> + Send + 'static,
) {
    world.init_resource::<ProjectState>();
    let work = move || Finished::Other {
        operation,
        result: work(),
    };
    match idle(world).and_then(|()| run_in_background(world, operation, notice, work)) {
        Ok(()) => send_state(world),
        Err(message) => report(world, operation, Err(message)),
    }
}
pub(crate) fn render_sequence(world: &mut World, request: &pentimento_ipc::SequenceRequest) {
    world.init_resource::<ProjectState>();
    #[cfg(all(feature = "atmosphere", not(target_arch = "wasm32")))]
    match sequence::begin(world, request) {
        Ok(()) => send_state(world),
        Err(message) => report(world, "Render", Err(message)),
    }
    #[cfg(any(not(feature = "atmosphere"), target_arch = "wasm32"))]
    {
        let _ = request;
        report(
            world,
            "Render",
            Err("Animation export needs the native path tracer".into()),
        );
    }
}

/// The frames of an animation as work for the render queue.
#[cfg(all(feature = "atmosphere", not(target_arch = "wasm32")))]
pub(crate) fn queued_sequence(
    world: &mut World,
    request: &pentimento_ipc::SequenceRequest,
) -> Result<crate::render_queue::Work, String> {
    sequence::queued(world, request)
}

pub(crate) fn cancel_sequence(world: &World) {
    #[cfg(all(feature = "atmosphere", not(target_arch = "wasm32")))]
    if let Some(sequence) = world
        .get_resource::<ProjectState>()
        .and_then(|s| s.running.as_ref())
        .and_then(|r| r.sequence.as_ref())
    {
        sequence.cancel();
    }
    #[cfg(any(not(feature = "atmosphere"), target_arch = "wasm32"))]
    let _ = world;
}

/// Complete a save or open that ran in the background.
pub fn finish_project_operation(world: &mut World) {
    use std::sync::mpsc::TryRecvError;
    // A save that came during an autosave waits for its end.
    let waiting = world
        .get_resource_mut::<ProjectState>()
        .filter(|s| s.running.is_none())
        .and_then(|mut s| s.waiting.take());
    if let Some(waiting) = waiting {
        save_when_ready(world, waiting);
        return;
    }
    let Some(running) = world
        .get_resource_mut::<ProjectState>()
        .and_then(|mut s| s.running.take())
    else {
        return;
    };
    let received = running.task.lock().unwrap().try_recv();
    match received {
        #[cfg(not(target_arch = "wasm32"))]
        Ok(Finished::Checked(Ok(found))) => {
            // Nobody asked for this copy. A message over the scene would end a brush
            // stroke that runs below it, so only the File menu mentions the copy.
            desktop::checked(world, found);
            send_state(world);
        }
        Ok(finished) => {
            // A stroke that began meanwhile ends first. Its document is replaced as a
            // whole, exactly as if the project had opened at once.
            let changes_scene = match &finished {
                Finished::Opened { project, .. } => project.is_ok(),
                #[cfg(not(target_arch = "wasm32"))]
                Finished::Other { result, .. } => result.is_ok(),
                #[cfg(not(target_arch = "wasm32"))]
                Finished::Checked(_) => false,
                Finished::Saved { .. } => false,
            };
            if changes_scene && idle(world).is_err() {
                let (sender, receiver) = std::sync::mpsc::channel();
                let _ = sender.send(finished);
                world.resource_mut::<ProjectState>().running = Some(Running {
                    #[cfg(all(feature = "atmosphere", not(target_arch = "wasm32")))]
                    sequence: None,
                    operation: running.operation,
                    worker: None,
                    task: std::sync::Mutex::new(receiver),
                });
                return;
            }
            let operation = finished.operation();
            let result = complete(world, finished);
            if result.is_ok() && world.resource::<ProjectState>().running.is_some() {
                // The operation continues in the scene. Only its final step
                // can close the dialog and issue a completion receipt.
                send_state(world);
            } else {
                report(world, operation, result);
            }
        }
        Err(TryRecvError::Empty) => {
            #[cfg(all(feature = "atmosphere", not(target_arch = "wasm32")))]
            let update = running.sequence.as_ref().and_then(|s| s.notice());
            world.resource_mut::<ProjectState>().running = Some(running);
            #[cfg(all(feature = "atmosphere", not(target_arch = "wasm32")))]
            if let Some(notice) = update {
                world.resource_mut::<ProjectState>().notice = Some(notice);
                send_state(world);
            }
        }
        Err(TryRecvError::Disconnected) => report(
            world,
            running.operation,
            Err("The file operation stopped unexpectedly.".into()),
        ),
    }
}
/// Run a save or open that went to the background to its end.
#[cfg(test)]
pub(crate) fn wait_for_project_operation(world: &mut World) {
    let unfinished = |s: &ProjectState| s.running.is_some() || s.waiting.is_some();
    while unfinished(world.resource::<ProjectState>()) {
        finish_project_operation(world);
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
}
/// Apply the outcome of file work to the editor.
fn complete(world: &mut World, finished: Finished) -> Result<(), String> {
    match finished {
        Finished::Saved {
            path,
            file,
            assigned,
            next_object_id,
            in_background,
        } => {
            let (file, revision) = file.inspect_err(|e| {
                if e.contains("outside this editor") {
                    let mut state = world.resource_mut::<ProjectState>();
                    state.blocked |= state.path.as_ref() == Some(&path);
                }
            })?;
            for (entity, id) in assigned {
                // Objects can be deleted while their project is being written.
                if let Ok(mut entity) = world.get_entity_mut(entity) {
                    entity.insert(ProjectObjectId(id));
                }
            }
            let mut s = world.resource_mut::<ProjectState>();
            s.path = Some(path);
            s.owned = Some(file);
            s.saved_revision = Some(revision);
            s.next_object_id = s.next_object_id.max(next_object_id);
            s.blocked = false;
            s.notice = Some(
                match in_background {
                    false => "Project saved losslessly. Undo history is local to this editing session.",
                    true => "Project saved as it was when you asked. Any later changes are still unsaved.",
                }
                .into(),
            );
            // No recovery copy is written during a save, so the saved file is newer.
            #[cfg(not(target_arch = "wasm32"))]
            desktop::discard_snapshot(world);
        }
        #[cfg(not(target_arch = "wasm32"))]
        Finished::Checked(outcome) => desktop::checked(world, outcome?),
        Finished::Opened {
            path,
            project,
            replacing,
        } => {
            let (prepared, file) = project?;
            if let Some(revision) = replacing
                && project_revision(world)? != revision?
            {
                return Err("The project changed while opening. Your edits are intact. Save them before reopening.".into());
            }
            let was_live = prepared.document.live_projection;
            install(world, *prepared)?;
            #[cfg(not(target_arch = "wasm32"))]
            desktop::discard_snapshot(world);
            let revision = project_revision(world).ok();
            let mut s = world.resource_mut::<ProjectState>();
            s.path = Some(path);
            s.owned = Some(file);
            s.saved_revision = revision;
            s.blocked = false;
            s.notice=Some(if was_live{"Project opened. Live projection is paused; resume it to project again. Undo history starts fresh."}else{"Project opened. Undo history starts fresh."}.into());
        }
        #[cfg(not(target_arch = "wasm32"))]
        Finished::Other { result, .. } => {
            let notice = result?(world)?;
            world.resource_mut::<ProjectState>().notice = Some(notice);
        }
    }
    Ok(())
}
pub(crate) fn send_state(world: &mut World) {
    world.init_resource::<ProjectState>();
    let active = idle(world).is_err();
    let s = world.resource::<ProjectState>();
    let message = BevyToUi::ProjectStateChanged {
        generation: s.generation.to_string(),
        path: s.path.as_ref().map(|p| p.to_string_lossy().into_owned()),
        available: true,
        active,
        blocked: s.blocked,
        notice: s.notice.clone(),
    };
    if let Some(mut out) = world.get_resource_mut::<OutboundUiMessages>() {
        out.send(message);
    }
}
pub(crate) fn dispatch(world: &mut World, command: &ProjectCommand) {
    world.init_resource::<ProjectState>();
    #[cfg(not(target_arch = "wasm32"))]
    if desktop::intercept(world, command) {
        return;
    }
    let state = world.resource::<ProjectState>();
    // An autosave begins by itself. The user does not have to know about it.
    #[cfg(not(target_arch = "wasm32"))]
    let blocks = |running: &Running| running.operation != desktop::AUTOSAVE;
    #[cfg(target_arch = "wasm32")]
    let blocks = |_: &Running| true;
    let free = !state.running.as_ref().is_some_and(blocks) && state.waiting.is_none();
    match command {
        ProjectCommand::GetState => send_state(world),
        ProjectCommand::Save { path } | ProjectCommand::SaveOver { path } if free => {
            let save = WaitingSave {
                path: path.clone(),
                replace: matches!(command, ProjectCommand::SaveOver { .. }),
                since: web_time::Instant::now(),
            };
            save_when_ready(world, save);
        }
        _ => perform(world, command),
    }
}
/// Save now, or in a later frame if commands sent before are still to be carried out.
fn save_when_ready(world: &mut World, save: WaitingSave) {
    if world.resource::<ProjectState>().running.is_some() {
        let since = web_time::Instant::now();
        world.resource_mut::<ProjectState>().waiting = Some(WaitingSave { since, ..save });
        return;
    }
    let pending = pending_document_commands(world);
    if pending && save.since.elapsed() < LONGEST_SAVE_WAIT {
        world.resource_mut::<ProjectState>().waiting = Some(save);
        return;
    }
    #[cfg(feature = "sculpting")]
    if crate::sculpt_mode::is_changing(world) {
        world.resource_mut::<ProjectState>().waiting = Some(save);
        return;
    }
    #[cfg(feature = "mesh_editing")]
    if crate::mesh_edit::delays_save(world) {
        world.resource_mut::<ProjectState>().waiting = Some(save);
        return;
    }
    let WaitingSave { path, replace, .. } = save;
    let command = match replace {
        true => ProjectCommand::SaveOver { path },
        false => ProjectCommand::Save { path },
    };
    perform(world, &command);
}
fn perform(world: &mut World, command: &ProjectCommand) {
    // Whether the operation is finished.
    let result = (|| -> Result<bool, String> {
        if cfg!(target_arch = "wasm32") && !matches!(command, ProjectCommand::New { .. }) {
            return Err("Local project file access is available in the native editor.".into());
        }
        idle(world)?;
        match command {
            ProjectCommand::New {
                expected_generation,
                confirm_discard,
            } => {
                if !confirm_discard {
                    return Err("Confirm discarding unsaved changes and all local Undo/Redo history before creating a new project.".into());
                }
                if expected_generation != &project_generation(world).to_string() {
                    return Err("The document changed while confirmation was open. Cancel and open New Project again.".into());
                }
                if pending_document_commands(world)
                    || world
                        .get_resource::<crate::FrontendScenePointerInput>()
                        .is_some_and(|i| i.has_scene_press())
                {
                    return Err("Wait for pending scene commands and pointer input to settle, then create a new project again; document unchanged.".into());
                }
                let prepared = new_document(world).prepare()?;
                install(world, prepared)?;
                #[cfg(not(target_arch = "wasm32"))]
                desktop::discard_snapshot(world);
                let revision = project_revision(world).ok();
                let mut s = world.resource_mut::<ProjectState>();
                s.path = None;
                s.owned = None;
                s.saved_revision = revision;
                s.blocked = false;
                s.notice = Some(
                    "New empty project. Save As to choose a file. Undo history starts fresh."
                        .into(),
                );
            }
            ProjectCommand::Save { path } | ProjectCommand::SaveOver { path } => {
                save_ready(world)?;
                #[cfg(feature = "mesh_painting")]
                crate::uv_layer_scene::merge_mixed_paint(world)?;
                let path = PathBuf::from(path);
                let state = world.resource::<ProjectState>();
                let expected = state.owned.filter(|_| state.path.as_ref() == Some(&path));
                let replace = matches!(command, ProjectCommand::SaveOver { .. });
                if state.blocked && expected.is_some() && !replace {
                    return Err(
                        "Reopen the externally changed project or save to a new path.".into(),
                    );
                }
                let (document, assigned) = capture(world)?;
                let generation = project_generation(world);
                let quick = document.is_quick();
                let next_object_id = document.next_object_id;
                let write = move |path: &Path| {
                    // What the user agreed to replace is what is there now.
                    let expected = match (replace, path.exists()) {
                        (false, _) => expected,
                        (true, false) => None,
                        (true, true) => {
                            let mut file = project_file::open_regular(path)?;
                            Some(FileIdentity::of(&mut file).map_err(|e| e.to_string())?)
                        }
                    };
                    let file = write_project(&document, path, expected.as_ref())?;
                    Ok((file, document.revision(generation)?))
                };
                let work = move || Finished::Saved {
                    in_background: !quick,
                    file: write(&path),
                    next_object_id,
                    path,
                    assigned,
                };
                if !quick {
                    run_in_background(world, "Save", "Saving the project.", work)?;
                    return Ok(false);
                }
                complete(world, work())?;
            }
            ProjectCommand::Open { path } => {
                let path = PathBuf::from(path);
                if !path.is_absolute() {
                    return Err("Use an absolute local project path.".into());
                }
                let quick = std::fs::metadata(&path).is_ok_and(|m| m.len() <= QUICK_BYTES);
                let generation = project_generation(world);
                let current = if quick {
                    None
                } else {
                    save_ready(world)?;
                    Some(capture(world)?.0)
                };
                let work = move || Finished::Opened {
                    // This lets go of the captured project before the other is read.
                    replacing: current.map(|document| document.revision(generation)),
                    project: read_project(&path).map(|(project, file)| (Box::new(project), file)),
                    path,
                };
                if !quick {
                    run_in_background(world, "Open", "Opening the project.", work)?;
                    return Ok(false);
                }
                complete(world, work())?;
            }
            ProjectCommand::GetState => {}
        }
        Ok(true)
    })();
    let result = match result {
        Ok(true) => Ok(()),
        Ok(false) => {
            send_state(world);
            return;
        }
        Err(message) => Err(message),
    };
    let operation = match command {
        ProjectCommand::New { .. } => "New",
        ProjectCommand::Open { .. } => "Open",
        _ => "Save",
    };
    report(world, operation, result);
}
/// Tell the user interface how an operation ended.
fn report(world: &mut World, operation: &str, result: Result<(), String>) {
    let success = result.is_ok();
    if let Err(message) = result {
        world.resource_mut::<ProjectState>().notice = Some(message.clone());
        if let Some(mut out) = world.get_resource_mut::<OutboundUiMessages>() {
            out.send(BevyToUi::Error {
                code: "project_operation_failed".into(),
                message,
            });
        }
    }
    let message = world
        .resource::<ProjectState>()
        .notice
        .clone()
        .unwrap_or_default();
    if let Some(mut out) = world.get_resource_mut::<OutboundUiMessages>() {
        out.send(BevyToUi::ProjectOperationFinished {
            operation: operation.into(),
            success,
            message,
        });
    }
    send_state(world);
}
#[cfg(test)]
#[path = "project_tests.rs"]
pub(crate) mod tests;

#[cfg(all(test, feature = "mesh_painting"))]
#[path = "project_uv_tests.rs"]
mod direct_uv_tests;
