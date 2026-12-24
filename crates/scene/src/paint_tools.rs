//! Painting tools shared by canvases and 3D objects: which one is held, how it is
//! set up, and what it does to a whole layer.
//!
//! Brush strokes themselves run in `painting_system` and `mesh_painting_system`.
//! Both ask [`PaintTools`] what a press means.

use bevy::prelude::*;
use painting::{
    BrushDynamics, BrushEffect, BrushTip, CanvasFill, FillArea, LayerBlend, PixelFilter,
    SURFACE_BRUSH_UNIT, SurfaceMask,
};
use pentimento_ipc::{
    BlendMode, PaintCommand, PaintDynamics, PaintFillArea, PaintFilter, PaintOperation, PaintTip,
    PaintTool, PaintToolSettings, SurfaceMaskKind, SurfaceMaskSettings, UvLayerBlendMode,
};

/// What pressing the brush does, given the tool and the keys held.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PressAction {
    Stroke,
    Pick,
    /// Choose where the Clone tool copies from.
    Source,
    Fill,
    Gradient,
}

/// Keys held when the brush was pressed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct PressKeys {
    pub alt: bool,
    pub control: bool,
    pub shift: bool,
}

/// Longest distance, in window units, that a steadied brush trails the pointer.
const LONGEST_TRAIL: f32 = 90.0;

pub struct PaintTools {
    pub settings: PaintToolSettings,
    pub(crate) keys: PressKeys,
    /// The press in progress.
    pub(crate) press: Option<PressAction>,
    /// Pointer position the steadied brush has reached.
    pub(crate) trail: Option<Vec2>,
    /// Canvas and pixel to clone from.
    pub(crate) canvas_source: Option<(u32, Vec2)>,
    /// Object and point on it to clone from.
    #[cfg(feature = "mesh_painting")]
    pub(crate) surface_source: Option<(Entity, painting::SurfacePoint)>,
    /// Where the last stroke ended, for straight lines.
    pub(crate) canvas_end: Option<(u32, Vec2)>,
    pub(crate) surface_end: Option<(Entity, Vec3)>,
    /// World-space ends of the gradient being dragged.
    pub(crate) gradient: Option<(Vec3, Vec3)>,
}

impl Default for PaintTools {
    fn default() -> Self {
        Self {
            settings: PaintToolSettings {
                secondary: [1.0; 4],
                ..default()
            },
            keys: PressKeys::default(),
            press: None,
            trail: None,
            canvas_source: None,
            #[cfg(feature = "mesh_painting")]
            surface_source: None,
            canvas_end: None,
            surface_end: None,
            gradient: None,
        }
    }
}

impl PaintTools {
    pub(crate) fn hold_keys(&mut self, keys: &ButtonInput<KeyCode>) {
        self.keys = PressKeys {
            alt: keys.any_pressed([KeyCode::AltLeft, KeyCode::AltRight]),
            control: keys.any_pressed([KeyCode::ControlLeft, KeyCode::ControlRight]),
            shift: keys.any_pressed([KeyCode::ShiftLeft, KeyCode::ShiftRight]),
        };
    }

    pub(crate) fn action(&self) -> PressAction {
        match self.settings.tool {
            _ if self.keys.alt => PressAction::Pick,
            PaintTool::Picker => PressAction::Pick,
            PaintTool::Clone if self.keys.control => PressAction::Source,
            PaintTool::Fill => PressAction::Fill,
            PaintTool::Gradient => PressAction::Gradient,
            _ => PressAction::Stroke,
        }
    }

    pub(crate) fn effect(&self) -> BrushEffect {
        match self.settings.tool {
            PaintTool::Eraser => BrushEffect::Erase,
            PaintTool::Smudge => BrushEffect::Smudge,
            PaintTool::Blur => BrushEffect::Blur,
            PaintTool::Sharpen => BrushEffect::Sharpen,
            PaintTool::Clone => BrushEffect::Clone,
            PaintTool::Dodge => BrushEffect::Dodge,
            PaintTool::Burn => BrushEffect::Burn,
            PaintTool::Brush | PaintTool::Fill | PaintTool::Gradient | PaintTool::Picker => {
                BrushEffect::Paint
            }
        }
    }

    pub(crate) fn blend(&self) -> LayerBlend {
        engine_blend(self.settings.blend)
    }

    /// What a stroke or fill lays down. With nothing chosen it is colour.
    #[cfg(feature = "mesh_painting")]
    pub(crate) fn channels(&self) -> crate::mesh_painting_system::PaintChannels {
        let m = &self.settings.material;
        let material = painting::MaterialPaint {
            roughness: m.roughness,
            metallic: m.metallic,
        };
        // Holding Ctrl turns raising into digging.
        let sign = if self.keys.control { -1.0 } else { 1.0 };
        let height = m.height.map(|height| painting::HeightPaint {
            height: height * sign * SURFACE_BRUSH_UNIT,
            level: m.level,
        });
        crate::mesh_painting_system::PaintChannels {
            color: m.color || material.is_empty() && height.is_none(),
            material,
            height,
        }
    }

    /// Where the brush goes for a pointer at `to`. A steadied brush is pulled
    /// along on a string, which irons out shaking without rounding off corners.
    pub(crate) fn steady(&mut self, to: Vec2) -> Vec2 {
        let from = self.trail.unwrap_or(to);
        let length = self.settings.stabilizer * LONGEST_TRAIL;
        let pull = to - from;
        let distance = pull.length();
        let at = if distance <= length {
            from
        } else {
            to - pull * (length / distance)
        };
        self.trail = Some(at);
        at
    }

    /// Settings of a fill on a canvas.
    pub(crate) fn canvas_fill(&self, opacity: f32) -> CanvasFill {
        let fill = &self.settings.fill;
        let everything = fill.area == PaintFillArea::Everything;
        CanvasFill {
            opacity,
            blend: self.blend(),
            tolerance: if everything { 1.0 } else { fill.tolerance },
            contiguous: !everything,
            sample_all: fill.sample_all && !everything,
        }
    }

    pub(crate) fn fill_area(&self) -> FillArea {
        let fill = &self.settings.fill;
        match fill.area {
            PaintFillArea::Similar => FillArea::Similar(fill.tolerance),
            PaintFillArea::Everything => FillArea::Object,
            PaintFillArea::Face => FillArea::FlatSide,
            PaintFillArea::Part => FillArea::Part,
            PaintFillArea::Island => FillArea::Island,
        }
    }

    /// Ends of the gradient: the current colour, then the second one or nothing.
    pub(crate) fn gradient_colors(&self, color: [f32; 4]) -> [[f32; 4]; 2] {
        let end = if self.settings.fill.fade {
            [color[0], color[1], color[2], 0.0]
        } else {
            self.settings.secondary
        };
        [color, end]
    }

    fn select(&mut self, tool: PaintTool) {
        self.settings.tool = tool;
    }
}

pub(crate) fn engine_blend(mode: UvLayerBlendMode) -> LayerBlend {
    macro_rules! same {
        ($($name:ident),*) => {
            match mode { $(UvLayerBlendMode::$name => LayerBlend::$name),* }
        };
    }
    same!(
        Normal, Multiply, Screen, Overlay, Darken, Lighten, ColorDodge, ColorBurn, HardLight,
        SoftLight, Difference, Exclusion, Add, Subtract, Hue, Saturation, Color, Luminosity
    )
}

pub(crate) fn wire_blend(mode: LayerBlend) -> UvLayerBlendMode {
    macro_rules! same {
        ($($name:ident),*) => {
            match mode { $(LayerBlend::$name => UvLayerBlendMode::$name),* }
        };
    }
    same!(
        Normal, Multiply, Screen, Overlay, Darken, Lighten, ColorDodge, ColorBurn, HardLight,
        SoftLight, Difference, Exclusion, Add, Subtract, Hue, Saturation, Color, Luminosity
    )
}

fn engine_tip(tip: PaintTip) -> BrushTip {
    macro_rules! same {
        ($($name:ident),*) => { match tip { $(PaintTip::$name => BrushTip::$name),* } };
    }
    same!(
        Round, Square, Bristle, Chalk, Charcoal, Sponge, Cloud, Spray, Splatter
    )
}

fn wire_tip(tip: BrushTip) -> PaintTip {
    macro_rules! same {
        ($($name:ident),*) => { match tip { $(BrushTip::$name => PaintTip::$name),* } };
    }
    same!(
        Round, Square, Bristle, Chalk, Charcoal, Sponge, Cloud, Spray, Splatter
    )
}

pub(crate) fn wire_dynamics(preset: &painting::BrushPreset) -> PaintDynamics {
    let d = &preset.dynamics;
    PaintDynamics {
        tip: wire_tip(d.tip),
        flow: d.flow,
        angle: d.angle,
        follow_path: d.follow_path,
        roundness: d.roundness,
        size_jitter: d.size_jitter,
        flow_jitter: d.flow_jitter,
        angle_jitter: d.angle_jitter,
        color_jitter: d.color_jitter,
        scatter: d.scatter,
        pressure_size: preset.min_size < preset.max_size,
        pressure_flow: d.pressure_flow,
        grain: d.grain,
        grain_scale: d.grain_scale,
    }
}

fn set_dynamics(preset: &mut painting::BrushPreset, d: &PaintDynamics) {
    preset.dynamics = BrushDynamics {
        tip: engine_tip(d.tip),
        flow: d.flow,
        angle: d.angle,
        follow_path: d.follow_path,
        roundness: d.roundness,
        size_jitter: d.size_jitter,
        flow_jitter: d.flow_jitter,
        angle_jitter: d.angle_jitter,
        color_jitter: d.color_jitter,
        scatter: d.scatter,
        pressure_flow: d.pressure_flow,
        grain: d.grain,
        grain_scale: d.grain_scale,
    }
    .sanitized();
    if !d.pressure_size {
        preset.min_size = preset.max_size;
    } else if preset.min_size >= preset.max_size {
        preset.min_size = preset.max_size * 0.2;
    }
}

fn engine_filter(filter: PaintFilter) -> PixelFilter {
    match filter {
        PaintFilter::Invert => PixelFilter::Invert,
        PaintFilter::BrightnessContrast {
            brightness,
            contrast,
        } => PixelFilter::BrightnessContrast {
            brightness: brightness.clamp(-1.0, 1.0),
            contrast: contrast.clamp(-1.0, 1.0),
        },
        PaintFilter::HueSaturation {
            hue,
            saturation,
            lightness,
        } => PixelFilter::HueSaturation {
            hue: hue.clamp(-360.0, 360.0),
            saturation: saturation.clamp(-1.0, 1.0),
            lightness: lightness.clamp(-1.0, 1.0),
        },
        PaintFilter::Levels {
            black,
            white,
            gamma,
        } => {
            let black = black.clamp(0.0, 0.99);
            PixelFilter::Levels {
                black,
                white: white.clamp(black + 0.01, 1.0),
                gamma: gamma.clamp(0.1, 10.0),
            }
        }
        PaintFilter::Blur { radius } => PixelFilter::Blur {
            radius: radius.clamp(0.0, 256.0),
        },
        PaintFilter::Sharpen { amount, radius } => PixelFilter::Sharpen {
            amount: amount.clamp(0.0, 10.0),
            radius: radius.clamp(0.0, 256.0),
        },
        PaintFilter::Noise { amount, size } => PixelFilter::Noise {
            amount: amount.clamp(0.0, 1.0),
            size: size.clamp(1.0, 512.0),
        },
        PaintFilter::Posterize { steps } => PixelFilter::Posterize {
            steps: steps.clamp(2, 64),
        },
    }
}

#[cfg_attr(not(feature = "mesh_painting"), allow(dead_code))]
fn engine_mask(mask: &SurfaceMaskSettings) -> SurfaceMask {
    SurfaceMask {
        kind: match mask.kind {
            SurfaceMaskKind::Edges => painting::SurfaceMaskKind::Edges,
            SurfaceMaskKind::Cavities => painting::SurfaceMaskKind::Cavities,
            SurfaceMaskKind::Top => painting::SurfaceMaskKind::Top,
            SurfaceMaskKind::Height => painting::SurfaceMaskKind::Height,
            SurfaceMaskKind::Noise => painting::SurfaceMaskKind::Noise,
        },
        size: mask.size.clamp(0.1, 1000.0) * SURFACE_BRUSH_UNIT,
        amount: mask.amount.clamp(0.0, 1.0),
        contrast: mask.contrast.clamp(0.0, 1.0),
        breakup: mask.breakup.clamp(0.0, 1.0),
        invert: mask.invert,
    }
}

/// Settings as the panels show them.
pub(crate) fn snapshot(world: &World) -> PaintToolSettings {
    let Some(mode) = world.get_resource::<crate::PaintMode>() else {
        return PaintToolSettings::default();
    };
    let mut settings = mode.tools.settings.clone();
    settings.clone_source = if mode.target == pentimento_ipc::PaintTarget::Canvas {
        mode.tools.canvas_source.is_some()
    } else {
        #[cfg(feature = "mesh_painting")]
        {
            mode.tools.surface_source.is_some()
        }
        #[cfg(not(feature = "mesh_painting"))]
        false
    };
    settings
}

/// Handles the commands of the tool strip and the operations menu.
pub(crate) fn command(world: &mut World, command: &PaintCommand) -> bool {
    match command {
        PaintCommand::SelectTool { tool } => {
            select(world, *tool);
            return true;
        }
        PaintCommand::SetBlendMode { mode } => {
            let held = world
                .get_resource::<crate::PaintMode>()
                .map(|m| m.tools.settings.tool);
            match (mode, held) {
                (BlendMode::Erase, _) => select(world, PaintTool::Eraser),
                (BlendMode::Normal, Some(PaintTool::Eraser) | None) => {
                    select(world, PaintTool::Brush);
                }
                _ => {}
            }
            // The brush itself records the mode as well.
            return false;
        }
        PaintCommand::SetDynamics { .. } | PaintCommand::SwapColors => {}
        PaintCommand::SetBrushBlend { .. }
        | PaintCommand::SetSecondaryColor { .. }
        | PaintCommand::SetSymmetry { .. }
        | PaintCommand::SetStabilizer { .. }
        | PaintCommand::SetFill { .. }
        | PaintCommand::SetMaterial { .. }
        | PaintCommand::Operation { .. }
        | PaintCommand::ExportImages { .. } => {}
        _ => return false,
    }
    if crate::brush_presets::active(world) {
        crate::direct_uv_tool::error(world, "Finish or cancel the current stroke first.");
        return true;
    }
    let color = |c: &[f32; 4]| {
        c.map(|v| {
            if v.is_finite() {
                v.clamp(0.0, 1.0)
            } else {
                0.0
            }
        })
    };
    match command {
        PaintCommand::SetDynamics { dynamics } => {
            if let Some(mut brush) = crate::direct_uv_tool::brush(world) {
                set_dynamics(&mut brush.brush_preset, dynamics);
                let _ = crate::direct_uv_tool::set_brush(world, brush);
            }
        }
        PaintCommand::SwapColors => {
            let Some(mut brush) = crate::direct_uv_tool::brush(world) else {
                return true;
            };
            if let Some(mut mode) = world.get_resource_mut::<crate::PaintMode>() {
                std::mem::swap(&mut brush.brush_color, &mut mode.tools.settings.secondary);
            }
            let _ = crate::direct_uv_tool::set_brush(world, brush);
        }
        PaintCommand::Operation { operation } => {
            if let Err(message) = operate(world, operation) {
                crate::direct_uv_tool::error(world, message);
            }
        }
        PaintCommand::ExportImages { folder } => {
            let message = match crate::paint_export::export(world, folder) {
                Ok(message) | Err(message) => message,
            };
            if let Some(mut mode) = world.get_resource_mut::<crate::PaintMode>() {
                mode.target_notice = Some(message);
            }
        }
        _ => {
            let Some(mut mode) = world.get_resource_mut::<crate::PaintMode>() else {
                return true;
            };
            let settings = &mut mode.tools.settings;
            match command {
                PaintCommand::SetBrushBlend { mode } => settings.blend = *mode,
                PaintCommand::SetSecondaryColor { color: c } => settings.secondary = color(c),
                PaintCommand::SetSymmetry { axes } => settings.symmetry = *axes,
                PaintCommand::SetStabilizer { amount } if amount.is_finite() => {
                    settings.stabilizer = amount.clamp(0.0, 1.0);
                }
                PaintCommand::SetFill { fill } => {
                    settings.fill = *fill;
                    if !fill.tolerance.is_finite() {
                        settings.fill.tolerance = 0.1;
                    }
                    settings.fill.tolerance = settings.fill.tolerance.clamp(0.0, 1.0);
                }
                PaintCommand::SetMaterial { material } => {
                    let unit =
                        |v: Option<f32>| v.filter(|v| v.is_finite()).map(|v| v.clamp(0.0, 1.0));
                    settings.material = pentimento_ipc::PaintMaterial {
                        color: material.color,
                        roughness: unit(material.roughness),
                        metallic: unit(material.metallic),
                        height: material.height.filter(|v| v.is_finite()).map(|v| {
                            let most = pentimento_ipc::PAINT_HEIGHT_LIMIT;
                            v.clamp(-most, most)
                        }),
                        level: material.level,
                    };
                }
                _ => {}
            }
        }
    }
    true
}

/// Take up a tool. The brush remembers erasing on its own, so saved brushes and
/// older callers agree with the strip.
pub(crate) fn select(world: &mut World, tool: PaintTool) {
    if crate::brush_presets::active(world) {
        crate::direct_uv_tool::error(world, "Finish or cancel the current stroke first.");
        return;
    }
    if let Some(mut mode) = world.get_resource_mut::<crate::PaintMode>() {
        mode.tools.select(tool);
        mode.sample_color = false;
    }
    let blend = if tool == PaintTool::Eraser {
        painting::BlendMode::Erase
    } else {
        painting::BlendMode::Normal
    };
    if let Some(mut r) = world.get_resource_mut::<crate::PaintingResource>() {
        r.set_blend_mode(blend);
    }
    #[cfg(feature = "mesh_painting")]
    if let Some(mut r) = world.get_resource_mut::<crate::MeshPaintingResource>() {
        r.set_blend_mode(blend);
    }
}

fn operate(world: &mut World, operation: &PaintOperation) -> Result<(), String> {
    #[cfg(feature = "mesh_painting")]
    if crate::direct_uv_tool::is_direct(world) {
        return operate_on_object(world, operation);
    }
    let brush = crate::direct_uv_tool::brush(world).ok_or("No brush is ready")?;
    let blend = world
        .get_resource::<crate::PaintMode>()
        .map(|m| m.tools.blend())
        .unwrap_or_default();
    let id = crate::brush_ui::active_plane_id(world).ok_or("Open a canvas first")?;
    let mut painting = world
        .get_resource_mut::<crate::PaintingResource>()
        .ok_or("Canvas painting is unavailable")?;
    let pipeline = painting
        .get_pipeline_mut(id)
        .ok_or("Paint something on the canvas first")?;
    match operation {
        PaintOperation::Clear => {
            pipeline.edit_pixels(|pixels, _, _| pixels.fill([0.0; 4]))?;
        }
        PaintOperation::FillLayer => {
            let locked = pipeline.layers.active_layer().is_some_and(|l| l.alpha_lock);
            let mut color = brush.brush_color;
            color[3] *= brush.brush_preset.opacity;
            pipeline.edit_pixels(|pixels, _, _| {
                painting::pixel_filter::fill(pixels, None, blend, locked, |_| color);
            })?;
        }
        PaintOperation::Filter { filter } => {
            pipeline.filter(engine_filter(*filter))?;
        }
        PaintOperation::FillSurface { .. } | PaintOperation::MaskSurface { .. } => {
            return Err(
                "Edge wear and similar masks need an object. Switch to 3D painting.".into(),
            );
        }
        PaintOperation::Height { .. } => {
            return Err("A canvas is flat. Switch to 3D painting to paint height.".into());
        }
        PaintOperation::Resize { .. } => {
            return Err("Add a new canvas to paint at another size.".into());
        }
    }
    Ok(())
}

/// Height of the sculpted levels above the shown one, for each texel.
#[cfg(feature = "mesh_painting")]
fn sculpted_height(
    world: &World,
    entity: Entity,
    atlas: &painting::surface_brush::SurfaceAtlas,
) -> Result<Vec<f32>, String> {
    #[cfg(feature = "sculpting")]
    if crate::sculpt_mode::has_finer_levels(world, entity) {
        return crate::sculpt_mode::finer_height(world, entity, atlas);
    }
    let _ = (world, entity, atlas);
    Err("Add levels in Sculpt, work on the fine ones, then show a lower one.".into())
}

#[cfg(feature = "mesh_painting")]
fn operate_on_object(world: &mut World, operation: &PaintOperation) -> Result<(), String> {
    use painting::uv_layers::{UvLayerOp, UvPaintTarget};
    use pentimento_ipc::PaintHeightEdit;
    let entity = world
        .get_resource::<crate::PaintMode>()
        .and_then(|p| p.direct_target)
        .ok_or("Choose an object first by painting on it")?;
    crate::paint_receivers::prepare(world, entity)?;
    crate::mesh_painting_system::sync_mesh_paint_owners(world);
    let (atlas, linear) = object_atlas(world, entity).ok_or("This object cannot store paint")?;
    let id = world
        .get::<crate::PaintableMesh>(entity)
        .ok_or("This object cannot store paint")?
        .mesh_id;
    if let PaintOperation::Resize { size } = operation {
        return crate::uv_layer_scene::resize(world, entity, *size);
    }
    let sculpted = match operation {
        PaintOperation::Height {
            edit: PaintHeightEdit::FromSculpt,
        } => sculpted_height(world, entity, &atlas)?,
        _ => Vec::new(),
    };
    let tools = &world.resource::<crate::PaintMode>().tools;
    let (blend, channels) = (tools.blend(), tools.channels().on_object(linear));
    let mut r = world.resource_mut::<crate::MeshPaintingResource>();
    let layer = r
        .uv_layers(id)
        .ok_or("This object's paint has no layers")?
        .active();
    let (layer_id, locked) = (layer.meta.id, layer.meta.alpha_lock);
    let on_mask = layer.meta.paint_target == UvPaintTarget::Mask;
    let locked = locked && !on_mask;
    let mut color = r.brush_color;
    color[3] *= r.brush_preset.opacity;
    match operation {
        PaintOperation::Clear => {
            // A mask without paint shows its whole layer.
            let empty = if on_mask { [1.0; 4] } else { [0.0; 4] };
            let all = crate::mesh_painting_system::PaintChannels::default();
            let clear = |pixels: &mut [[f32; 4]], _, _| pixels.fill(empty);
            r.fill_layer(id, BrushEffect::Erase, all, |_| 1.0, clear)?;
        }
        PaintOperation::FillLayer => {
            let fill = |pixels: &mut [[f32; 4]], _, _| {
                painting::pixel_filter::fill(pixels, None, blend, locked, |_| color);
            };
            r.fill_layer(id, BrushEffect::Paint, channels, |_| color[3], fill)?;
        }
        PaintOperation::Filter { filter } => {
            let filter = engine_filter(*filter);
            let spreads = matches!(
                filter,
                PixelFilter::Blur { .. } | PixelFilter::Sharpen { .. } | PixelFilter::Noise { .. }
            );
            // Neighbours in the texture are neighbours on the object only within
            // one chart.
            let within = spreads.then(|| painting::surface_fill::chart_coverage(&atlas));
            r.edit_layer_pixels(id, |pixels, width, height| {
                painting::pixel_filter::apply(pixels, width, height, filter, within.as_deref());
                if spreads {
                    painting::surface_fill::refresh_gutters(&atlas, pixels);
                }
            })?;
        }
        PaintOperation::FillSurface { mask } => {
            let mask = painting::surface_fill::mask_coverage(&atlas, linear, &engine_mask(mask));
            let fill = |pixels: &mut [[f32; 4]], _, _| {
                painting::pixel_filter::fill(pixels, Some(&mask), blend, locked, |_| color);
            };
            let covered = |i: usize| mask[i] * color[3];
            r.fill_layer(id, BrushEffect::Paint, channels, covered, fill)?;
        }
        PaintOperation::MaskSurface { mask } => {
            let mask = painting::surface_fill::mask_coverage(&atlas, linear, &engine_mask(mask));
            r.edit_uv_layer(id, UvLayerOp::SetMask(layer_id, mask))?;
        }
        PaintOperation::Height { edit } => {
            let scale = linear.determinant().abs().cbrt().max(f32::MIN_POSITIVE);
            r.edit_layer_height(id, |height, layer| match *edit {
                PaintHeightEdit::FromColor { height: most } if most.is_finite() => {
                    let most = most * SURFACE_BRUSH_UNIT / scale;
                    for (h, p) in height.iter_mut().zip(&layer.pixels) {
                        *h = painting::pixel_filter::encode(painting::uv_layers::uv_luminance(*p))
                            * most;
                    }
                }
                PaintHeightEdit::Scale { factor } if factor.is_finite() => {
                    height.iter_mut().for_each(|h| *h *= factor);
                }
                PaintHeightEdit::Smooth { radius } if radius.is_finite() => {
                    painting::relief::smooth(&atlas, height, radius.clamp(0.0, 256.0));
                }
                PaintHeightEdit::FromSculpt => height.copy_from_slice(&sculpted),
                PaintHeightEdit::Clear => height.fill(0.0),
                _ => {}
            })?;
        }
        PaintOperation::Resize { .. } => unreachable!("handled above"),
    }
    Ok(())
}

/// Where an object's paint lies, and how its geometry sits in the world.
#[cfg(feature = "mesh_painting")]
pub(crate) fn object_atlas(
    world: &mut World,
    entity: Entity,
) -> Option<(std::sync::Arc<painting::SurfaceAtlas>, Mat3)> {
    let painting::MeshStorageMode::UvAtlas { resolution } =
        world.get::<crate::PaintableMesh>(entity)?.storage_mode
    else {
        return None;
    };
    let mesh = world.get::<Mesh3d>(entity)?.0.id();
    let linear = world
        .get::<GlobalTransform>(entity)
        .map_or(Mat3::IDENTITY, |t| Mat3::from(t.affine().matrix3));
    world.init_resource::<crate::surface_cache::SurfaceCache>();
    let atlas = world.resource_scope(
        |world, mut cache: Mut<crate::surface_cache::SurfaceCache>| {
            cache.atlas(&world.resource_ref::<Assets<Mesh>>(), mesh, resolution)
        },
    )?;
    Some((atlas, linear))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn held_keys_and_tool_decide_what_a_press_does() {
        let mut tools = PaintTools::default();
        assert_eq!(tools.action(), PressAction::Stroke);
        for (tool, action) in [
            (PaintTool::Eraser, PressAction::Stroke),
            (PaintTool::Fill, PressAction::Fill),
            (PaintTool::Gradient, PressAction::Gradient),
            (PaintTool::Picker, PressAction::Pick),
            (PaintTool::Clone, PressAction::Stroke),
        ] {
            tools.select(tool);
            assert_eq!(tools.action(), action, "{tool:?}");
        }
        tools.keys.control = true;
        assert_eq!(tools.action(), PressAction::Source);
        tools.keys.alt = true;
        assert_eq!(tools.action(), PressAction::Pick);
    }

    #[test]
    fn a_steadied_brush_trails_the_pointer_and_ignores_shaking() {
        let mut tools = PaintTools::default();
        assert_eq!(tools.steady(Vec2::ZERO), Vec2::ZERO);
        assert_eq!(tools.steady(Vec2::new(5.0, 1.0)), Vec2::new(5.0, 1.0));
        tools.settings.stabilizer = 0.5;
        tools.trail = Some(Vec2::ZERO);
        // Shaking within the string's length moves nothing.
        assert_eq!(tools.steady(Vec2::new(10.0, -20.0)), Vec2::ZERO);
        let at = tools.steady(Vec2::new(100.0, 0.0));
        assert!((at - Vec2::new(55.0, 0.0)).length() < 1e-4, "{at}");
    }

    #[test]
    fn every_contract_choice_reaches_the_engine_and_back() {
        for mode in UvLayerBlendMode::ALL {
            assert_eq!(wire_blend(engine_blend(mode)), mode);
        }
        let mut preset = painting::BrushPreset::default();
        for tip in PaintTip::ALL {
            let sent = PaintDynamics {
                tip,
                flow: 0.4,
                angle: 30.0,
                scatter: 1.5,
                pressure_size: false,
                grain: 0.3,
                ..default()
            };
            set_dynamics(&mut preset, &sent);
            assert_eq!(wire_dynamics(&preset), sent);
        }
        set_dynamics(&mut preset, &PaintDynamics::default());
        assert!(preset.min_size < preset.max_size);
    }
}
