//! Brush settings shared by the user interface, shortcuts and saved brushes.

use super::{BrushAdjustMode, SculptEvent, SculptState, SculptingData};
use crate::OutboundUiMessages;
use bevy::prelude::*;
use pentimento_ipc::{
    BevyToUi, SculptAlpha, SculptBrushSettings, SculptCommand, SculptDetail, SculptFalloff,
    SculptTool,
};
use sculpting::{
    Alpha, BrushPreset, DeformationType, FalloffCurve, SculptingPipeline, TessellationConfig,
    TessellationMode,
};

pub(super) const RADIUS_RANGE: std::ops::RangeInclusive<f32> = 0.01..=10.0;
/// Distance between dabs as a share of the brush diameter.
const SPACING_RANGE: std::ops::RangeInclusive<f32> = 0.02..=2.0;
const PIXEL_RANGE: std::ops::RangeInclusive<f32> = 1.0..=100.0;
const LENGTH_RANGE: std::ops::RangeInclusive<f32> = 1e-4..=10.0;

/// Settings that every tool has for itself. The radius is shared.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct ToolSettings {
    strength: f32,
    hardness: f32,
    autosmooth: Option<f32>,
    falloff: FalloffCurve,
    /// Distance between dabs as a share of the brush radius.
    spacing: f32,
}

impl ToolSettings {
    fn of(tool: DeformationType) -> Self {
        let preset = BrushPreset::of(tool);
        Self {
            strength: preset.strength,
            hardness: preset.hardness,
            autosmooth: None,
            falloff: preset.falloff,
            spacing: preset.spacing,
        }
    }
}

impl SculptState {
    fn settings(&self) -> ToolSettings {
        ToolSettings {
            strength: self.brush_strength,
            hardness: self.brush_hardness,
            autosmooth: self.brush_autosmooth,
            falloff: self.brush_falloff,
            spacing: self.brush_spacing,
        }
    }

    fn use_settings(&mut self, settings: ToolSettings) {
        self.brush_strength = settings.strength;
        self.brush_hardness = settings.hardness;
        self.brush_autosmooth = settings.autosmooth;
        self.brush_falloff = settings.falloff;
        self.brush_spacing = settings.spacing;
    }

    /// Take up another tool with the settings it had when it was last used.
    pub(super) fn select_tool(&mut self, tool: DeformationType) {
        if tool == self.deformation_type {
            return;
        }
        let own = self.settings();
        self.remembered.insert(self.deformation_type as u8, own);
        let known = self.remembered.get(&(tool as u8)).copied();
        self.use_settings(known.unwrap_or_else(|| ToolSettings::of(tool)));
        self.deformation_type = tool;
    }

    pub(super) fn set_detail(&mut self, detail: SculptDetail) {
        self.detail = detail;
        self.tessellation_config = tessellation(detail);
    }
}

/// Changing the radius or the strength with the F key: the pointer is a slider.
impl SculptState {
    fn adjusted(&mut self) -> Option<&mut f32> {
        match self.adjust_mode {
            BrushAdjustMode::None => None,
            BrushAdjustMode::Radius => Some(&mut self.brush_radius),
            BrushAdjustMode::Strength => Some(&mut self.brush_strength),
        }
    }

    pub(super) fn begin_adjust(&mut self, mode: BrushAdjustMode, cursor: Option<Vec2>) {
        self.adjust_mode = mode;
        self.adjust_start_cursor = cursor;
        self.adjust_start_value = self.adjusted().map_or(0.0, |value| *value);
    }

    pub(super) fn adjust_to(&mut self, cursor: Vec2) {
        let Some(from) = self.adjust_start_cursor else {
            return;
        };
        let (start, turn) = (self.adjust_start_value, (cursor.x - from.x) / 200.0);
        let mode = self.adjust_mode;
        if let Some(value) = self.adjusted() {
            *value = match mode {
                // 200 pixels double the radius or add the full strength.
                BrushAdjustMode::Radius => {
                    (start * turn.exp2()).clamp(*RADIUS_RANGE.start(), *RADIUS_RANGE.end())
                }
                _ => (start + turn).clamp(0.0, 1.0),
            };
        }
    }

    pub(super) fn end_adjust(&mut self) {
        self.adjust_mode = BrushAdjustMode::None;
        self.adjust_start_cursor = None;
    }

    pub(super) fn cancel_adjust(&mut self) {
        let start = self.adjust_start_value;
        if let Some(value) = self.adjusted() {
            *value = start;
        }
        self.end_adjust();
    }
}

fn tessellation(detail: SculptDetail) -> TessellationConfig {
    let base = TessellationConfig::default();
    match detail {
        SculptDetail::Fixed => base,
        SculptDetail::Screen { pixels } => TessellationConfig {
            mode: TessellationMode::ScreenSpace,
            target_pixels: pixels,
            ..base
        },
        SculptDetail::Constant { size } => TessellationConfig {
            mode: TessellationMode::Constant,
            target_length: size,
            ..base
        },
    }
}

fn shelf_tool(tool: DeformationType) -> SculptTool {
    match tool {
        DeformationType::Push => SculptTool::Push,
        DeformationType::Pull => SculptTool::Pull,
        DeformationType::Grab => SculptTool::Grab,
        DeformationType::Smooth => SculptTool::Smooth,
        DeformationType::Flatten => SculptTool::Flatten,
        DeformationType::Inflate => SculptTool::Inflate,
        DeformationType::Pinch => SculptTool::Pinch,
        DeformationType::Crease => SculptTool::Crease,
        DeformationType::DrawSharp => SculptTool::DrawSharp,
        DeformationType::Clay => SculptTool::Clay,
        DeformationType::ClayStrips => SculptTool::ClayStrips,
        DeformationType::Layer => SculptTool::Layer,
        DeformationType::Blob => SculptTool::Blob,
        DeformationType::Fill => SculptTool::Fill,
        DeformationType::Scrape => SculptTool::Scrape,
        DeformationType::ElasticGrab => SculptTool::ElasticGrab,
        DeformationType::SnakeHook => SculptTool::SnakeHook,
        DeformationType::Thumb => SculptTool::Thumb,
        DeformationType::Nudge => SculptTool::Nudge,
        DeformationType::Twist => SculptTool::Twist,
        DeformationType::Mask => SculptTool::Mask,
    }
}

fn engine_tool(tool: SculptTool) -> DeformationType {
    let tools = DeformationType::ALL.into_iter();
    let mut tools = tools.filter(|&engine| shelf_tool(engine) == tool);
    tools.next().expect("every shelf tool has an engine tool")
}

fn engine_falloff(falloff: SculptFalloff) -> FalloffCurve {
    match falloff {
        SculptFalloff::Linear => FalloffCurve::Linear,
        SculptFalloff::Smooth => FalloffCurve::Smooth,
        SculptFalloff::Sharp => FalloffCurve::Sharp,
        SculptFalloff::Constant => FalloffCurve::Constant,
        SculptFalloff::Sphere => FalloffCurve::Sphere,
    }
}

fn engine_alpha(alpha: SculptAlpha) -> Alpha {
    match alpha {
        SculptAlpha::None => Alpha::None,
        SculptAlpha::Noise => Alpha::Noise,
        SculptAlpha::Pores => Alpha::Pores,
        SculptAlpha::Scales => Alpha::Scales,
        SculptAlpha::Cracks => Alpha::Cracks,
        SculptAlpha::Fabric => Alpha::Fabric,
        SculptAlpha::Bark => Alpha::Bark,
    }
}

/// Keep UI and keyboard paths backed by the same brush state.
pub(crate) fn sculpt_snapshot(state: &SculptState) -> SculptBrushSettings {
    SculptBrushSettings {
        tool: shelf_tool(state.deformation_type),
        radius: state.brush_radius,
        strength: state.brush_strength,
        hardness: state.brush_hardness,
        autosmooth: configured_sculpt_preset(state).autosmooth,
        falloff: match state.brush_falloff {
            FalloffCurve::Linear => SculptFalloff::Linear,
            FalloffCurve::Smooth => SculptFalloff::Smooth,
            FalloffCurve::Sharp => SculptFalloff::Sharp,
            FalloffCurve::Constant => SculptFalloff::Constant,
            FalloffCurve::Sphere => SculptFalloff::Sphere,
        },
        spacing: state.brush_spacing * 0.5,
        subtract: state.subtract,
        symmetry: state.symmetry,
        stabilizer: state.stabilizer,
        front_faces_only: state.front_faces_only,
        pressure_size: state.pressure_size,
        pressure_strength: state.pressure_strength,
        alpha: state.alpha,
        detail: state.detail,
        shading: state.shading,
        wireframe: state.wireframe,
        painted_height: state.painted_height,
    }
}

/// Whether two settings describe the same brush, whatever the view, the symmetry
/// and the density of the mesh are set to.
pub(crate) fn same_brush(a: &SculptBrushSettings, b: &SculptBrushSettings) -> bool {
    let own = |settings: &SculptBrushSettings| SculptBrushSettings {
        symmetry: b.symmetry,
        detail: b.detail,
        shading: b.shading,
        wireframe: b.wireframe,
        painted_height: b.painted_height,
        stabilizer: b.stabilizer,
        ..settings.clone()
    };
    own(a) == *b
}

pub(super) fn configured_sculpt_preset(state: &SculptState) -> BrushPreset {
    let builtin = BrushPreset::of(state.deformation_type);
    BrushPreset {
        radius: state.brush_radius,
        strength: state.brush_strength,
        hardness: state.brush_hardness,
        falloff: state.brush_falloff,
        // Anchored tools follow the cursor itself, without dabs or their smoothing.
        spacing: match state.deformation_type.is_anchored() {
            true => 0.0,
            false => state.brush_spacing,
        },
        autosmooth: match state.deformation_type.is_anchored() {
            true => 0.0,
            false => state.brush_autosmooth.unwrap_or(builtin.autosmooth),
        },
        pressure_affects_radius: state.pressure_size,
        pressure_affects_strength: state.pressure_strength,
        front_faces_only: state.front_faces_only,
        alpha: engine_alpha(state.alpha),
        ..builtin
    }
}

/// Give the pipeline the current brush. An active stroke keeps its own.
pub(super) fn configure_brush(state: &SculptState, pipeline: &mut SculptingPipeline) {
    if !pipeline.is_stroke_active() {
        pipeline.set_brush_preset(configured_sculpt_preset(state));
        pipeline.brush_engine.symmetry = state.symmetry;
    }
}

/// Give the pipeline the current rules for the density of the mesh.
pub(super) fn configure_detail(state: &SculptState, pipeline: &mut SculptingPipeline) {
    pipeline.config.tessellation_enabled = state.detail != SculptDetail::Fixed;
    pipeline.config.tessellation_config = state.tessellation_config.clone();
}

/// State with saved settings, or an error if they are damaged.
fn state_from_saved(
    settings: &SculptBrushSettings,
    autosmooth_override: Option<f32>,
) -> Result<SculptState, String> {
    let unit = |value: f32| (0.0..=1.0).contains(&value);
    let detail = match settings.detail {
        SculptDetail::Fixed => true,
        SculptDetail::Screen { pixels } => PIXEL_RANGE.contains(&pixels),
        SculptDetail::Constant { size } => LENGTH_RANGE.contains(&size),
    };
    let tool = engine_tool(settings.tool);
    let spacing = match tool.is_anchored() {
        true => 0.0,
        false => settings.spacing,
    };
    if !RADIUS_RANGE.contains(&settings.radius)
        || !unit(settings.strength)
        || !unit(settings.hardness)
        || !unit(settings.autosmooth)
        || !autosmooth_override.is_none_or(unit)
        || !unit(settings.stabilizer)
        || !(spacing == 0.0 || SPACING_RANGE.contains(&spacing))
        || !detail
    {
        return Err("The saved sculpt brush has settings out of range.".into());
    }
    let mut state = SculptState {
        deformation_type: tool,
        brush_radius: settings.radius,
        brush_strength: settings.strength,
        brush_hardness: settings.hardness,
        brush_autosmooth: autosmooth_override,
        brush_falloff: engine_falloff(settings.falloff),
        brush_spacing: spacing * 2.0,
        subtract: settings.subtract,
        symmetry: settings.symmetry,
        stabilizer: settings.stabilizer,
        front_faces_only: settings.front_faces_only,
        pressure_size: settings.pressure_size,
        pressure_strength: settings.pressure_strength,
        alpha: settings.alpha,
        shading: settings.shading,
        wireframe: settings.wireframe,
        painted_height: settings.painted_height,
        ..Default::default()
    };
    state.set_detail(settings.detail);
    if sculpt_snapshot(&state).autosmooth != settings.autosmooth {
        return Err("The saved sculpt brush disagrees with its effective tool settings.".into());
    }
    Ok(state)
}

/// Check saved settings.
pub(crate) fn preset_from_saved_settings(
    settings: &SculptBrushSettings,
    autosmooth_override: Option<f32>,
) -> Result<BrushPreset, String> {
    state_from_saved(settings, autosmooth_override).map(|state| configured_sculpt_preset(&state))
}

/// Take up saved settings. A saved brush leaves the view, the symmetry and the
/// density of the mesh alone; a project brings all of them.
pub(crate) fn restore_saved_brush(
    world: &mut World,
    settings: &SculptBrushSettings,
    autosmooth_override: Option<f32>,
    whole_project: bool,
) -> Result<(), String> {
    if crate::brush_presets::active(world) {
        return Err("Finish or cancel the active stroke before restoring a sculpt brush.".into());
    }
    let saved = state_from_saved(settings, autosmooth_override)?;
    let mut state = world
        .get_resource_mut::<SculptState>()
        .ok_or("Sculpt brushes are unavailable.")?;
    state.select_tool(saved.deformation_type);
    state.use_settings(saved.settings());
    state.brush_radius = saved.brush_radius;
    state.subtract = saved.subtract;
    state.front_faces_only = saved.front_faces_only;
    state.pressure_size = saved.pressure_size;
    state.pressure_strength = saved.pressure_strength;
    state.alpha = saved.alpha;
    if whole_project {
        state.remembered.clear();
        state.symmetry = saved.symmetry;
        state.stabilizer = saved.stabilizer;
        state.shading = saved.shading;
        state.wireframe = saved.wireframe;
        state.painted_height = saved.painted_height;
        state.set_detail(saved.detail);
        update_pipeline(world, configure_detail);
    }
    update_pipeline(world, configure_brush);
    Ok(())
}

fn update_pipeline(world: &mut World, configure: fn(&SculptState, &mut SculptingPipeline)) {
    world.resource_scope(|world, state: Mut<SculptState>| {
        let data = world.get_resource_mut::<SculptingData>();
        if let Some(pipeline) = data.and_then(|data| data.into_inner().pipeline.as_mut()) {
            configure(&state, pipeline);
        }
    });
}

pub(crate) fn apply_sculpt_command(world: &mut World, command: &SculptCommand) {
    let is_for_surface = matches!(
        command,
        SculptCommand::Undo
            | SculptCommand::Redo
            | SculptCommand::Operation { .. }
            | SculptCommand::Flow { .. }
            | SculptCommand::Level { .. }
    );
    if is_for_surface && super::passage::holds(world, command) {
        return;
    }
    let Some(mut state) = world.get_resource_mut::<SculptState>() else {
        return;
    };
    let stroking = state.current_stroke_id.is_some();
    let in_range = |value: f32, range: &std::ops::RangeInclusive<f32>| {
        value
            .is_finite()
            .then(|| value.clamp(*range.start(), *range.end()))
    };
    let unit = |value: f32| in_range(value, &(0.0..=1.0));
    match *command {
        SculptCommand::Undo | SculptCommand::Redo => {
            let event = match command {
                SculptCommand::Undo => SculptEvent::Undo,
                _ => SculptEvent::Redo,
            };
            if state.active {
                world.write_message(event);
            }
            return;
        }
        SculptCommand::Operation { operation } => {
            super::operations::start(world, operation);
            return;
        }
        SculptCommand::Flow { command } => {
            super::operations::apply_flow_command(world, command);
            return;
        }
        SculptCommand::Preview { command } => {
            super::preview::apply_preview_command(world, command);
            return;
        }
        SculptCommand::Level { change } => {
            super::operations::change_level(world, change);
            return;
        }
        SculptCommand::SetAutoSmooth { .. } if stroking || state.deformation_type.is_anchored() => {
            let message = match stroking {
                true => "Finish or cancel the active sculpt stroke before changing auto smoothing.",
                false => {
                    "Auto smoothing applies to stamped sculpt brushes; this tool stays continuous."
                }
            };
            if let Some(mut outbound) = world.get_resource_mut::<OutboundUiMessages>() {
                outbound.send(BevyToUi::Error {
                    code: "sculpt_autosmooth_unavailable".into(),
                    message: message.into(),
                });
            }
            return;
        }
        SculptCommand::SetTool { tool } => {
            state.select_tool(engine_tool(tool));
            // Choosing a tool means going on with it.
            if !stroking && let Some(mut data) = world.get_resource_mut::<SculptingData>() {
                data.guides.set_drawing(false);
            }
        }
        SculptCommand::ResetTool => {
            let tool = state.deformation_type;
            state.use_settings(ToolSettings::of(tool));
        }
        SculptCommand::SetRadius { radius } => {
            state.brush_radius = in_range(radius, &RADIUS_RANGE).unwrap_or(state.brush_radius);
        }
        SculptCommand::SetStrength { strength } => {
            state.brush_strength = unit(strength).unwrap_or(state.brush_strength);
        }
        SculptCommand::SetHardness { hardness } => {
            state.brush_hardness = unit(hardness).unwrap_or(state.brush_hardness);
        }
        SculptCommand::SetAutoSmooth { amount } => {
            state.brush_autosmooth = unit(amount).or(state.brush_autosmooth);
        }
        SculptCommand::SetFalloff { falloff } => state.brush_falloff = engine_falloff(falloff),
        SculptCommand::SetSpacing { spacing } => {
            let spacing = in_range(spacing, &SPACING_RANGE).map(|spacing| spacing * 2.0);
            state.brush_spacing = spacing.unwrap_or(state.brush_spacing);
        }
        SculptCommand::SetSubtract { subtract } => state.subtract = subtract,
        SculptCommand::SetSymmetry { axes } => state.symmetry = axes,
        SculptCommand::SetStabilizer { amount } => {
            state.stabilizer = unit(amount).unwrap_or(state.stabilizer);
        }
        SculptCommand::SetFrontFacesOnly { enabled } => state.front_faces_only = enabled,
        SculptCommand::SetPressure { size, strength } => {
            state.pressure_size = size;
            state.pressure_strength = strength;
        }
        SculptCommand::SetAlpha { alpha } => state.alpha = alpha,
        SculptCommand::SetDetail { detail } => {
            let detail = match detail {
                SculptDetail::Fixed => Some(detail),
                SculptDetail::Screen { pixels } => {
                    in_range(pixels, &PIXEL_RANGE).map(|pixels| SculptDetail::Screen { pixels })
                }
                SculptDetail::Constant { size } => {
                    in_range(size, &LENGTH_RANGE).map(|size| SculptDetail::Constant { size })
                }
            };
            if let Some(detail) = detail {
                state.set_detail(detail);
                update_pipeline(world, configure_detail);
            }
            return;
        }
        SculptCommand::SetShading { shading } => state.shading = shading,
        SculptCommand::SetWireframe { visible } => state.wireframe = visible,
        SculptCommand::SetPaintedHeight { visible } => state.painted_height = visible,
        // Handled by the store of saved brushes.
        SculptCommand::SaveBrushPreset { .. } | SculptCommand::SelectSavedBrushPreset { .. } => {
            return;
        }
    }
    update_pipeline(world, configure_brush);
    if matches!(command, SculptCommand::SetRadius { .. })
        && std::env::var_os("PENTIMENTO_NATIVE_DIAGNOSTICS").is_some()
    {
        let radius = world.resource::<SculptState>().brush_radius;
        let configured = world
            .get_resource::<SculptingData>()
            .and_then(|data| data.pipeline.as_ref())
            .map(|pipeline| pipeline.brush_preset().radius);
        info!("Sculpt radius accepted: value={radius} pipeline={configured:?}");
    }
}

/// Tool letters, [ ] for the radius, and Page Up and Page Down for the detail level
/// while sculpting.
pub(super) fn handle_sculpt_shortcuts(world: &mut World) {
    if crate::frontend_input::native_scene_managed(world) {
        return;
    }
    let blocked = world.get_resource::<crate::FrontendInputBlockState>();
    let blocked = blocked.is_some_and(|blocks| blocks.blocks_keyboard());
    let Some(keys) = world.get_resource::<ButtonInput<KeyCode>>() else {
        return;
    };
    let modified = [
        [KeyCode::ControlLeft, KeyCode::ControlRight],
        [KeyCode::ShiftLeft, KeyCode::ShiftRight],
        [KeyCode::AltLeft, KeyCode::AltRight],
        [KeyCode::SuperLeft, KeyCode::SuperRight],
    ]
    .into_iter()
    .any(|either| super::input::held(keys, either));
    if blocked || modified {
        return;
    }
    let command = keys
        .get_just_pressed()
        .find_map(|&key| shortcut(world, key));
    if let Some(command) = command {
        apply_sculpt_command(world, &command);
    }
}

pub(super) fn shortcut(world: &World, key: KeyCode) -> Option<SculptCommand> {
    // A running stroke keeps its own settings. These are for the next one.
    let state = world
        .get_resource::<SculptState>()
        .filter(|s| s.active && s.adjust_mode == BrushAdjustMode::None)?;
    let radius = state.brush_radius;
    match key {
        KeyCode::BracketLeft => Some(SculptCommand::SetRadius {
            radius: radius / 1.15,
        }),
        KeyCode::BracketRight => Some(SculptCommand::SetRadius {
            radius: radius * 1.15,
        }),
        KeyCode::PageUp => super::operations::next_level(world, true),
        KeyCode::PageDown => super::operations::next_level(world, false),
        key => shortcut_tool(key).map(|tool| SculptCommand::SetTool { tool }),
    }
}

/// The tool whose letter is on a key.
fn shortcut_tool(key: KeyCode) -> Option<SculptTool> {
    // Letter keys are named "KeyA" to "KeyZ".
    let name = format!("{key:?}");
    let letter = name.strip_prefix("Key")?;
    let mut tools = SculptTool::SHELF.into_iter();
    tools.find(|tool| tool.info().shortcut.as_deref() == Some(letter))
}
