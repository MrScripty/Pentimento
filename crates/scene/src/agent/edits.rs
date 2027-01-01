//! Detached edits. Only a complete, validated batch can enter session history.
use super::*;
pub use pentimento_ipc::PrimitiveType;

/// A world-space position uses metres, positive Y up. Sculpt inputs are
/// object-local metres. Material and light colors are sRGB in `[0, 1]`.
#[derive(schemars::JsonSchema, Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum Edit {
    Add {
        kind: PrimitiveType,
        name: String,
        position: [f32; 3],
    },
    Mesh {
        name: String,
        position: [f32; 3],
        mesh: Box<TriangleMesh>,
    },
    /// Apply a modeling tool to indices from the polygons query. Omit
    /// indices to select every element of this kind.
    Model {
        id: String,
        element: ModelElement,
        indices: Option<Vec<u32>>,
        tool: ModelTool,
    },
    /// Copy this pose or sculpt level for topology edits, keeping only primary
    /// UVs and baking vertex colors into the base texture under any paint.
    EditableCopy {
        id: String,
        name: String,
        position: [f32; 3],
        /// Texel dimensions for a new color bake. Existing paint keeps its size.
        #[serde(default)]
        size: Option<[u32; 2]>,
    },
    Duplicate {
        id: String,
        name: String,
        position: [f32; 3],
        /// Create a plain triangle copy of the displayed pose or sculpt level.
        #[serde(default)]
        triangles: bool,
    },
    Delete {
        id: String,
    },
    Rename {
        id: String,
        name: String,
    },
    Visibility {
        id: String,
        visible: bool,
    },
    Camera {
        camera: Camera,
    },
    Transform {
        id: String,
        position: [f32; 3],
        rotation_xyzw: [f32; 4],
        scale: [f32; 3],
    },
    VertexColors {
        id: String,
        #[serde(deserialize_with = "Option::deserialize")]
        #[schemars(schema_with = "schema::nullable::<Vec<[f32; 4]>>")]
        colors: Option<Vec<[f32; 4]>>,
    },
    Move {
        id: String,
        position: [f32; 3],
    },
    /// A uniform object graph. Null detaches the graph and keeps the base channels.
    Surface {
        id: String,
        #[serde(deserialize_with = "Option::deserialize")]
        #[schemars(schema_with = "schema::nullable::<MaterialGraph>")]
        graph: Option<MaterialGraph>,
    },
    Rig {
        id: String,
        #[serde(deserialize_with = "Option::deserialize")]
        #[schemars(schema_with = "schema::nullable::<crate::animation::Rig>")]
        rig: Option<crate::animation::Rig>,
    },
    Animate {
        id: String,
        edit: crate::animation::AnimationEdit,
    },
    Pose {
        id: String,
        #[serde(deserialize_with = "Option::deserialize")]
        #[schemars(schema_with = "schema::nullable::<crate::animation::Cursor>")]
        cursor: Option<crate::animation::Cursor>,
    },
    /// The complete set of base material controls in the editor.
    Finish {
        id: String,
        settings: ObjectMaterial,
    },
    MaterialDisplay {
        id: String,
        settings: MaterialDisplay,
    },
    /// Embed a map at its full resolution. Null removes this map.
    Texture {
        id: String,
        slot: TextureSlot,
        /// Override the source encoding of a base color or emission map.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        source_space: Option<pentimento_color::SourceSpace>,
        #[serde(deserialize_with = "Option::deserialize")]
        #[schemars(schema_with = "schema::nullable::<PathBuf>")]
        path: Option<PathBuf>,
        #[serde(default)]
        repeat: bool,
    },
    Material {
        id: String,
        srgb: [f32; 3],
        roughness: f32,
        metallic: f32,
    },
    /// Create a light if id is omitted, or update that light in place.
    /// Supply an absolute image path for a projector slide, including HDR or EXR.
    Light {
        id: Option<u32>,
        light: PlacedLight,
        picture: Option<PathBuf>,
    },
    DeleteLight {
        id: u32,
    },
    Surroundings {
        settings: Surroundings,
        panorama: Option<PathBuf>,
    },
    Sky {
        settings: LightingSettings,
    },
    /// Screen-space preview shading. Thickness is in metres.
    AmbientOcclusion {
        settings: AmbientOcclusionSettings,
    },
    Bounce {
        settings: BounceSettings,
    },
    RenderProfile {
        settings: RenderProfile,
    },
    View {
        settings: ViewSettings,
    },
    /// Pass null to clear the current medium.
    Medium {
        #[serde(deserialize_with = "Option::deserialize")]
        #[schemars(schema_with = "schema::nullable::<Medium>")]
        settings: Option<Medium>,
    },
    PointLight {
        position: [f32; 3],
        srgb: [f32; 3],
        lumens: f32,
    },
    /// One inflate dab on the mesh at the supplied local position and normal.
    Sculpt {
        id: String,
        center: [f32; 3],
        normal: [f32; 3],
        radius: f32,
        strength: f32,
    },
    /// A sequence of local brush strokes and whole-surface operations.
    SculptTools {
        id: String,
        edits: Vec<SculptAction>,
    },
    /// UV origin at bottom left. Radius in texels. Linear RGBA in `[0, 1]`.
    Paint {
        id: String,
        uv: [f32; 2],
        radius: f32,
        rgba: [f32; 4],
        size: u32,
    },
    /// A camera-facing plane with a transparent background. Size in texels,
    /// distance in metres from the camera (default 2).
    Canvas {
        name: String,
        size: [u32; 2],
        distance: Option<f32>,
    },
    PaintCanvas {
        id: String,
        edits: Vec<CanvasEdit>,
    },
    /// Apply the visible layers to one or more objects from the canvas eye.
    /// Every visible mesh participates in occlusion, including non-receivers.
    ProjectCanvas {
        id: String,
        receivers: Vec<CanvasReceiver>,
    },
    /// Clear saved live projection from a canvas on one object or all objects.
    /// Paint committed to editable UV layers remains.
    ClearProjection {
        id: String,
        receiver: Option<String>,
    },
    /// Preserve a usable layout, or unwrap missing and overlapping UVs.
    PreparePaint {
        id: String,
        size: [u32; 2],
    },
    /// Resample all object paint channels and the underlying color image.
    /// Size is the longest edge in texels. The aspect ratio is retained.
    ResizePaint {
        id: String,
        size: u32,
    },
    /// Change only how the paint is displayed and rendered.
    PaintedHeight {
        id: String,
        settings: PaintedHeightSettings,
    },
    /// Move the editable geometry by the visible layers' combined relief.
    BakeHeight {
        id: String,
        /// Number of subdivisions before baking. Defaults to zero.
        #[serde(default)]
        splits: u32,
        /// Retain the visible layers' height, hidden after baking.
        #[serde(default)]
        keep_height: bool,
    },
    /// A group on one object. Size is required only for a new atlas.
    Layers {
        id: String,
        size: Option<[u32; 2]>,
        edits: Vec<LayerEdit>,
    },
    Import {
        path: PathBuf,
    },
    /// Keep original positions, scale and object origins. Leave the camera in place.
    ImportAtSource {
        path: PathBuf,
    },
}

impl ProjectDocument {
    fn dab(
        &mut self,
        id: &str,
        uv: [f32; 2],
        radius: f32,
        rgba: [f32; 4],
        size: u32,
    ) -> Result<(), String> {
        if !painting::valid_extent(size, size)
            || !radius.is_finite()
            || radius <= 0.0
            || radius > size as f32 * 2.0
            || !uv.iter().chain(&rgba).all(|v| (0.0..=1.0).contains(v))
        {
            return Err("Invalid atlas size, radius, UV or color".into());
        }
        let next = self.next_mesh_id;
        let object = self.object(id)?;
        if !object.has_uv0()
            || object.canvas.is_some()
            || object.uv_layers.is_some()
            || object
                .projection
                .as_ref()
                .is_some_and(|p| !p.layers.is_empty())
        {
            return Err("Direct UV painting requires UVs and no competing paint owner".into());
        }
        let (mesh_id, fresh) = match &object.paintable {
            Some((mesh_id, StorageDocument::Uv(w, h))) if (*w, *h) == (size, size) => {
                (*mesh_id, false)
            }
            None => (next, true),
            _ => return Err("Choose the existing DirectUV atlas size and storage".into()),
        };
        painting::memory::room_for(u64::from(size).pow(2) * 32).map_err(|e| e.to_string())?;
        let mut surface = painting::MeshUvSurface::new(mesh_id, size, size, 2.min(size));
        if let Some(prior) = &object.mesh_uv {
            surface.seam_padding = prior.seam_padding;
            surface
                .atlas
                .surface_mut()
                .pixels_mut()
                .copy_from_slice(&prior.pixels);
        }
        surface
            .apply_dab(
                uv.into(),
                radius,
                rgba,
                1.,
                0.75,
                painting::BlendMode::Normal,
                0.,
                1.,
            )
            .ok_or("The dab missed the atlas")?;
        object.paintable = Some((mesh_id, StorageDocument::Uv(size, size)));
        object.mesh_uv = Some(crate::project_uv::DirectUvDocument {
            width: size,
            height: size,
            seam_padding: surface.seam_padding,
            pixels: surface.atlas.surface().pixels().to_vec().into(),
            display_bound: true,
            original_linear_color: object.material.linear_color(),
        });
        if let Some(projection) = &mut object.projection {
            projection.resolution = (size, size);
        }
        self.paint_defaults(fresh)
    }

    pub(super) fn paint_defaults(&mut self, fresh: bool) -> Result<(), String> {
        if fresh {
            self.next_mesh_id = self
                .next_mesh_id
                .checked_add(1)
                .ok_or("Mesh IDs exhausted")?;
        }
        self.mesh_brush.get_or_insert_with(|| {
            let defaults = crate::MeshPaintingResource::default();
            MeshBrushDocument {
                preset: defaults.brush_preset,
                color: defaults.brush_color,
                blend: BlendMode::Normal,
            }
        });
        Ok(())
    }

    pub(super) fn edit(
        &mut self,
        edit: Edit,
        next_light: &mut u32,
        signal: &Arc<std::sync::atomic::AtomicBool>,
    ) -> Result<(), String> {
        match edit {
            Edit::Add {
                kind,
                name,
                position,
            } => self.add_mesh(
                name,
                position,
                MeshDocument::capture(&crate::add_object::primitive(kind))?,
            )?,
            Edit::Mesh {
                name,
                position,
                mesh,
            } => self.add_mesh(name, position, (*mesh).try_into()?)?,
            Edit::Model {
                id,
                element,
                indices,
                tool,
            } => self.model(&id, element, indices, tool)?,
            Edit::EditableCopy {
                id,
                name,
                position,
                size,
            } => self.editable_copy(&id, name, position, size)?,
            Edit::Duplicate {
                id,
                name,
                position,
                triangles,
            } => self.duplicate(&id, name, position, triangles)?,
            Edit::Delete { id } => self.remove_object(&id)?,
            Edit::Rename { id, name } => {
                crate::project::validate_rename(&name)?;
                self.object(&id)?.name = Some(name);
            }
            Edit::Visibility { id, visible } => self.object(&id)?.hidden = !visible,
            Edit::Camera { camera } => self.set_camera(camera)?,
            Edit::Transform {
                id,
                position,
                rotation_xyzw,
                scale,
            } => {
                let object = self.object(&id)?;
                object.translation = position;
                object.rotation = rotation_xyzw;
                object.scale = scale;
            }
            Edit::VertexColors { id, colors } => {
                let object = self.object(&id)?;
                if object.canvas.is_some() || object.polygons.is_some() {
                    return Err("Color a triangle mesh or create a triangle copy".into());
                }
                object
                    .mesh
                    .as_mut()
                    .map(Arc::make_mut)
                    .ok_or("Create a triangle copy of the sculpt first")?
                    .set_colors(colors)?;
            }
            Edit::Move { id, position } => self.object(&id)?.translation = position,
            Edit::Rig { id, rig } => {
                let o = self.object(&id)?;
                let mesh = o.mesh.as_mut().ok_or("Rigging requires a triangle mesh")?;
                if o.canvas.is_some() || o.polygons.is_some() {
                    return Err(
                        "Rigging requires a triangle mesh without an active polygon model".into(),
                    );
                }
                // Detaching keeps the displayed pose. Replacing a rig keeps the original bind geometry.
                o.animation = match rig {
                    None => None,
                    Some(rig) => {
                        let mut animation = o
                            .animation
                            .take()
                            .map(Arc::unwrap_or_clone)
                            .unwrap_or_else(|| crate::animation::Animation {
                                rig: Default::default(),
                                cursor: None,
                                bind: mesh.positions.clone(),
                                normals: mesh.normals.clone(),
                            });
                        animation.rig = rig;
                        animation.cursor = None;
                        Arc::make_mut(mesh).pose(&animation)?;
                        Some(Arc::new(animation))
                    }
                };
            }
            Edit::Animate { id, edit } => {
                let object = self.object(&id)?;
                if object.canvas.is_some() || object.polygons.is_some() {
                    return Err("Choose a triangle mesh without an active polygon model".into());
                }
                let mesh = object
                    .mesh
                    .as_mut()
                    .ok_or("Animation requires a triangle mesh")?;
                object.animation = crate::animation::Animation::edited(
                    object.animation.as_deref(),
                    Arc::make_mut(mesh),
                    edit,
                )?
                .map(Arc::new);
            }
            Edit::Pose { id, cursor } => self.object(&id)?.pose(cursor)?,
            Edit::Canvas {
                name,
                size,
                distance,
            } => self.canvas(name, size, distance)?,
            Edit::PaintCanvas { id, edits } => self.paint_canvas(&id, edits, signal)?,
            Edit::ProjectCanvas { id, receivers } => self.project_canvas(&id, receivers, signal)?,
            Edit::ClearProjection { id, receiver } => {
                self.clear_projection(&id, receiver.as_deref())?
            }
            Edit::PreparePaint { id, size } => self.prepare_paint(&id, size)?,
            Edit::ResizePaint { id, size } => self.resize_paint(&id, size)?,
            Edit::PaintedHeight { id, settings } => {
                let object = self.object(&id)?;
                if object.canvas.is_some() || !settings.is_valid() {
                    return Err("Choose a mesh and a height amount from -10 to 10".into());
                }
                object.painted_height =
                    (settings != PaintedHeightSettings::default()).then_some(settings);
            }
            Edit::BakeHeight {
                id,
                splits,
                keep_height,
            } => self.bake_height(&id, splits, keep_height, signal)?,
            Edit::Layers { id, size, edits } => self.layer_edits(&id, size, edits, signal)?,
            Edit::Surface { id, graph } => {
                let object = self.object(&id)?;
                if object.canvas.is_some() {
                    return Err("Choose a mesh object for a surface graph".into());
                }
                if let Some(graph) = &graph {
                    let (_, look) = crate::surface_shading::OwnSurface::of(graph.clone())?;
                    object.material.apply_graph(look);
                    if let Some(uv) = &mut object.mesh_uv {
                        uv.original_linear_color = object.material.linear_color();
                    }
                }
                object.material_graph = graph;
            }
            Edit::Finish { id, settings } => {
                let object = self.object(&id)?;
                if object.canvas.is_some() {
                    return Err("Choose a mesh material to edit".into());
                }
                object
                    .material
                    .update_values(settings, object.material_graph.is_some())?;
                if let Some(uv) = &mut object.mesh_uv {
                    uv.original_linear_color = object.material.linear_color();
                }
            }
            Edit::MaterialDisplay { id, settings } => {
                let object = self.object(&id)?;
                if object.canvas.is_some() {
                    return Err("Choose a mesh material to edit".into());
                }
                object.material.set_display(settings)?;
            }
            Edit::Texture {
                id,
                slot,
                path,
                repeat,
                source_space,
            } => {
                self.edit_map(&id, slot, path.as_deref(), repeat, source_space)?;
            }
            Edit::Material {
                id,
                srgb,
                roughness,
                metallic,
            } => {
                if !srgb
                    .iter()
                    .chain([&roughness, &metallic])
                    .all(|v| (0.0..=1.0).contains(v))
                {
                    return Err("Material components must be between zero and one".into());
                }
                let o = self.object(&id)?;
                if o.canvas.is_some() || o.material_graph.is_some() {
                    return Err("Select a plain mesh material".into());
                }
                o.material.set_finish(srgb, roughness, metallic);
                if let Some(uv) = &mut o.mesh_uv {
                    uv.original_linear_color = o.material.linear_color();
                }
            }
            Edit::Light { id, light, picture } => {
                self.look.get_or_insert_with(Default::default).put_light(
                    next_light,
                    id,
                    light,
                    picture.as_deref(),
                )?;
            }
            Edit::PointLight {
                position,
                srgb,
                lumens,
            } => {
                let mut light =
                    PlacedLight::new(LightKind::Point, format!("Point {next_light}"), position);
                light.settings.color = srgb;
                light.settings.intensity = lumens;
                self.look
                    .get_or_insert_with(Default::default)
                    .put_light(next_light, None, light, None)?;
            }
            Edit::DeleteLight { id } => self
                .look
                .get_or_insert_with(Default::default)
                .remove_light(id)?,
            Edit::Surroundings { settings, panorama } => self
                .look
                .get_or_insert_with(Default::default)
                .set_surroundings(settings, panorama.as_deref())?,
            Edit::Sky { settings } => {
                validate_lighting(&settings)?;
                self.lighting = Some(settings);
            }
            Edit::AmbientOcclusion { settings } => {
                validate_ambient_occlusion(&settings)?;
                self.ambient_occlusion = Some(settings);
            }
            Edit::Bounce { settings } => self
                .look
                .get_or_insert_with(Default::default)
                .set_bounce(settings)?,
            Edit::RenderProfile { settings } => self
                .look
                .get_or_insert_with(Default::default)
                .set_profile(settings)?,
            Edit::View { settings } => self
                .look
                .get_or_insert_with(Default::default)
                .set_view(settings)?,
            Edit::Medium { settings } => self
                .look
                .get_or_insert_with(Default::default)
                .set_medium(settings)?,
            Edit::Sculpt {
                id,
                center,
                normal,
                radius,
                strength,
            } => {
                self.sculpt_tools(
                    &id,
                    vec![SculptAction::Stroke {
                        stroke: Box::new(SculptStroke {
                            brush: SculptBrush {
                                radius,
                                strength,
                                ..SculptBrush::inflate()
                            },
                            samples: vec![SculptSample {
                                position: center,
                                normal,
                                pressure: 1.,
                                timestamp_ms: 0,
                            }],
                            ..Default::default()
                        }),
                    }],
                    signal,
                )?;
            }
            Edit::SculptTools { id, edits } => self.sculpt_tools(&id, edits, signal)?,
            Edit::Paint {
                id,
                uv,
                radius,
                rgba,
                size,
            } => self.dab(&id, uv, radius, rgba, size)?,
            ref import @ (Edit::Import { ref path } | Edit::ImportAtSource { ref path }) => {
                let placement = if matches!(import, Edit::ImportAtSource { .. }) {
                    crate::ImportPlacement::Source
                } else {
                    crate::ImportPlacement::Arrange
                };
                self.import_file(path, placement)?;
            }
        }
        Ok(())
    }
}
