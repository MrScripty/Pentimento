//! Version 1 of the local rendering protocol. A session owns one prepared
//! scene. Commands execute serially. A successful load or clear replaces the
//! scene. set_materials replaces its MaterialX overrides atomically. Render jobs
//! are independent and never inherit settings from the previous shot.
//! A successful lightmap capture retains one raw frame for relight commands.
//! Successful scene or material changes discard that frame.
//!
//! Send a UTF-8 JSON object per line, starting with
//! `{"version":1,"request_id":"hello","command":{"op":"describe"}}`.
//! Every reply carries version, request_id and exactly one of result or error.
//! An invalid envelope, encoding or frame has a null request_id. No paths
//! are accepted. PNG or EXR bytes are returned as standard padded base64.
//! The stats format returns per-channel statistics without encoding a file.
//! Chunked exports retain one EXR or RGBA32F frame for bounded reads until release.
use crate::{ColorSpace, Job, Lights, MaterialImage, MaterialX, OutputFormat, Renderer, Scene};
use base64::prelude::{BASE64_STANDARD, Engine as _};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json, value::RawValue};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    sync::Arc,
};

mod atlas;
mod display;
mod lightmap;
mod limits;
mod progressive;
mod transport;
mod upload;

/// Unsupported versions are rejected before command decoding.
pub const API_VERSION: u64 = 1;
/// Payload limit before the line terminator. Oversized frames are drained.
pub const MAX_REQUEST_BYTES: usize = 16 * 1024 * 1024;
const MAX_ID_BYTES: usize = 128;
const MAX_IMAGE_BYTES: usize = 96 * 1024 * 1024;
const MAX_EDGE: u32 = 8192;
const MAX_PIXELS: u64 = 8 * 1024 * 1024;
const MAX_PASS_PIXELS: u64 = 1024 * 1024;
const MAX_SAMPLES: u32 = 4096;
const MAX_BOUNCES: u32 = 64;
const MAX_PATHS: u64 = 1 << 28;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request<'a> {
    version: u64,
    request_id: String,
    #[serde(borrow)]
    command: &'a RawValue,
}

#[derive(Deserialize)]
struct Header {
    op: String,
}

// Resolve the operation before decoding the full payload. Deserializing
// directly into typed arrays avoids buffering every mesh index as a Value.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Empty {
    #[serde(rename = "op")]
    _op: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Load {
    #[serde(rename = "op")]
    _op: String,
    scene: Scene,
    #[serde(default)]
    lights: Lights,
    #[serde(default)]
    materialx_lights: Vec<LightBinding>,
    #[serde(default)]
    working_space: ColorSpace,
    #[serde(default)]
    materials: Vec<Binding>,
    #[serde(default)]
    images: Vec<Image>,
    #[serde(default)]
    buffers: Vec<upload::Binding>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LightBinding {
    xml: String,
    name: Option<String>,
    #[serde(default)]
    properties: HashMap<String, crate::GeometryProperty>,
    shadows: Option<bool>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Image {
    key: String,
    texture: usize,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Binding {
    object: u64,
    xml: String,
    #[serde(default)]
    properties: HashMap<String, crate::GeometryProperty>,
    name: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SetMaterials {
    #[serde(rename = "op")]
    _op: String,
    materials: Vec<Binding>,
}

#[derive(Default, Deserialize, Serialize, Clone, Copy)]
#[serde(rename_all = "snake_case")]
enum Format {
    #[default]
    Png,
    Exr,
    Stats,
    Preview,
    Rgba32f,
    ExrChunks,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Render<F = Format> {
    #[serde(rename = "op")]
    _op: String,
    job: Option<Job>,
    size: Option<[u32; 2]>,
    samples: Option<u32>,
    seed: Option<u32>,
    #[serde(default)]
    format: F,
}

#[derive(Serialize)]
#[serde(rename_all = "snake_case")]
enum Code {
    InvalidRequest,
    UnsupportedVersion,
    UnsupportedOperation,
    LimitExceeded,
    NoScene,
    NoLightmap,
    InvalidHandle,
    InvalidScene,
    InvalidMaterial,
    RenderFailed,
    EncodeFailed,
}

#[derive(Serialize)]
struct Failure {
    code: Code,
    message: String,
}

impl Failure {
    fn new(code: Code, message: impl AsRef<str>) -> Self {
        Self {
            code,
            message: message.as_ref().chars().take(512).collect(),
        }
    }

    fn limit() -> Self {
        Self::new(
            Code::LimitExceeded,
            "Request exceeds the limits reported by describe",
        )
    }

    fn reply(&self, id: Option<&str>) -> String {
        json!({"version":API_VERSION,"request_id":id,"error":self}).to_string()
    }
}

impl From<serde_json::Error> for Failure {
    fn from(error: serde_json::Error) -> Self {
        Self::new(Code::InvalidRequest, error.to_string())
    }
}

/// Reusable local rendering context. Dropping it releases the loaded scene.
#[derive(Default)]
pub struct Session {
    renderer: Option<Renderer>,
    lightmap: Option<crate::FrameLightmap>,
    display: Option<display::Display>,
    active: Option<progressive::Active>,
    job_id: u64,
    exports: lightmap::Exports,
    atlas: atlas::Layouts,
    uploads: upload::Uploads,
    defaults: Job,
    images: HashMap<String, MaterialImage>,
}

impl Session {
    /// Resume light mixing from a host-provided archive with no scene loaded.
    pub fn from_lightmap(map: crate::FrameLightmap) -> Self {
        Self {
            lightmap: Some(map),
            ..Default::default()
        }
    }

    /// Begin with a prepared project. A successful inline load or clear
    /// discards both the original project and its default job.
    pub fn from_renderer(renderer: Renderer, defaults: Job) -> Self {
        Self {
            renderer: Some(renderer),
            lightmap: None,
            display: None,
            active: None,
            job_id: 0,
            exports: lightmap::Exports::default(),
            atlas: atlas::Layouts::default(),
            uploads: Default::default(),
            defaults,
            images: HashMap::new(),
        }
    }

    /// Supply decoded project images for subsequent set_materials commands.
    /// Image keys resolve literally. Loading or clearing a scene drops this map.
    pub fn with_images(self, images: HashMap<String, Arc<image::DynamicImage>>) -> Self {
        self.with_managed_images(
            images
                .into_iter()
                .map(|(key, image)| (key, MaterialImage::inline(image, false, false)))
                .collect(),
        )
    }

    /// Retain source and color-managed views for later shader replacements.
    pub fn with_managed_images(mut self, images: HashMap<String, MaterialImage>) -> Self {
        self.images = images;
        self
    }

    /// Borrow the entire encoded or linear output of a chunked request.
    /// The borrow ends before any further command can mutate the session.
    pub fn output_bytes(&self, handle: u64) -> Option<&[u8]> {
        self.exports.get(handle).ok()
    }

    /// Process a single request and return a complete JSON reply without LF.
    pub fn request_json(&mut self, line: &str) -> String {
        if line.len() > MAX_REQUEST_BYTES {
            return Failure::limit().reply(None);
        }
        let request = match serde_json::from_str::<Request>(line) {
            Ok(r)
                if line.trim_start().starts_with('{')
                    && !r.request_id.trim().is_empty()
                    && r.request_id.len() <= MAX_ID_BYTES
                    && !r.request_id.chars().any(char::is_control) =>
            {
                r
            }
            Ok(_) => {
                return Failure::new(Code::InvalidRequest, "Invalid envelope or request_id")
                    .reply(None);
            }
            Err(error) => return Failure::from(error).reply(None),
        };
        let id = request.request_id.as_str();
        if request.version != API_VERSION {
            return Failure::new(Code::UnsupportedVersion, "Expected protocol version 1")
                .reply(Some(id));
        }
        match self.execute(request.command.get()) {
            Ok(result) => {
                #[derive(Serialize)]
                struct Reply<'a> {
                    version: u64,
                    request_id: &'a str,
                    result: Value,
                }
                serde_json::to_string(&Reply {
                    version: API_VERSION,
                    request_id: id,
                    result,
                })
                .unwrap_or_else(|_| {
                    Failure::new(Code::EncodeFailed, "Cannot serialize reply").reply(Some(id))
                })
            }
            Err(error) => error.reply(Some(id)),
        }
    }

    fn execute(&mut self, raw: &str) -> Result<Value, Failure> {
        if !raw.starts_with('{') {
            return Err(Failure::new(
                Code::InvalidRequest,
                "Expected a command object",
            ));
        }
        let header: Header = serde_json::from_str(raw)?;
        match header.op.as_str() {
            "describe" => {
                let _: Empty = serde_json::from_str(raw)?;
                Ok(json!({
                    "loaded":self.renderer.is_some(),
                    "operations":["describe","begin_upload","upload_chunk","discard_upload","set_display","view","load","set_materials","render","render_diffuse_gpu","render_ggx_gpu","begin","advance","finish","cancel","bake","atlas","atlas_uvs","bake_atlas","lightmap","receivers","relight","archive","read_chunk","release","clear"],
                    "atlas_id":self.atlas.current(),
                    "progressive":self.active.as_ref().map(progressive::Active::info),
                    "lightmap_sources":self.lightmap.as_ref().map(crate::FrameLightmap::sources),
                    "formats":["png","exr","stats","preview","rgba32f","exr_chunks"],
                    "display":self.display.as_ref().map(display::Display::describe),
                    "view_formats":["preview","rgba32f","png"],
                    "map_formats":["exr","stats","exr_chunks"],
                    "gpu_compiled":crate::GPU_ENABLED,
                    "working_space":self.renderer.as_ref().map(Renderer::working_space),
                    "working_spaces":[ColorSpace::Rec709,ColorSpace::AcesCg],
                    "output_spaces":[ColorSpace::Rec709,ColorSpace::AcesCg,ColorSpace::Aces2065_1],
                    "default_job":self.defaults,
                    "limits":{
                        "request_bytes":MAX_REQUEST_BYTES, "id_bytes":MAX_ID_BYTES,
                        "upload_bytes":upload::MAX_BYTES,"buffers":upload::MAX_BUFFERS,
                        "image_bytes":MAX_IMAGE_BYTES, "edge":MAX_EDGE,
                        "pixels":MAX_PIXELS, "pass_pixels":MAX_PASS_PIXELS,
                        "lightmap_pixels":lightmap::MAX_PIXELS,
                        "atlas_page_faces":atlas::PAGE,
                        "display_edge":display::MAX_SIZE,
                        "chunk_bytes":limits::CHUNK_BYTES, "export_bytes":limits::EXPORT_BYTES,
                        "samples":MAX_SAMPLES, "bounces":MAX_BOUNCES, "paths":MAX_PATHS,
                        "xml_bytes":MaterialX::MAX_XML_BYTES,
                        "meshes":limits::MESHES,"materials":limits::MATERIALS,
                        "textures":limits::TEXTURES,"lights":limits::LIGHTS,
                        "bindings":limits::BINDINGS,"vertices":limits::VERTICES,
                        "triangles":limits::TRIANGLES
                    }
                }))
            }
            "set_display" => self.set_display(raw),
            "view" => self.view(raw),
            "begin_upload" => self.uploads.begin(raw),
            "upload_chunk" => self.uploads.append(raw),
            "discard_upload" => self.uploads.discard(raw),
            "load" => {
                limits::load(raw)?;
                self.load(serde_json::from_str(raw)?)
            }
            "set_materials" => {
                limits::set_materials(raw)?;
                let command: SetMaterials = serde_json::from_str(raw)?;
                let renderer = self.renderer.as_mut().ok_or_else(|| {
                    Failure::new(Code::NoScene, "Load a scene before setting materials")
                })?;
                let count = command.materials.len();
                let graphs = compile_bindings(command.materials, &self.images)?;
                let displaced = renderer.has_displacement();
                renderer
                    .set_materials(graphs)
                    .map_err(|e| Failure::new(Code::InvalidMaterial, e))?;
                if displaced || renderer.has_displacement() {
                    self.atlas.clear();
                }
                self.active = None;
                self.lightmap = None;
                self.exports.clear();
                Ok(json!({"bindings":count}))
            }
            "render" | "render_diffuse_gpu" | "render_ggx_gpu" => {
                limits::render(raw)?;
                self.render(serde_json::from_str(raw)?, &header.op)
            }
            "begin" => self.begin(raw),
            "advance" => self.step(raw),
            "finish" => self.finish(raw),
            "cancel" => self.cancel(raw),
            "bake" => self.bake(raw),
            "atlas" => self.atlas(raw),
            "atlas_uvs" => self.atlas.page(raw),
            "bake_atlas" => self.bake_atlas(raw),
            "lightmap" => self.capture(raw),
            "receivers" => self.receivers(raw),
            "relight" => self.relight(raw),
            "archive" => self.archive(raw),
            "read_chunk" => self.exports.read(raw),
            "release" => self.exports.release(raw),
            "clear" => {
                let _: Empty = serde_json::from_str(raw)?;
                self.replace_scene(None, HashMap::new());
                self.uploads.clear();
                self.display = None;
                Ok(json!({"loaded":false}))
            }
            _ => Err(Failure::new(
                Code::UnsupportedOperation,
                "Unknown command op",
            )),
        }
    }

    fn replace_scene(
        &mut self,
        renderer: Option<Renderer>,
        images: HashMap<String, MaterialImage>,
    ) {
        self.active = None;
        self.renderer = renderer;
        self.defaults = Job::default();
        self.images = images;
        self.atlas.clear();
        self.lightmap = None;
        // Keep the handle counter across loads and clears to reject stale reads.
        self.exports.clear();
    }

    fn load(&mut self, mut command: Load) -> Result<Value, Failure> {
        self.uploads.apply(&mut command.scene, &command.buffers)?;
        limits::geometry(&command.scene)?;
        let mut images = HashMap::new();
        let mut used = HashSet::new();
        for Image { key, texture } in command.images {
            if key.trim().is_empty() || images.contains_key(&key) || !used.insert(texture) {
                return Err(Failure::new(
                    Code::InvalidMaterial,
                    "Image keys must be nonempty and each key and texture index must be unique",
                ));
            }
            let t = command
                .scene
                .textures
                .get(texture)
                .ok_or_else(|| Failure::new(Code::InvalidMaterial, "Missing image texture"))?;
            let ap1 = !t.acescg.is_empty();
            let pixels = if ap1 {
                image::Rgba32FImage::from_raw(t.width, t.height, t.acescg.clone().into_flattened())
                    .map(image::DynamicImage::ImageRgba32F)
            } else {
                image::RgbaImage::from_raw(t.width, t.height, t.rgba.clone())
                    .map(image::DynamicImage::ImageRgba8)
            }
            .ok_or_else(|| Failure::new(Code::InvalidScene, "Invalid RGBA texture"))?;
            images.insert(key, MaterialImage::inline(Arc::new(pixels), t.srgb, ap1));
        }
        let materials = compile_bindings(command.materials, &images)?;
        let mut lights = command.lights;
        for (slot, input) in command.materialx_lights.into_iter().enumerate() {
            if input.xml.len() > MaterialX::MAX_XML_BYTES {
                return Err(Failure::limit());
            }
            let light = crate::MaterialXLight::with_bindings(
                &input.xml,
                input.name.as_deref(),
                &images,
                &input.properties,
            )
            .map_err(|e| {
                Failure::new(
                    Code::InvalidMaterial,
                    format!("MaterialX light {slot}: {e}"),
                )
            })?;
            lights.sources.push(crate::Light::MaterialX {
                light,
                shadows: input.shadows.unwrap_or(true),
            });
        }
        let mut renderer = Renderer::with_space(command.scene, lights, command.working_space)
            .map_err(|e| Failure::new(Code::InvalidScene, e))?;
        if !materials.is_empty() {
            renderer
                .set_materials(materials)
                .map_err(|e| Failure::new(Code::InvalidMaterial, e))?;
        }
        self.uploads.consume(&command.buffers);
        self.replace_scene(Some(renderer), images);
        Ok(json!({"loaded":true}))
    }

    fn render(&mut self, command: Render, operation: &str) -> Result<Value, Failure> {
        let use_defaults = command.job.is_none();
        let (format, mut job) = command.resolve(&self.defaults, MAX_PIXELS)?;
        if operation != "render" && use_defaults {
            job.device = crate::RenderDevice::Gpu;
        }
        if job.passes
            && !matches!(format, Format::ExrChunks)
            && u64::from(job.settings.width) * u64::from(job.settings.height) > MAX_PASS_PIXELS
        {
            return Err(Failure::limit());
        }
        self.check_format(format, job.output_space, job.passes)?;
        let renderer = self
            .renderer
            .as_mut()
            .ok_or_else(|| Failure::new(Code::NoScene, "Load a scene before rendering"))?;
        let frame = match operation {
            "render_diffuse_gpu" => renderer.render_diffuse_gpu(&job, |_, _| true),
            "render_ggx_gpu" => renderer.render_ggx_gpu(&job, |_, _| true),
            "render" => renderer.render(&job, |_, _| true),
            _ => {
                return Err(Failure::new(
                    Code::UnsupportedOperation,
                    "Unknown integrator",
                ));
            }
        }
        .map_err(|e| Failure::new(Code::RenderFailed, e))?
        .ok_or_else(|| Failure::new(Code::RenderFailed, "Render cancelled"))?;
        self.output(format, &frame)
    }

    fn check_format(&self, format: Format, space: ColorSpace, passes: bool) -> Result<(), Failure> {
        if matches!(format, Format::Preview) {
            self.display()?;
        }
        if !matches!(format, Format::Exr | Format::ExrChunks) && passes {
            return Err(Failure::new(Code::InvalidRequest, "Passes require EXR"));
        }
        if matches!(format, Format::Png) && space != ColorSpace::Rec709 {
            return Err(Failure::new(
                Code::InvalidRequest,
                "PNG requires Rec.709 output",
            ));
        }
        Ok(())
    }

    fn output(&mut self, format: Format, frame: &crate::Frame) -> Result<Value, Failure> {
        let output = match format {
            Format::Png => OutputFormat::Png,
            Format::Exr => OutputFormat::Exr,
            Format::ExrChunks => {
                return self
                    .exports
                    .store(&frame.report, frame.encode(OutputFormat::Exr));
            }
            Format::Rgba32f => return self.exports.raw(&frame.report, frame.pixels()),
            Format::Preview => {
                let display = self.display()?;
                return encoded(
                    format,
                    &frame.report,
                    frame.display_png(&display.lut, display.exposure_stops),
                );
            }
            Format::Stats => return statistics(&frame.report, frame.pixels()),
        };
        encoded(format, &frame.report, frame.encode(output))
    }
}

impl<F> Render<F> {
    fn resolve(self, defaults: &Job, max_pixels: u64) -> Result<(F, Job), Failure> {
        let mut job = self.job.unwrap_or_else(|| defaults.clone());
        let s = &mut job.settings;
        if let Some(size) = self.size {
            [s.width, s.height] = size;
        }
        if let Some(samples) = self.samples {
            s.samples = samples;
        }
        if let Some(seed) = self.seed {
            s.seed = seed;
        }
        limits::work(s.width, s.height, s.samples, s.bounces, max_pixels)?;
        Ok((self.format, job))
    }
}

fn encoded(
    format: Format,
    report: impl Serialize,
    bytes: Result<Vec<u8>, String>,
) -> Result<Value, Failure> {
    let bytes = bytes.map_err(|e| Failure::new(Code::EncodeFailed, e))?;
    if bytes.len() > MAX_IMAGE_BYTES {
        return Err(Failure::limit());
    }
    let mut result = json!({"format":format, "report":report});
    result["data_base64"] = Value::String(BASE64_STANDARD.encode(bytes));
    Ok(result)
}

fn compile_bindings(
    bindings: Vec<Binding>,
    images: &HashMap<String, MaterialImage>,
) -> Result<BTreeMap<u64, MaterialX>, Failure> {
    let mut materials = BTreeMap::new();
    for binding in bindings {
        if binding.xml.len() > MaterialX::MAX_XML_BYTES {
            return Err(Failure::limit());
        }
        if materials.contains_key(&binding.object) {
            return Err(Failure::new(
                Code::InvalidMaterial,
                "Duplicate object binding",
            ));
        }
        let graph = MaterialX::with_bindings(
            &binding.xml,
            binding.name.as_deref(),
            images,
            &binding.properties,
        )
        .map_err(|e| Failure::new(Code::InvalidMaterial, e))?;
        materials.insert(binding.object, graph);
    }
    Ok(materials)
}

fn statistics(
    report: impl Serialize,
    pixels: impl ExactSizeIterator<Item = [f32; 4]>,
) -> Result<Value, Failure> {
    let mut sum = [0.0_f64; 4];
    let mut peak = [f32::NEG_INFINITY; 3];
    let count = pixels.len() as f64;
    for rgba in pixels {
        if !rgba.into_iter().all(f32::is_finite) {
            return Err(Failure::new(Code::RenderFailed, "Non-finite film value"));
        }
        for (total, x) in sum.iter_mut().zip(rgba) {
            *total += f64::from(x);
        }
        for (max, x) in peak.iter_mut().zip(rgba) {
            *max = max.max(x);
        }
    }
    Ok(json!({
        "format":Format::Stats,
        "report":report,
        "mean_rgba":sum.map(|s|s/count),
        "peak_rgb":peak
    }))
}
