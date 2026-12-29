//! Headless layer operations use the same stack, compositor, masks and brush
//! history as the editor. Only a complete document enters session history.
use super::*;
pub use painting::live_layer::LiveLayer;
use painting::procedural::{Placement, SurfaceInputs};
pub use painting::stroke_paint::BrushEffect;
pub use painting::surface_tools::{
    FillRegion, HeightEdit, PaintChannels, Sample as SurfaceSample, Stroke as SurfaceStroke,
};
use painting::surface_tools::{FillStyle, SurfaceTools, clear};
pub use painting::uv_layers::{UvBlendMode, UvLayerMeta, UvPaintTarget};
use painting::uv_layers::{UvLayerOp, UvLayers, UvLayersDocument};
pub use painting::uv_stroke::{Sample as BrushSample, Stroke as UvStroke};
pub use painting::{BrushDynamics, BrushTip, SurfaceMask, SurfaceMaskKind};
use std::sync::atomic::{AtomicBool, Ordering};

#[derive(schemars::JsonSchema, Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum LayerEdit {
    Create {
        name: String,
        live: Option<LiveLayer>,
    },
    Select {
        layer: u32,
    },
    Duplicate {
        layer: u32,
    },
    Rename {
        layer: u32,
        name: String,
    },
    Delete {
        layer: u32,
    },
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
        mode: UvBlendMode,
    },
    AddMask {
        layer: u32,
    },
    SetMask {
        layer: u32,
        coverage: Vec<f32>,
    },
    RemoveMask {
        layer: u32,
    },
    MaskEnabled {
        layer: u32,
        enabled: bool,
    },
    Target {
        layer: u32,
        target: UvPaintTarget,
    },
    Recipe {
        layer: u32,
        live: LiveLayer,
    },
    Bake {
        layer: u32,
    },
    MergeDown {
        layer: u32,
    },
    Stroke {
        stroke: UvStroke,
    },
    /// Pressure-sensitive stroke on actual triangles, including across UV seams.
    SurfaceStroke {
        stroke: Box<SurfaceStroke>,
    },
    Fill {
        rgba: [f32; 4],
        #[serde(default)]
        region: FillRegion,
        #[serde(default)]
        blend: LayerBlend,
        #[serde(default)]
        channels: PaintChannels,
    },
    Gradient {
        /// World metres, from the first color to the second.
        from: [f32; 3],
        to: [f32; 3],
        colors: [[f32; 4]; 2],
        #[serde(default)]
        radial: bool,
        #[serde(default)]
        blend: LayerBlend,
        #[serde(default)]
        channels: PaintChannels,
    },
    MaskSurface {
        mask: SurfaceMask,
    },
    Height {
        edit: HeightEdit,
    },
    Filter {
        filter: PixelFilter,
    },
    Clear,
}

#[derive(schemars::JsonSchema, Debug, Serialize)]
pub struct LayerInfo {
    #[serde(flatten)]
    pub meta: UvLayerMeta,
    pub mask: bool,
    pub live: Option<LiveLayer>,
}

#[derive(schemars::JsonSchema, Debug, Serialize)]
pub struct Layers {
    pub active: u32,
    pub next: u32,
    /// Bottom to top, matching the compositing order.
    pub stack: Vec<LayerInfo>,
}

impl From<&UvLayersDocument> for Layers {
    fn from(d: &UvLayersDocument) -> Self {
        Self {
            active: d.active_layer,
            next: d.next_id,
            stack: d
                .layers
                .iter()
                .map(|l| LayerInfo {
                    meta: l.meta.clone(),
                    mask: l.mask.is_some(),
                    live: l.live.clone(),
                })
                .collect(),
        }
    }
}

impl ObjectDocument {
    pub(super) fn resolved_stack(
        &self,
        sun: Vec3,
        signal: &AtomicBool,
    ) -> Result<UvLayers, String> {
        let id = self.paintable.as_ref().ok_or("The object has no paint")?.0;
        let mut stack = self.stack(None)?;
        LayerBatch {
            object: self,
            placement: self.placement(id, sun),
            atlas: None,
            resting: None,
            signal,
        }
        .resolve(&mut stack)?;
        Ok(stack)
    }

    /// A single-owner atlas can become the first layer without re-encoding it.
    pub(super) fn stack(&self, size: Option<[u32; 2]>) -> Result<UvLayers, String> {
        if !self.has_uv0()
            || self.canvas.is_some()
            || self
                .projection
                .as_ref()
                .is_some_and(|p| !p.layers.is_empty())
        {
            return Err(
                "Layer painting needs UVs and a mesh without legacy projected paint".into(),
            );
        }
        let existing = match self.paintable {
            Some((_, StorageDocument::Uv(w, h))) => Some([w, h]),
            Some(_) => return Err("Choose an object with a UV atlas".into()),
            None => None,
        };
        if let (Some(size), Some(prior)) = (size, existing)
            && size != prior
        {
            return Err(format!(
                "Use the existing {} × {} atlas or omit size",
                prior[0], prior[1]
            ));
        }
        if let Some(layers) = &self.uv_layers {
            return UvLayers::restore((**layers).clone());
        }
        let [width, height] = existing
            .or(size)
            .ok_or("Supply the new texture size as [width, height] in texels")?;
        let layers = UvLayers::new(width, height)?;
        if let Some(prior) = self.mesh_uv.as_ref() {
            let mut document = layers.document().clone();
            document.seam_padding = prior.seam_padding;
            document.layers[0].pixels = prior.pixels.clone();
            return UvLayers::restore(document);
        }
        Ok(layers)
    }
}

/// All edits in the batch have one geometry, placement and texture size. Build
/// their chart lookup once, only if an operation needs to follow the mesh.
struct LayerBatch<'a> {
    object: &'a ObjectDocument,
    placement: Placement,
    atlas: Option<painting::SurfaceAtlas>,
    /// Live layers need another one while the object is posed.
    resting: Option<painting::SurfaceAtlas>,
    signal: &'a AtomicBool,
}

impl LayerBatch<'_> {
    fn surface(&mut self, stack: &UvLayers) -> Result<SurfaceTools<'_>, String> {
        if self.atlas.is_none() {
            self.atlas = Some(super::super::output::surfaces::atlas(
                stack,
                &self.object.triangles()?.restore(),
            )?);
        }
        Ok(SurfaceTools {
            atlas: self.atlas.as_ref().expect("prepared above"),
            linear: self.placement.linear,
        })
    }

    fn resolve(&mut self, stack: &mut UvLayers) -> Result<(), String> {
        if stack.document().layers.iter().any(|l| l.live.is_some()) {
            let (placement, signal) = (self.placement, self.signal);
            let animation = self.object.animation.as_deref();
            let atlas = if animation.is_some_and(|a| a.cursor.is_some()) {
                if self.resting.is_none() {
                    let mesh = self.object.triangles()?.restore();
                    let mesh = crate::rest_shape::at_rest(animation, &mesh)?;
                    self.resting = Some(super::super::output::surfaces::atlas(stack, &mesh)?);
                }
                self.resting.as_ref().expect("prepared above")
            } else {
                self.surface(stack)?.atlas
            };
            let inputs = SurfaceInputs::of_atlas(atlas, placement);
            stack.evaluate_live(&inputs, signal)?;
        }
        Ok(())
    }

    fn apply(&mut self, stack: &mut UvLayers, edit: LayerEdit) -> Result<(), String> {
        use LayerEdit::*;
        if matches!(
            edit,
            Bake { .. }
                | MergeDown { .. }
                | Fill {
                    region: FillRegion::Similar {
                        sample_all: true,
                        ..
                    },
                    ..
                }
        ) {
            self.resolve(stack)?;
        }
        let keep_going = {
            let signal = self.signal;
            move || !signal.load(Ordering::Relaxed)
        };
        let op = match edit {
            Create {
                name,
                live: Some(live),
            } => UvLayerOp::CreateLive(name, live),
            Create { name, live: None } => UvLayerOp::Create(name),
            Select { layer } => UvLayerOp::Select(layer),
            Duplicate { layer } => UvLayerOp::Duplicate(layer),
            Rename { layer, name } => UvLayerOp::Rename(layer, name),
            Delete { layer } => UvLayerOp::Delete(layer),
            Reorder { layer, index } => UvLayerOp::Reorder(layer, index),
            Visibility { layer, visible } => UvLayerOp::Visible(layer, visible),
            Lock { layer, locked } => UvLayerOp::Lock(layer, locked),
            AlphaLock { layer, locked } => UvLayerOp::AlphaLock(layer, locked),
            Opacity { layer, opacity } => UvLayerOp::Opacity(layer, opacity),
            Blend { layer, mode } => UvLayerOp::BlendMode(layer, mode),
            AddMask { layer } => UvLayerOp::AddMask(layer),
            SetMask { layer, coverage } => UvLayerOp::SetMask(layer, coverage),
            RemoveMask { layer } => UvLayerOp::RemoveMask(layer),
            MaskEnabled { layer, enabled } => UvLayerOp::MaskEnabled(layer, enabled),
            Target { layer, target } => UvLayerOp::PaintTarget(layer, target),
            Recipe { layer, live } => UvLayerOp::SetLive {
                id: layer,
                live,
                run: 0,
            },
            Bake { layer } => UvLayerOp::Bake(layer),
            MergeDown { layer } => UvLayerOp::MergeDown(layer),
            Stroke { stroke } => return stroke.apply(stack, keep_going).map(drop),
            SurfaceStroke { stroke } => {
                let tools = self.surface(stack)?;
                return stroke
                    .apply(stack, tools.atlas, tools.linear, keep_going)
                    .map(drop);
            }
            Clear => return clear(stack).map(drop),
            Fill {
                region,
                rgba,
                channels,
                blend,
            } => {
                return self
                    .surface(stack)?
                    .fill(stack, region, rgba, FillStyle { channels, blend })
                    .map(drop);
            }
            Gradient {
                from,
                to,
                colors,
                radial,
                channels,
                blend,
            } => {
                let origin = self.placement.origin;
                return self
                    .surface(stack)?
                    .gradient(
                        stack,
                        origin,
                        [from.into(), to.into()],
                        colors,
                        radial,
                        FillStyle { channels, blend },
                    )
                    .map(drop);
            }
            Filter { filter } => return self.surface(stack)?.filter(stack, filter).map(drop),
            MaskSurface { mask } => {
                return self.surface(stack)?.mask_surface(stack, mask).map(drop);
            }
            Height { edit } => {
                let object = self.object;
                let tools = self.surface(stack)?;
                let baked = if matches!(edit, HeightEdit::FromSculpt) {
                    let surface = object
                        .surface
                        .as_ref()
                        .ok_or("Choose an object with sculpted levels")?;
                    crate::sculpt_mode::level_height(&surface.0, tools.atlas)?
                } else {
                    Vec::new()
                };
                return tools.height(stack, edit, &baked).map(drop);
            }
        };
        stack.edit(op).map(drop)
    }
}

impl ProjectDocument {
    pub(super) fn resize_paint(&mut self, key: &str, size: u32) -> Result<(), String> {
        let index = self.index_of(key)?;
        let object = &self.objects[index];
        let stack = object.stack(None)?;
        let resolution = crate::uv_layer_scene::resize_dimensions(
            stack.document(),
            size,
            painting::MAX_CANVAS_SIZE,
        )?;
        if resolution == (stack.document().width, stack.document().height) {
            return Ok(());
        }
        let mut document = stack.document().recipes(|_| false);
        let mesh = object.triangles()?.restore();
        let surface =
            crate::surface_cache::build(&mesh).ok_or("Cannot read the painted surface")?;
        let atlas = painting::SurfaceAtlas::new(surface, resolution.0, resolution.1)
            .ok_or("The UV layout does not fit the new texture")?;
        crate::uv_layer_scene::resize_layers(&mut document, &atlas)?;
        Arc::make_mut(&mut self.objects[index])
            .material
            .resize_color(&self.textures, resolution)?;
        self.save_layers(key, document)
    }

    pub(super) fn layer_edits(
        &mut self,
        key: &str,
        size: Option<[u32; 2]>,
        edits: Vec<LayerEdit>,
        signal: &AtomicBool,
    ) -> Result<(), String> {
        if edits.is_empty() {
            return Err("Supply at least one layer operation".into());
        }
        if let Some(size) = size {
            self.ensure_uvs(key, size)?;
        }
        let next = self.next_mesh_id;
        let sun = *crate::lighting::daylight(&self.lighting.clone().unwrap_or_default()).back();
        let object = self.object(key)?;
        let id = object.paintable.as_ref().map_or(next, |p| p.0);
        let mut stack = object.stack(size)?;
        let mut batch = LayerBatch {
            object,
            placement: object.placement(id, sun),
            atlas: None,
            resting: None,
            signal,
        };
        for (i, edit) in edits.into_iter().enumerate() {
            if signal.load(Ordering::Relaxed) {
                return Err("Layer operation cancelled".into());
            }
            batch
                .apply(&mut stack, edit)
                .map_err(|e| format!("Layer operation {i} failed. {e}"))?;
        }
        self.save_stack(key, &stack)
    }

    pub(super) fn save_stack(&mut self, key: &str, stack: &UvLayers) -> Result<(), String> {
        self.save_layers(key, stack.document().recipes(|_| false))
    }

    fn save_layers(&mut self, key: &str, saved: UvLayersDocument) -> Result<(), String> {
        let next = self.next_mesh_id;
        let object = self.object(key)?;
        let fresh = object.paintable.is_none();
        let id = object.paintable.as_ref().map_or(next, |p| p.0);
        saved.validate()?;
        let (w, h) = (saved.width, saved.height);
        object.mesh_uv = None;
        object.paintable = Some((id, StorageDocument::Uv(w, h)));
        if let Some(projection) = &mut object.projection {
            projection.resolution = (w, h);
        }
        object.uv_layers = Some(Arc::new(saved));
        self.paint_defaults(fresh)?;
        Ok(())
    }

    pub(super) fn sample_paint(&self, id: &str, uv: [f32; 2]) -> Result<Outcome, String> {
        let object = &self.objects[self.index_of(id)?];
        let sun = *crate::lighting::daylight(&self.lighting.clone().unwrap_or_default()).back();
        let stack = object.resolved_stack(sun, &AtomicBool::new(false))?;
        let d = stack.document();
        let [x, y] = canvas::texel(uv, d.width, d.height)?;
        let rgba = d.composite_active_region(None, x, y, 1, 1)[0];
        let [r, ra, m, ma] = d.material_region(None, None, (x, y, 1, 1))[0];
        let height = d.height_region(None, None, (x, y, 1, 1)).values[0];
        let own = object
            .material_graph
            .clone()
            .map(crate::surface_shading::OwnSurface::of)
            .transpose()?;
        let mut shades = [crate::surface_shading::ground(
            own.as_ref().map(|(s, _)| s),
            0.5,
        )];
        d.stack().lay_shading(None, None, (x, y, 1, 1), &mut shades);
        let [transmission, coat, emission, sheen] =
            painting::shading::Property::FINISH.map(|p| shades[0][p as usize]);
        let active = stack.active();
        let i = (y * d.width + x) as usize;
        Ok(Outcome::PaintSample {
            texel: [x, y],
            rgba,
            roughness: [r, ra],
            metallic: [m, ma],
            height,
            transmission,
            coat,
            emission,
            sheen,
            active_rgba: active.pixels[i],
            mask: active.mask.as_ref().map(|v| v[i]),
        })
    }
}
