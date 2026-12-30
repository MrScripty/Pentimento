//! Synchronous project operations for native agents. Only the explicit
//! viewport command needs a graphics adapter. No command opens a window.
use super::output::blank_world;
use super::*;
use std::sync::Arc;
mod canvas;
pub use canvas::*;
mod projection;
pub use projection::CanvasReceiver;
mod changes;
pub use changes::{ChangedIds, Changes, Execution};
mod edits;
mod height;
pub use height::{PaintedHeightSettings, PaintedHeightView};
mod import;
mod layers;
mod layout;
pub use layers::*;
mod lighting;
mod materials;
mod model;
mod motion;
pub use lighting::*;
pub use model::*;
pub use motion::{JointSample, JointWeight, RigInfo, ShapeSample, SkinVertex};
mod objects;
mod picking;
mod picture;
pub use picking::{FaceSides, SurfaceHit, SurfaceRay};
mod sculpt;
pub use crate::project_assets::triangles::TriangleMesh;
pub use crate::project_assets::{
    MaterialAlpha,
    material_api::{Cull, MaterialDisplay, TextureInfo, TextureSlot},
};
pub use pentimento_ipc::ObjectMaterial;
pub use sculpt::*;
mod protocol;
mod schema;
mod viewport;
pub use crate::export::tracer::RenderSettings;
pub use edits::{Edit, PrimitiveType};
pub use painting::procedural::{MaterialGraph, catalog::NodeInfo};
pub use pentimento_ipc::{ClipPlayback, FrameRange, WeightBrush, WeightPreview};
pub use protocol::{Cancellation, Progress, ProgressUnit};
pub use schema::SchemaKind;

pub const API_VERSION: u32 = 1;

const PROTECTED: &str = "Use editable_copy to preserve the original and bake vertex colors before editing a mesh with vertex colors or secondary UVs.";

#[derive(schemars::JsonSchema, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    #[schemars(extend("const" = API_VERSION))]
    pub version: u32,
    pub request_id: String,
    /// Decimal session revision from an earlier response. Omit for an unconditional request.
    pub expected_revision: Option<String>,
    pub command: Command,
}

#[derive(schemars::JsonSchema, Debug, Deserialize, Serialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum Command {
    /// Discover operations, device requirements and default settings.
    Describe,
    /// JSON Schema 2020-12 for a message, including nested operations and defaults.
    Schema {
        #[serde(default)]
        subject: SchemaKind,
    },
    Inspect,
    MaterialNodes,
    /// Query a detached pose. Use a null cursor for the rest pose. Optionally
    /// include the selected clip's complete curves, without mesh or skin buffers.
    SampleAnimation {
        id: String,
        #[serde(deserialize_with = "Option::deserialize")]
        #[schemars(schema_with = "schema::nullable::<crate::animation::Cursor>")]
        cursor: Option<crate::animation::Cursor>,
        #[serde(default)]
        include_tracks: bool,
    },
    /// Measure a bind-space transfer without changing weights or history.
    PreviewWeights {
        id: String,
        brush: WeightBrush,
    },
    /// Bind and posed locations plus every contributing joint, in request order.
    SampleSkin {
        id: String,
        indices: Vec<u32>,
    },
    /// A source image below any paint. Use top-left UV0, as returned by raycast.
    SampleTexture {
        id: String,
        slot: TextureSlot,
        uv0: [f32; 2],
        /// Linear color coordinates. Omit for data maps.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        output_space: Option<pentimento_color::ColorSpace>,
    },
    /// Read the texture, independent of its appearance under scene lighting.
    SamplePaint {
        id: String,
        uv: [f32; 2],
    },
    /// Sample a single layer or the visible composite. UVs start at bottom left.
    SampleCanvas {
        id: String,
        uv: [f32; 2],
        layer: Option<u32>,
    },
    /// Incoming diffuse light for the six axis-aligned normals at this world point.
    Probe {
        position: [f32; 3],
    },
    /// Local positions, edges and ordered corners including UV seams.
    Polygons {
        id: String,
    },
    Geometry {
        id: String,
    },
    /// Nearest visible authoring triangle per world ray. Restrict to one
    /// object by ID, or leave it unset to intersect the whole scene.
    Raycast {
        id: Option<String>,
        rays: Vec<SurfaceRay>,
        #[serde(default)]
        sides: FaceSides,
        #[serde(default)]
        include_hidden: bool,
    },
    /// Welded sculpt vertices, per-vertex mask and per-corner texture coordinates.
    SculptSurface {
        id: String,
    },
    New {
        #[serde(default)]
        discard_unsaved: bool,
    },
    Open {
        path: PathBuf,
        #[serde(default)]
        discard_unsaved: bool,
    },
    Save {
        path: PathBuf,
    },
    /// Write an independent recovery copy. Preserve the saved revision and
    /// the project destination, even when updating an earlier checkpoint.
    Checkpoint {
        path: PathBuf,
    },
    /// Restore a copy as unsaved work. Saving requires a fresh destination.
    Recover {
        path: PathBuf,
        #[serde(default)]
        discard_unsaved: bool,
    },
    /// Run all edits on a detached document and publish them as one undo step.
    Edit {
        edits: Vec<Edit>,
        #[serde(default)]
        dry_run: bool,
    },
    Undo,
    Redo,
    ClearHistory,
    /// Render the saved camera and profile on the CPU.
    RenderProject {
        path: PathBuf,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        replace: Vec<PathBuf>,
    },
    /// CPU frame sequence. Path jump.png produces jump-000001.png, etc.
    /// An empty targets list animates only the patterned lights.
    RenderAnimation {
        path: PathBuf,
        targets: Vec<ClipPlayback>,
        range: FrameRange,
        profile: Option<pentimento_ipc::RenderProfile>,
        #[serde(default)]
        replace: Vec<PathBuf>,
    },
    /// Draw the saved camera with the desktop viewport renderer. Requires a
    /// graphics adapter but no window. Omitted fields use the saved settings.
    RenderViewport {
        path: PathBuf,
        width: Option<u32>,
        height: Option<u32>,
        transparent: Option<bool>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        replace: Vec<PathBuf>,
    },
    Render {
        path: PathBuf,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        replace: Vec<PathBuf>,
        #[serde(default)]
        settings: RenderSettings,
    },
    /// Export this canvas or painted object’s maps. All outputs
    /// belong to the same transaction. Approve existing paths explicitly.
    ExportImages {
        id: String,
        folder: PathBuf,
        /// Write color as a linear float EXR in these primaries. Omit for sRGB PNG.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        output_space: Option<pentimento_color::ColorSpace>,
        #[serde(default)]
        replace: Vec<PathBuf>,
    },
    /// Write specific mesh objects in request order, including hidden ones.
    /// Omit IDs to include all visible meshes. Own geometry omits displacement.
    ExportObjects {
        path: PathBuf,
        #[serde(default)]
        ids: Option<Vec<String>>,
        #[serde(default)]
        own_geometry: bool,
        #[serde(default)]
        replace: Vec<PathBuf>,
    },
    Export {
        path: PathBuf,
        #[serde(default)]
        replace: Vec<PathBuf>,
    },
}

#[derive(schemars::JsonSchema, Debug, Serialize)]
pub struct Object {
    pub id: String,
    pub name: Option<String>,
    pub position: [f32; 3],
    pub rotation_xyzw: [f32; 4],
    pub scale: [f32; 3],
    pub hidden: bool,
    pub modeled: bool,
    pub sculpted: bool,
    pub sculpt: Option<SculptInfo>,
    pub has_uv0: bool,
    pub has_uv1: bool,
    pub has_vertex_colors: bool,
    pub paint_size: Option<[u32; 2]>,
    pub painted_height: PaintedHeightSettings,
    pub linear_rgba: [f32; 4],
    pub material: ObjectMaterial,
    pub material_display: MaterialDisplay,
    pub textures: Vec<TextureInfo>,
    pub material_graph: Option<MaterialGraph>,
    pub layers: Option<Layers>,
    pub canvas: Option<CanvasInfo>,
    pub rig: Option<RigInfo>,
    pub clips: Vec<String>,
    pub cursor: Option<crate::animation::Cursor>,
}

#[derive(schemars::JsonSchema, Debug, Serialize)]
pub struct Inspection {
    pub objects: Vec<Object>,
    pub lights: usize,
    pub lighting: Lighting,
    pub sky: LightingSettings,
    pub render: RenderProfile,
    pub ambient_occlusion: AmbientOcclusionSettings,
    pub bounce: BounceSettings,
    pub camera: Option<Camera>,
}

#[derive(schemars::JsonSchema, Debug, Serialize, Deserialize, Clone)]
#[serde(deny_unknown_fields)]
pub struct Camera {
    pub target: [f32; 3],
    pub distance: f32,
    /// Orbit angles in radians.
    pub yaw: f32,
    pub pitch: f32,
}

impl ProjectDocument {
    fn inspect(&self) -> Inspection {
        let lighting = self
            .look
            .as_ref()
            .map(LookDocument::lighting)
            .unwrap_or_default();
        Inspection {
            objects: self
                .objects
                .iter()
                .map(|o| Object {
                    id: o.id.to_string(),
                    name: o.name.clone(),
                    position: o.translation,
                    rotation_xyzw: o.rotation,
                    scale: o.scale,
                    hidden: o.hidden,
                    has_uv0: o.has_coordinates(),
                    has_uv1: o.mesh.as_ref().is_some_and(|m| m.has_uv1()),
                    has_vertex_colors: o.mesh.as_ref().is_some_and(|m| m.has_colors()),
                    material_graph: o.material_graph.clone(),
                    canvas: o
                        .canvas
                        .as_ref()
                        .map(|canvas| canvas.describe(self.active_canvas)),
                    layers: o.uv_layers.as_deref().map(Layers::from),
                    rig: o.animation.as_ref().map(|a| RigInfo {
                        joints: a.rig.bones.len(),
                        shapes: a.rig.shapes.len(),
                    }),
                    clips: o
                        .animation
                        .iter()
                        .flat_map(|a| a.rig.clips.iter().map(|c| c.name.clone()))
                        .collect(),
                    cursor: o.animation.as_ref().and_then(|a| a.cursor.clone()),
                    modeled: o.polygons.is_some(),
                    sculpted: o.surface.is_some(),
                    sculpt: o.surface.as_ref().map(|s| SculptInfo::from(&s.0)),
                    paint_size: match o.paintable {
                        Some((_, StorageDocument::Uv(w, h))) => Some([w, h]),
                        _ => None,
                    },
                    linear_rgba: o.material.linear_color(),
                    material: o.material.values(),
                    material_display: o.material.display(),
                    textures: o.material.maps(&self.textures),
                    painted_height: o.painted_height.unwrap_or_default(),
                })
                .collect(),
            lights: lighting.sources.len(),
            sky: self.lighting.clone().unwrap_or_default(),
            ambient_occlusion: self.ambient_occlusion.clone().unwrap_or_default(),
            bounce: self
                .look
                .as_ref()
                .map(LookDocument::bounce)
                .unwrap_or_default(),
            render: self
                .look
                .as_ref()
                .map(LookDocument::profile)
                .unwrap_or_default(),
            lighting,
            camera: self.view.as_ref().map(|v| Camera {
                target: v.target,
                distance: v.distance,
                yaw: v.yaw,
                pitch: v.pitch,
            }),
        }
    }

    fn world(&self) -> Result<World, String> {
        let mut world = blank_world();
        install(&mut world, self.clone().prepare()?)?;
        Ok(world)
    }
}

#[derive(schemars::JsonSchema, Debug, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Outcome {
    Capabilities {
        commands: &'static [&'static str],
        edits: &'static [&'static str],
        animation_edits: &'static [&'static str],
        model_operations: &'static [&'static str],
        model_actions: &'static [&'static str],
        layer_edits: &'static [&'static str],
        canvas_edits: &'static [&'static str],
        stroke_defaults: UvStroke,
        surface_stroke_defaults: Box<SurfaceStroke>,
        sculpt_actions: &'static [&'static str],
        sculpt_brushes: Vec<SculptBrush>,
        project_version: u32,
        requires_display: bool,
        requires_gpu: bool,
        gpu_commands: &'static [&'static str],
        cancellable: &'static [&'static str],
        render_defaults: RenderSettings,
        light_defaults: Vec<LightSettings>,
        coordinates: &'static str,
    },
    Schema {
        subject: SchemaKind,
        schema: serde_json::Value,
    },
    MaterialNodes {
        masks: &'static [painting::procedural::catalog::MaskInfo],
        mask_shape: &'static [painting::procedural::catalog::Setting],
        nodes: &'static [NodeInfo],
    },
    WeightPreview {
        id: String,
        #[serde(flatten)]
        preview: WeightPreview,
    },
    SkinSample {
        id: String,
        vertices: Vec<SkinVertex>,
    },
    AnimationSample {
        id: String,
        cursor: Option<crate::animation::Cursor>,
        joints: Vec<JointSample>,
        shapes: Vec<ShapeSample>,
        #[serde(skip_serializing_if = "Option::is_none")]
        tracks: Option<Vec<crate::animation::Track>>,
    },
    Polygons {
        #[serde(flatten)]
        mesh: Box<PolygonMesh>,
    },
    Geometry {
        #[serde(flatten)]
        mesh: Box<TriangleMesh>,
        bind: Option<Vec<[f32; 3]>>,
        rig: Option<crate::animation::Rig>,
    },
    SculptSurface {
        #[serde(flatten)]
        surface: Box<SculptData>,
    },
    RayHits {
        /// Entries are in request order, with null for each miss.
        hits: Vec<Option<SurfaceHit>>,
    },
    Probe {
        radiance: [[f32; 3]; 6],
        inside: bool,
    },
    /// Bilinear straight linear RGBA or normalized map data, before tinting.
    TextureSample {
        rgba: [f32; 4],
    },
    /// Top-left texel and premultiplied linear color, as in paint_sample.
    CanvasPixel {
        texel: [u32; 2],
        rgba: [f32; 4],
    },
    /// RGBA is premultiplied linear color. Each material pair is a premultiplied
    /// value and its independent coverage. Height is in object-local metres.
    PaintSample {
        texel: [u32; 2],
        rgba: [f32; 4],
        roughness: [f32; 2],
        metallic: [f32; 2],
        height: f32,
        transmission: f32,
        coat: f32,
        emission: f32,
        sheen: f32,
        active_rgba: [f32; 4],
        mask: Option<f32>,
    },
    Scene(Inspection),
    Planned(Inspection),
    Written {
        path: PathBuf,
        /// Every published file, including OBJ companion materials and images.
        files: Vec<PathBuf>,
    },
}

#[derive(schemars::JsonSchema, Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Code {
    InvalidRequest,
    UnsupportedVersion,
    StaleRevision,
    UnsavedChanges,
    RejectedEdit,
    Cancelled,
    EmptyHistory,
    FileError,
    RendererUnavailable,
}

/// The safest next action after a definitive failure. A lost reply is different:
/// inspect the current revision and destinations before repeating the operation.
#[derive(schemars::JsonSchema, Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Recovery {
    /// Fetch the request schema and correct the malformed message.
    CorrectRequest,
    UseSupportedVersion,
    InspectAndReplan,
    SaveBeforeReplacing,
    ReviseBatch,
    /// An acknowledged cancellation left both the document and output unchanged.
    RetryAtRevision,
    InspectHistory,
    /// Review all conflicts before granting any replacement rights.
    ReviewDestinations,
    /// Check free space, permissions and the actual files before retrying.
    CheckFiles,
    /// Use render_project for a CPU picture or try a suitable adapter.
    UseCpuRenderer,
}

#[derive(schemars::JsonSchema, Debug, Serialize)]
pub struct Failure {
    pub code: Code,
    pub recovery: Recovery,
    pub message: String,
    pub edit_index: Option<usize>,
    /// The complete set of existing output paths when an export needs consent.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub conflicts: Vec<PathBuf>,
}

impl Failure {
    fn publication(failure: crate::export::PublicationError) -> Self {
        let mut error = Self::file(failure.message);
        if !failure.conflicts.is_empty() {
            error.recovery = Recovery::ReviewDestinations;
            error.conflicts = failure.conflicts;
        }
        error
    }

    pub fn new(code: Code, message: impl Into<String>) -> Self {
        let recovery = match code {
            Code::InvalidRequest => Recovery::CorrectRequest,
            Code::UnsupportedVersion => Recovery::UseSupportedVersion,
            Code::StaleRevision => Recovery::InspectAndReplan,
            Code::UnsavedChanges => Recovery::SaveBeforeReplacing,
            Code::RejectedEdit => Recovery::ReviseBatch,
            Code::Cancelled => Recovery::RetryAtRevision,
            Code::EmptyHistory => Recovery::InspectHistory,
            Code::FileError => Recovery::CheckFiles,
            Code::RendererUnavailable => Recovery::UseCpuRenderer,
        };
        Self {
            code,
            recovery,
            message: message.into(),
            edit_index: None,
            conflicts: vec![],
        }
    }
    fn file(message: String) -> Self {
        Self::new(Code::FileError, message)
    }
}

impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}
impl std::error::Error for Failure {}

#[derive(schemars::JsonSchema, Debug, Serialize)]
pub struct Response {
    #[schemars(extend("const" = API_VERSION))]
    pub version: u32,
    pub request_id: String,
    pub revision: String,
    pub unsaved: bool,
    pub can_undo: bool,
    pub can_redo: bool,
    /// Present only for a completed mutation or a successful dry run.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub changes: Option<Changes>,
    pub result: Result<Outcome, Failure>,
}

pub struct Session {
    current: Arc<ProjectDocument>,
    saved: Option<Arc<ProjectDocument>>,
    owned: Option<(PathBuf, FileIdentity)>,
    checkpoint: Option<(PathBuf, FileIdentity)>,
    revision: u64,
    // Undo followed by a new branch must never reassign a previously seen ID.
    next_object_id: u64,
    next_light_id: u32,
    undo: Vec<Arc<ProjectDocument>>,
    redo: Vec<Arc<ProjectDocument>>,
}

impl Default for Session {
    fn default() -> Self {
        let current = Arc::new(new_document(&mut blank_world()));
        Self {
            saved: Some(current.clone()),
            current,
            owned: None,
            checkpoint: None,
            revision: 0,
            next_object_id: 1,
            next_light_id: 1,
            undo: vec![],
            redo: vec![],
        }
    }
}

impl Session {
    pub fn revision(&self) -> String {
        self.revision.to_string()
    }
    pub fn unsaved(&self) -> bool {
        self.saved
            .as_ref()
            .is_none_or(|saved| !Arc::ptr_eq(&self.current, saved))
    }
    pub fn inspect(&self) -> Inspection {
        self.current.inspect()
    }

    /// Report completed and total edit counts. Returning false before commit
    /// cancels the entire group. File publication is indivisible to the caller.
    pub fn execute(
        &mut self,
        expected: Option<&str>,
        command: Command,
        progress: impl FnMut(usize, usize) -> bool,
    ) -> Result<Outcome, Failure> {
        self.execute_report(expected, command, progress)
            .map(|r| r.outcome)
    }

    /// Return the result and the IDs to refresh. For a planned edit no
    /// changes are published and the expected revision remains valid.
    pub fn execute_report(
        &mut self,
        expected: Option<&str>,
        command: Command,
        progress: impl FnMut(usize, usize) -> bool,
    ) -> Result<Execution, Failure> {
        let mut changes = None;
        let outcome = self.run(expected, command, progress, &mut changes)?;
        Ok(Execution { outcome, changes })
    }

    fn run(
        &mut self,
        expected: Option<&str>,
        command: Command,
        mut progress: impl FnMut(usize, usize) -> bool,
        changes: &mut Option<Changes>,
    ) -> Result<Outcome, Failure> {
        if expected.is_some_and(|r| r != self.revision()) {
            return Err(Failure::new(
                Code::StaleRevision,
                "Inspect the current revision and replan the operation",
            ));
        }
        let replaced = matches!(
            &command,
            Command::New { .. } | Command::Open { .. } | Command::Recover { .. }
        );
        let before = self.current.clone();
        match command {
            Command::Schema { subject } => {
                return Ok(Outcome::Schema {
                    subject,
                    schema: subject.document(),
                });
            }
            Command::Describe => {
                return Ok(Outcome::Capabilities {
                    commands: &[
                        "describe",
                        "schema",
                        "inspect",
                        "material_nodes",
                        "sample_animation",
                        "sample_skin",
                        "preview_weights",
                        "sample_texture",
                        "sample_paint",
                        "sample_canvas",
                        "geometry",
                        "raycast",
                        "polygons",
                        "sculpt_surface",
                        "probe",
                        "new",
                        "open",
                        "save",
                        "checkpoint",
                        "recover",
                        "edit",
                        "undo",
                        "redo",
                        "clear_history",
                        "export",
                        "export_objects",
                        "export_images",
                        "render",
                        "render_project",
                        "render_animation",
                        "render_viewport",
                    ],
                    edits: &[
                        "add",
                        "mesh",
                        "model",
                        "move",
                        "transform",
                        "rename",
                        "visibility",
                        "duplicate",
                        "editable_copy",
                        "delete",
                        "vertex_colors",
                        "camera",
                        "material",
                        "finish",
                        "material_display",
                        "texture",
                        "surface",
                        "rig",
                        "animate",
                        "pose",
                        "point_light",
                        "light",
                        "delete_light",
                        "surroundings",
                        "view",
                        "sky",
                        "render_profile",
                        "ambient_occlusion",
                        "bounce",
                        "medium",
                        "paint",
                        "layers",
                        "resize_paint",
                        "prepare_paint",
                        "painted_height",
                        "bake_height",
                        "canvas",
                        "paint_canvas",
                        "project_canvas",
                        "clear_projection",
                        "sculpt",
                        "sculpt_tools",
                        "import",
                        "import_at_source",
                    ],
                    animation_edits: &[
                        "joint",
                        "transfer_weights",
                        "shape",
                        "key",
                        "set_interpolation",
                        "set_tangents",
                        "smooth_curve",
                        "delete_key",
                        "move_key",
                        "copy_key",
                        "retime_clip",
                        "copy_clip",
                        "rename_clip",
                        "remove_clip",
                        "freeze",
                    ],
                    model_operations: &[
                        "Move",
                        "Rotate",
                        "Scale",
                        "Extrude",
                        "ExtrudeEdges",
                        "Inset",
                        "Bevel",
                        "LoopCut",
                        "Subdivide",
                        "MergeByDistance",
                        "Bridge",
                    ],
                    model_actions: &[
                        "MergeAtCenter",
                        "MergeAtFirst",
                        "MergeAtLast",
                        "Collapse",
                        "DeleteVertices",
                        "DeleteEdges",
                        "DeleteFaces",
                        "DissolveVertices",
                        "DissolveEdges",
                        "DissolveFaces",
                        "Connect",
                        "Fill",
                        "FlipNormals",
                        "FaceOutside",
                        "ShadeSmooth",
                        "ShadeFlat",
                        "MarkHard",
                        "ClearHard",
                    ],
                    layer_edits: &[
                        "create",
                        "select",
                        "duplicate",
                        "rename",
                        "delete",
                        "reorder",
                        "visibility",
                        "lock",
                        "alpha_lock",
                        "opacity",
                        "blend",
                        "add_mask",
                        "set_mask",
                        "remove_mask",
                        "mask_enabled",
                        "target",
                        "recipe",
                        "bake",
                        "merge_down",
                        "stroke",
                        "surface_stroke",
                        "fill",
                        "gradient",
                        "mask_surface",
                        "height",
                        "filter",
                        "clear",
                    ],
                    canvas_edits: &[
                        "create",
                        "select",
                        "rename",
                        "duplicate",
                        "delete",
                        "reorder",
                        "visibility",
                        "lock",
                        "alpha_lock",
                        "opacity",
                        "blend",
                        "merge_down",
                        "stroke",
                        "fill",
                        "gradient",
                        "filter",
                    ],
                    stroke_defaults: UvStroke::default(),
                    surface_stroke_defaults: Box::default(),
                    sculpt_actions: &[
                        "stroke",
                        "mask",
                        "filter",
                        "level",
                        "subdivide",
                        "symmetrize",
                        "remesh",
                        "reduce",
                        "quadrangulate",
                    ],
                    sculpt_brushes: SculptTool::ALL.into_iter().map(SculptBrush::of).collect(),
                    project_version: VERSION,
                    requires_display: false,
                    requires_gpu: false,
                    gpu_commands: &["render_viewport"],
                    cancellable: &[
                        "edit",
                        "render",
                        "render_project",
                        "render_animation",
                        "render_viewport",
                        "raycast",
                    ],
                    render_defaults: RenderSettings::default(),
                    light_defaults: [
                        LightKind::Point,
                        LightKind::Spot,
                        LightKind::Directional,
                        LightKind::Area,
                    ]
                    .map(LightSettings::new)
                    .into(),
                    coordinates: "Right-handed metres, +Y up, XYZW rotations, bottom-left paint UVs",
                });
            }
            Command::SampleCanvas { id, uv, layer } => {
                return self
                    .current
                    .sample_canvas(&id, uv, layer)
                    .map_err(|e| Failure::new(Code::InvalidRequest, e));
            }
            Command::PreviewWeights { id, brush } => {
                let invalid = |message| Failure::new(Code::InvalidRequest, message);
                let object = &self.current.objects[self.current.index_of(&id).map_err(invalid)?];
                let animation = object
                    .animation
                    .as_ref()
                    .ok_or_else(|| invalid("Choose an object with joints".into()))?;
                return Ok(Outcome::WeightPreview {
                    id,
                    preview: animation.weight_preview(brush).map_err(invalid)?,
                });
            }
            Command::SampleSkin { id, indices } => {
                return self
                    .current
                    .sample_skin(id, indices)
                    .map_err(|message| Failure::new(Code::InvalidRequest, message));
            }
            Command::SampleAnimation {
                id,
                cursor,
                include_tracks,
            } => {
                return self
                    .current
                    .sample_animation(id, cursor, include_tracks)
                    .map_err(|message| Failure::new(Code::InvalidRequest, message));
            }
            Command::SampleTexture {
                id,
                slot,
                uv0,
                output_space,
            } => {
                let invalid = |message| Failure::new(Code::InvalidRequest, message);
                let object = &self.current.objects[self.current.index_of(&id).map_err(invalid)?];
                let mut rgba = object
                    .material
                    .sample(&self.current.textures, slot, uv0)
                    .map_err(invalid)?;
                if let Some(space) = output_space {
                    if !slot.is_color() {
                        return Err(invalid("Data maps have no output color space".into()));
                    }
                    let rgb = space.from_rec709() * bevy::math::Vec3::from_slice(&rgba);
                    rgba[..3].copy_from_slice(&rgb.to_array());
                }
                return Ok(Outcome::TextureSample { rgba });
            }
            Command::SamplePaint { id, uv } => {
                return self
                    .current
                    .sample_paint(&id, uv)
                    .map_err(|e| Failure::new(Code::InvalidRequest, e));
            }
            Command::SculptSurface { id } => {
                return self
                    .current
                    .sculpt_surface(&id)
                    .map_err(|message| Failure::new(Code::InvalidRequest, message));
            }
            Command::Polygons { id } => {
                return self
                    .current
                    .polygons(&id)
                    .map_err(|message| Failure::new(Code::InvalidRequest, message));
            }
            Command::Raycast {
                id,
                rays,
                sides,
                include_hidden,
            } => {
                return self
                    .current
                    .raycast(id.as_deref(), rays, sides, include_hidden, progress);
            }
            Command::Geometry { id } => {
                return self
                    .current
                    .geometry(&id)
                    .map_err(|message| Failure::new(Code::InvalidRequest, message));
            }
            Command::Probe { position } => {
                let mut world = self.current.output_world().map_err(Failure::file)?;
                let (radiance, inside) =
                    crate::export::tracer::probe(&mut world, position).map_err(Failure::file)?;
                return Ok(Outcome::Probe { radiance, inside });
            }
            Command::MaterialNodes => {
                return Ok(Outcome::MaterialNodes {
                    nodes: painting::procedural::catalog::NODES,
                    masks: painting::procedural::catalog::MASKS,
                    mask_shape: painting::procedural::catalog::MASK_SHAPE,
                });
            }
            Command::Inspect => return Ok(Outcome::Scene(self.inspect())),
            Command::New { discard_unsaved } => {
                self.check_discard(discard_unsaved)?;
                self.replace(new_document(&mut blank_world()), None);
            }
            Command::Open {
                path,
                discard_unsaved,
            } => {
                let (document, file) = self.load(&path, discard_unsaved)?;
                self.replace(document, Some((path, file)));
            }
            Command::Recover {
                path,
                discard_unsaved,
            } => {
                let (document, _) = self.load(&path, discard_unsaved)?;
                self.replace(document, None);
                self.saved = None;
            }
            Command::Checkpoint { path } => {
                return self.current.publish(path, &mut self.checkpoint);
            }
            Command::Save { path } => {
                let written = self.current.publish(path, &mut self.owned)?;
                self.saved = Some(self.current.clone());
                return Ok(written);
            }
            Command::Edit { edits, dry_run } => {
                let count = edits.len();
                if count == 0 {
                    return Err(Failure::new(
                        Code::InvalidRequest,
                        "Supply at least one edit",
                    ));
                }
                let cancelled =
                    || Failure::new(Code::Cancelled, "Batch cancelled without applying changes");
                if !progress(0, count) {
                    return Err(cancelled());
                }
                let mut doc = (*self.current).clone();
                doc.next_object_id = doc.next_object_id.max(self.next_object_id);
                let mut next_light = self.next_light_id;
                for (i, edit) in edits.into_iter().enumerate() {
                    protocol::apply_edit(&mut doc, edit, &mut next_light, || progress(i, count))
                        .map_err(|failure| Failure {
                            edit_index: Some(i),
                            ..failure
                        })?;
                    if !progress(i + 1, count) {
                        return Err(cancelled());
                    }
                }
                let moved = MaterialDocument::retain_textures(
                    doc.objects.iter().map(|o| &o.material),
                    &mut doc.textures,
                )
                .map_err(|e| Failure::new(Code::RejectedEdit, e))?;
                for (i, material) in moved {
                    Arc::make_mut(&mut doc.objects[i]).material = material;
                }
                doc.version = storage_version(&doc.objects);
                doc.validate_after(Some(&before))
                    .and_then(|()| doc.check_paint())
                    .map_err(|e| Failure::new(Code::RejectedEdit, e))?;
                if dry_run {
                    *changes = Some(Changes::between(&before, &doc));
                    return Ok(Outcome::Planned(doc.inspect()));
                }
                self.next_object_id = doc.next_object_id;
                self.next_light_id = next_light;
                self.undo
                    .push(std::mem::replace(&mut self.current, Arc::new(doc)));
                self.redo.clear();
            }
            Command::Undo => {
                let prior = self
                    .undo
                    .pop()
                    .ok_or_else(|| Failure::new(Code::EmptyHistory, "Nothing to undo"))?;
                self.redo.push(std::mem::replace(&mut self.current, prior));
            }
            Command::Redo => {
                let next = self
                    .redo
                    .pop()
                    .ok_or_else(|| Failure::new(Code::EmptyHistory, "Nothing to redo"))?;
                self.undo.push(std::mem::replace(&mut self.current, next));
            }
            Command::ClearHistory => {
                self.undo.clear();
                self.redo.clear();
            }
            Command::RenderViewport {
                path,
                width,
                height,
                transparent,
                replace,
            } => {
                return picture::save(path, replace, |path, _| {
                    viewport::draw(&self.current, path, width, height, transparent, progress)
                });
            }
            Command::RenderAnimation {
                path,
                targets,
                range,
                profile,
                replace,
            } => {
                let invalid = |e| Failure::new(Code::InvalidRequest, e);
                let targets = targets
                    .into_iter()
                    .map(|target| {
                        self.current
                            .index_of(&target.id)
                            .map(|index| (index, target.clip))
                    })
                    .collect::<Result<_, _>>()
                    .map_err(invalid)?;
                let sequence =
                    sequence::Sequence::new((*self.current).clone(), targets, path, range, profile)
                        .map_err(invalid)?;
                let approved: HashSet<_> = replace.into_iter().collect();
                let policy = crate::ExportConfirmation::new(move |paths| {
                    paths.iter().all(|p| approved.contains(p))
                });
                let files = sequence
                    .render(Some(&policy), progress)
                    .map_err(Failure::publication)?
                    .ok_or_else(|| {
                        Failure::new(Code::Cancelled, "Animation cancelled. No frames published")
                    })?;
                return Ok(Outcome::Written {
                    path: files[0].clone(),
                    files,
                });
            }
            Command::Render {
                path,
                replace,
                settings,
            } => {
                return picture::trace(&self.current, path, replace, Some(settings), progress);
            }
            Command::RenderProject { path, replace } => {
                return picture::trace(&self.current, path, replace, None, progress);
            }
            Command::ExportImages {
                id,
                folder,
                output_space,
                replace,
            } => {
                if !folder.is_absolute() {
                    return Err(Failure::new(
                        Code::InvalidRequest,
                        "Supply an absolute image directory",
                    ));
                }
                let index = self
                    .current
                    .index_of(&id)
                    .map_err(|e| Failure::new(Code::InvalidRequest, e))?;
                let key = self.current.objects[index].id;
                let mut world = self.current.output_world().map_err(Failure::file)?;
                let entity = world
                    .query::<(Entity, &ProjectObjectId)>()
                    .iter(&world)
                    .find_map(|(e, object)| (object.0 == key).then_some(e))
                    .ok_or_else(|| Failure::file("Paint object unavailable".into()))?;
                let files =
                    crate::paint_export::export_for(&world, entity, &folder, replace, output_space)
                        .map_err(Failure::publication)?;
                return Ok(Outcome::Written {
                    path: folder,
                    files,
                });
            }
            Command::Export { path, replace } => {
                return self.current.export_model(path, replace, None, false);
            }
            Command::ExportObjects {
                path,
                replace,
                ids,
                own_geometry,
            } => {
                return self.current.export_model(path, replace, ids, own_geometry);
            }
        }
        *changes = Some(if replaced {
            Changes {
                project_replaced: true,
                ..Changes::default()
            }
        } else {
            Changes::between(&before, &self.current)
        });
        self.revision += 1;
        Ok(Outcome::Scene(self.inspect()))
    }

    fn load(
        &self,
        path: &Path,
        discard_unsaved: bool,
    ) -> Result<(ProjectDocument, FileIdentity), Failure> {
        self.check_discard(discard_unsaved)?;
        if !path.is_absolute() {
            return Err(Failure::new(
                Code::InvalidRequest,
                "Supply an absolute project path",
            ));
        }
        let (mut document, file) = read_document(path).map_err(Failure::file)?;
        let mut world = document.world().map_err(Failure::file)?;
        if document.version < 4 {
            document = capture(&mut world).map_err(Failure::file)?.0;
        }
        Ok((document, file))
    }

    fn replace(&mut self, document: ProjectDocument, owned: Option<(PathBuf, FileIdentity)>) {
        self.next_object_id = document.next_object_id;
        self.next_light_id = document.look.as_ref().map_or(1, LookDocument::next_id);
        self.current = Arc::new(document);
        self.saved = Some(self.current.clone());
        self.owned = owned;
        self.checkpoint = None;
        self.undo.clear();
        self.redo.clear();
    }

    fn check_discard(&self, confirmed: bool) -> Result<(), Failure> {
        if self.unsaved() && !confirmed {
            return Err(Failure::new(
                Code::UnsavedChanges,
                "Save first or explicitly set discard_unsaved",
            ));
        }
        Ok(())
    }
}

impl ProjectDocument {
    fn publish(
        &self,
        path: PathBuf,
        destination: &mut Option<(PathBuf, FileIdentity)>,
    ) -> Result<Outcome, Failure> {
        let expected = destination
            .as_ref()
            .filter(|(p, _)| p == &path)
            .map(|(_, file)| file);
        let file = write_project(self, &path, expected).map_err(Failure::file)?;
        *destination = Some((path.clone(), file));
        Ok(Outcome::Written {
            files: vec![path.clone()],
            path,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shared_pixels_and_vertices_are_valid_only_until_changed() {
        let mut session = Session::default();
        let edit = |edits| Command::Edit {
            edits,
            dry_run: false,
        };
        session
            .execute(
                None,
                edit(vec![
                    Edit::Add {
                        kind: PrimitiveType::Cube,
                        name: "Panel".into(),
                        position: [0.; 3],
                    },
                    Edit::Paint {
                        id: "1".into(),
                        uv: [0.5; 2],
                        radius: 4.,
                        rgba: [1.; 4],
                        size: 16,
                    },
                ]),
                |_, _| true,
            )
            .unwrap();
        let prior = session.current.clone();
        session
            .execute(
                None,
                edit(vec![Edit::Move {
                    id: "1".into(),
                    position: [1.; 3],
                }]),
                |_, _| true,
            )
            .unwrap();
        let a = &prior.objects[0];
        let b = &session.current.objects[0];
        assert!(!Arc::ptr_eq(a, b));
        assert!(Arc::ptr_eq(
            a.mesh.as_ref().unwrap(),
            b.mesh.as_ref().unwrap()
        ));
        assert!(
            a.mesh_uv
                .as_ref()
                .unwrap()
                .pixels
                .shares(&b.mesh_uv.as_ref().unwrap().pixels)
        );

        let reject = |change: fn(&mut ObjectDocument)| {
            let mut candidate = (*session.current).clone();
            change(Arc::make_mut(&mut candidate.objects[0]));
            assert_eq!(
                candidate.validate_after(Some(&prior)).unwrap_err(),
                candidate.validate().unwrap_err()
            );
        };
        reject(|o| o.mesh_uv.as_mut().unwrap().pixels[0][0] = f32::NAN);
        reject(|o| o.mesh_uv.as_mut().unwrap().display_bound = false);
        reject(|o| o.mesh_uv.as_mut().unwrap().original_linear_color[0] = f32::NAN);
        reject(|o| o.mesh_uv.as_mut().unwrap().original_linear_color[3] = -1.);
        // Signed linear RGB can represent colors outside the display gamut.
        let mut wide = (*session.current).clone();
        Arc::make_mut(&mut wide.objects[0])
            .mesh_uv
            .as_mut()
            .unwrap()
            .original_linear_color = [-0.25, 2., 0.5, 1.];
        wide.validate_after(Some(&prior)).unwrap();
        wide.validate().unwrap();
        reject(|o| Arc::make_mut(o.mesh.as_mut().unwrap()).positions[0][1] = f32::INFINITY);
        reject(|o| o.scale = [0.; 3]);
        prior.validate().unwrap();
        session.current.validate().unwrap();
    }

    #[test]
    fn cancellation_and_protocol_errors_leave_session_ready() {
        let mut s = Session::default();
        assert_eq!(
            s.request_json("{").result.unwrap_err().code,
            Code::InvalidRequest
        );
        let add = Edit::Add {
            kind: PrimitiveType::Cube,
            name: "One".into(),
            position: [0.; 3],
        };
        let edit = Command::Edit {
            edits: vec![add.clone(), add.clone()],
            dry_run: false,
        };
        let mut progress = vec![];
        let result = s.execute(None, edit, |n, total| {
            progress.push((n, total));
            n == 0
        });
        assert_eq!(result.unwrap_err().code, Code::Cancelled);
        assert_eq!(progress, [(0, 2), (1, 2)]);
        assert!(s.inspect().objects.is_empty());
        assert_eq!(s.revision(), "0");
        let mut edits = vec![add];
        edits.extend((0..65).map(|_| Edit::PointLight {
            position: [1., 2., 3.],
            srgb: [1.; 3],
            lumens: 30.,
        }));
        s.execute(
            Some("0"),
            Command::Edit {
                edits,
                dry_run: false,
            },
            |_, _| true,
        )
        .unwrap();
        assert_eq!(s.inspect().lights, 65);
        let path =
            std::env::temp_dir().join(format!("pentimento-cancel-{}.png", std::process::id()));
        let settings = RenderSettings {
            width: 16,
            height: 16,
            samples: 1,
            ..Default::default()
        };
        let render = Command::Render {
            path: path.clone(),
            replace: vec![],
            settings,
        };
        assert_eq!(
            s.execute(None, render, |n, _| n == 0).unwrap_err().code,
            Code::Cancelled
        );
        assert!(!path.exists());
        assert_eq!(s.revision(), "1");
        s.execute(None, Command::Undo, |_, _| true).unwrap();
        assert_eq!(s.inspect().lights, 0);
        assert!(!s.unsaved());
    }
}
