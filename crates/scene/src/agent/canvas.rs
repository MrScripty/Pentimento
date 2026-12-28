//! Camera-facing artwork. The host owns batch history and the painting crate
//! owns how brush marks, selections, filters and layer compositing work.
use super::*;
use painting::pipeline::{CanvasLayerOp, PaintingPipeline};
pub use painting::{blend::LayerBlend, pipeline::CanvasFill, pixel_filter::PixelFilter};
use std::sync::atomic::{AtomicBool, Ordering};

#[derive(schemars::JsonSchema, Debug, Serialize)]
pub struct CanvasInfo {
    pub active: bool,
    pub size: [u32; 2],
    pub width_m: f32,
    pub height_m: f32,
    /// Original point of view for projection in world metres.
    pub eye: Option<[f32; 3]>,
    pub active_layer: u32,
    pub next_layer: u32,
    /// Bottom to top.
    pub stack: Vec<CanvasLayerInfo>,
}

#[derive(schemars::JsonSchema, Debug, Serialize)]
pub struct CanvasLayerInfo {
    pub id: u32,
    pub name: String,
    pub visible: bool,
    pub opacity: f32,
    pub blend: LayerBlend,
    pub locked: bool,
    pub alpha_lock: bool,
}

impl CanvasDocument {
    pub(super) fn describe(&self, active: Option<u32>) -> CanvasInfo {
        CanvasInfo {
            active: Some(self.plane_id) == active,
            size: [self.layers.width, self.layers.height],
            width_m: self.world_width,
            height_m: self.world_height,
            eye: self.camera_position,
            active_layer: self.layers.active_layer_id,
            next_layer: self.layers.next_id,
            stack: self
                .layers
                .layers
                .iter()
                .map(|l| CanvasLayerInfo {
                    id: l.id,
                    name: l.name.clone(),
                    visible: l.visible,
                    opacity: l.opacity,
                    blend: l.blend,
                    locked: l.locked,
                    alpha_lock: l.alpha_lock,
                })
                .collect(),
        }
    }
}

/// Coordinates are bottom-left normalized UVs. Supply straight linear colors.
#[derive(schemars::JsonSchema, Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum CanvasEdit {
    Create {
        #[serde(default)]
        name: String,
    },
    Select {
        layer: u32,
    },
    Rename {
        layer: u32,
        name: String,
    },
    Duplicate {
        layer: u32,
    },
    Delete {
        layer: u32,
    },
    /// Zero is the bottom of the stack.
    Reorder {
        layer: u32,
        index: usize,
    },
    Visibility {
        layer: u32,
        visible: bool,
    },
    Lock {
        layer: u32,
        locked: bool,
    },
    AlphaLock {
        layer: u32,
        locked: bool,
    },
    Opacity {
        layer: u32,
        opacity: f32,
    },
    Blend {
        layer: u32,
        mode: LayerBlend,
    },
    MergeDown {
        layer: u32,
    },
    /// Color only. Height, metalness and roughness belong to object layers.
    Stroke {
        stroke: UvStroke,
    },
    Fill {
        uv: [f32; 2],
        rgba: [f32; 4],
        #[serde(default)]
        fill: CanvasFill,
    },
    Gradient {
        from: [f32; 2],
        to: [f32; 2],
        colors: [[f32; 4]; 2],
        #[serde(default)]
        radial: bool,
        #[serde(default)]
        fill: CanvasFill,
    },
    Filter {
        filter: PixelFilter,
    },
}

fn unit(value: f32) -> bool {
    (0.0..=1.).contains(&value)
}

pub(super) fn texel(uv: [f32; 2], width: u32, height: u32) -> Result<[u32; 2], String> {
    if !uv.into_iter().all(unit) || !painting::valid_extent(width, height) {
        return Err("Supply UV coordinates in [0, 1] on a valid image".into());
    }
    Ok([
        ((uv[0] * width as f32) as u32).min(width - 1),
        (((1. - uv[1]) * height as f32) as u32).min(height - 1),
    ])
}

fn check_fill(fill: CanvasFill, colors: &[[f32; 4]]) -> Result<(), String> {
    if !unit(fill.opacity) || !unit(fill.tolerance) || !colors.iter().flatten().copied().all(unit) {
        return Err("Supply colors, tolerance and opacity in [0, 1]".into());
    }
    Ok(())
}

impl CanvasEdit {
    fn apply(self, pipeline: &mut PaintingPipeline, signal: &AtomicBool) -> Result<(), String> {
        use CanvasEdit::*;
        let (w, h) = (pipeline.width(), pipeline.height());
        let op = match self {
            Select { layer } => {
                if !pipeline.layers.set_active(layer) {
                    return Err("Unknown canvas layer".into());
                }
                return Ok(());
            }
            Create { name } => CanvasLayerOp::Add(name),
            Rename { layer, name } => CanvasLayerOp::Rename(layer, name),
            Duplicate { layer } => CanvasLayerOp::Duplicate(layer),
            Delete { layer } => CanvasLayerOp::Remove(layer),
            Reorder { layer, index } => {
                if index >= pipeline.layers.len() {
                    return Err("Layer index outside the stack".into());
                }
                CanvasLayerOp::Reorder(layer, index)
            }
            Visibility { layer, visible } => CanvasLayerOp::Visible(layer, visible),
            Lock { layer, locked } => CanvasLayerOp::Lock(layer, locked),
            AlphaLock { layer, locked } => CanvasLayerOp::AlphaLock(layer, locked),
            Opacity { layer, opacity } => {
                if !unit(opacity) {
                    return Err("Supply opacity in [0, 1]".into());
                }
                CanvasLayerOp::Opacity(layer, opacity)
            }
            Blend { layer, mode } => CanvasLayerOp::Blend(layer, mode),
            MergeDown { layer } => CanvasLayerOp::MergeDown(layer),
            Stroke { stroke } => {
                let layer = pipeline
                    .layers
                    .active_layer_mut()
                    .ok_or("Missing active canvas layer")?;
                stroke.apply_canvas(layer, || !signal.load(Ordering::Relaxed))?;
                return Ok(());
            }
            Fill { uv, rgba, fill } => {
                let [x, y] = texel(uv, w, h)?;
                check_fill(fill, &[rgba])?;
                pipeline.fill_at(x, y, rgba, &fill)?;
                return Ok(());
            }
            Gradient {
                from,
                to,
                colors,
                radial,
                fill,
            } => {
                if from == to || !from.into_iter().chain(to).all(unit) {
                    return Err("Supply distinct gradient endpoints in [0, 1]".into());
                }
                check_fill(fill, &colors)?;
                let p = |[x, y]: [f32; 2]| Vec2::new(x * w as f32, (1. - y) * h as f32);
                pipeline.gradient(p(from), p(to), colors, radial, &fill)?;
                return Ok(());
            }
            Filter { filter } => {
                filter.validate()?;
                pipeline.filter(filter)?;
                return Ok(());
            }
        };
        pipeline.edit_layers(op)?;
        Ok(())
    }
}

impl ProjectDocument {
    pub(super) fn canvas(
        &mut self,
        name: String,
        [w, h]: [u32; 2],
        distance: Option<f32>,
    ) -> Result<(), String> {
        let distance = distance.unwrap_or(crate::canvas_plane::DEFAULT_DISTANCE);
        if !distance.is_finite() || distance <= 0. || !painting::valid_extent(w, h) {
            return Err("A canvas needs a positive distance and dimensions within texel indexing and address space".into());
        }
        painting::memory::room_for(u64::from(w) * u64::from(h) * 48)
            .map_err(|e| format!("Cannot allocate this canvas. {e}"))?;
        let orbit = self
            .view
            .as_ref()
            .map(ViewDocument::restore)
            .unwrap_or_default();
        let eye = orbit.calculate_position();
        let camera = GlobalTransform::from(
            Transform::from_translation(eye).looking_at(orbit.target, Vec3::Y),
        );
        let fov = self
            .look
            .as_ref()
            .map(LookDocument::lighting)
            .unwrap_or_default()
            .view
            .field_of_view
            .to_radians();
        let (transform, size, material) =
            crate::canvas_plane::in_front(&camera, fov, w, h, distance);
        if !size.is_finite() || !transform.translation.is_finite() || transform.translation == eye {
            return Err("Choose a representable canvas size and distance".into());
        }
        let plane_id = self.next_plane_id;
        self.next_plane_id = plane_id.checked_add(1).ok_or("Canvas IDs exhausted")?;
        let position = transform.translation.to_array();
        self.add_mesh(
            name,
            position,
            MeshDocument::capture(&Mesh::from(Rectangle::new(size.x, size.y)))?,
        )?;
        let o = Arc::make_mut(self.objects.last_mut().expect("added above"));
        o.rotation = transform.rotation.to_array();
        o.selectable = Some(format!("canvas_{plane_id}"));
        o.material =
            MaterialDocument::capture(&material, &Assets::default(), &mut TextureTable::default())?;
        o.canvas = Some(CanvasDocument {
            plane_id,
            world_width: size.x,
            world_height: size.y,
            camera_position: Some(eye.to_array()),
            camera_target: Some(position),
            layers: LayerStack::new(w, h).document(),
        });
        self.active_canvas = Some(plane_id);
        Ok(())
    }

    pub(super) fn paint_canvas(
        &mut self,
        id: &str,
        edits: Vec<CanvasEdit>,
        signal: &AtomicBool,
    ) -> Result<(), String> {
        if edits.is_empty() {
            return Err("Supply at least one canvas edit".into());
        }
        let canvas = self
            .object(id)?
            .canvas
            .as_mut()
            .ok_or("Choose a canvas to paint")?;
        let pixels = u64::from(canvas.layers.width) * u64::from(canvas.layers.height);
        painting::memory::room_for(pixels * 48)
            .map_err(|e| format!("Cannot restore this canvas. {e}"))?;
        let mut pipeline =
            PaintingPipeline::from_layers(canvas.layers.clone().restore()?).without_history();
        for (i, edit) in edits.into_iter().enumerate() {
            if signal.load(Ordering::Relaxed) {
                return Err("Canvas edit cancelled".into());
            }
            if matches!(
                edit,
                CanvasEdit::Filter { .. }
                    | CanvasEdit::Fill { .. }
                    | CanvasEdit::Gradient { .. }
                    | CanvasEdit::MergeDown { .. }
            ) {
                painting::memory::room_for(pixels * 80)
                    .map_err(|e| format!("Cannot edit this canvas. {e}"))?;
            }
            edit.apply(&mut pipeline, signal)
                .map_err(|e| format!("Canvas operation {i} failed. {e}"))?;
        }
        canvas.layers = pipeline.layers.document();
        self.active_canvas = Some(canvas.plane_id);
        Ok(())
    }

    pub(super) fn sample_canvas(
        &self,
        id: &str,
        uv: [f32; 2],
        layer: Option<u32>,
    ) -> Result<Outcome, String> {
        let canvas = self.objects[self.index_of(id)?]
            .canvas
            .as_ref()
            .ok_or("Choose a canvas to sample")?;
        let doc = &canvas.layers;
        let [x, y] = texel(uv, doc.width, doc.height)?;
        let rgba = doc.pixel(x, y, layer).ok_or("Unknown canvas layer")?;
        Ok(Outcome::CanvasPixel {
            texel: [x, y],
            rgba,
        })
    }
}
