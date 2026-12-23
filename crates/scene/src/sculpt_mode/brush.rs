//! Brush settings shared by the user interface, shortcuts and saved brushes.

use super::{SculptEvent, SculptState, SculptingData};
use crate::OutboundUiMessages;
use bevy::prelude::*;
use pentimento_ipc::{BevyToUi, SculptBrushSettings, SculptCommand, SculptFalloff, SculptTool};
use sculpting::{BrushPreset, DeformationType, FalloffCurve};

/// Keep UI and keyboard paths backed by the same brush state.
pub(crate) fn sculpt_snapshot(state: &SculptState) -> SculptBrushSettings {
    SculptBrushSettings {
        tool: match state.deformation_type {
            DeformationType::Push => SculptTool::Push,
            DeformationType::Pull => SculptTool::Pull,
            DeformationType::Grab => SculptTool::Grab,
            DeformationType::Smooth => SculptTool::Smooth,
            DeformationType::Flatten => SculptTool::Flatten,
            DeformationType::Inflate => SculptTool::Inflate,
            DeformationType::Pinch => SculptTool::Pinch,
            DeformationType::Crease => SculptTool::Crease,
        },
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
        spacing: configured_sculpt_preset(state).spacing,
        subtract: false,
        symmetry: [false; 3],
        stabilizer: 0.0,
        front_faces_only: false,
        pressure_size: false,
        pressure_strength: true,
        alpha: Default::default(),
        detail: Default::default(),
        shading: Default::default(),
        wireframe: false,
    }
}

/// Engine tool of a shelf tool; None while the engine lacks it.
fn engine_tool(tool: SculptTool) -> Option<DeformationType> {
    Some(match tool {
        SculptTool::Push => DeformationType::Push,
        SculptTool::Pull => DeformationType::Pull,
        SculptTool::Grab => DeformationType::Grab,
        SculptTool::Smooth => DeformationType::Smooth,
        SculptTool::Flatten => DeformationType::Flatten,
        SculptTool::Inflate => DeformationType::Inflate,
        SculptTool::Pinch => DeformationType::Pinch,
        SculptTool::Crease => DeformationType::Crease,
        _ => return None,
    })
}

fn sculpt_preset(tool: DeformationType) -> BrushPreset {
    match tool {
        DeformationType::Push => BrushPreset::push(),
        DeformationType::Pull => BrushPreset::pull(),
        DeformationType::Grab => BrushPreset::grab(),
        DeformationType::Smooth => BrushPreset::smooth(),
        DeformationType::Flatten => BrushPreset::flatten(),
        DeformationType::Inflate => BrushPreset::inflate(),
        DeformationType::Pinch => BrushPreset::pinch(),
        DeformationType::Crease => BrushPreset::crease(),
    }
}

pub(super) fn configured_sculpt_preset(state: &SculptState) -> BrushPreset {
    let mut preset = sculpt_preset(state.deformation_type);
    preset.radius = state.brush_radius;
    preset.strength = state.brush_strength;
    preset.hardness = state.brush_hardness;
    preset.falloff = state.brush_falloff;
    // Grab's continuous deformation bypasses stamped-dab smoothing.
    if state.deformation_type != DeformationType::Grab {
        if let Some(amount) = state.brush_autosmooth {
            preset.autosmooth = amount;
        }
    }
    preset
}

pub(crate) fn preset_from_saved_settings(
    settings: &SculptBrushSettings,
    autosmooth_override: Option<f32>,
) -> Result<BrushPreset, String> {
    let mut candidate = SculptState::default();
    candidate.deformation_type =
        engine_tool(settings.tool).ok_or("This sculpt tool is unavailable.")?;
    candidate.brush_radius = settings.radius;
    candidate.brush_strength = settings.strength;
    candidate.brush_hardness = settings.hardness;
    candidate.brush_autosmooth = autosmooth_override;
    candidate.brush_falloff = match settings.falloff {
        SculptFalloff::Linear => FalloffCurve::Linear,
        SculptFalloff::Smooth => FalloffCurve::Smooth,
        SculptFalloff::Sharp => FalloffCurve::Sharp,
        SculptFalloff::Constant => FalloffCurve::Constant,
        SculptFalloff::Sphere => FalloffCurve::Sphere,
    };
    if sculpt_snapshot(&candidate).autosmooth != settings.autosmooth {
        return Err("The saved sculpt brush disagrees with its effective tool settings.".into());
    }
    Ok(configured_sculpt_preset(&candidate))
}

pub(crate) fn restore_saved_brush(
    world: &mut World,
    settings: &SculptBrushSettings,
    autosmooth_override: Option<f32>,
) -> Result<(), String> {
    if crate::brush_presets::active(world) {
        return Err("Finish or cancel the active stroke before restoring a sculpt brush.".into());
    }
    let preset = preset_from_saved_settings(settings, autosmooth_override)?;
    let mut state = world
        .get_resource_mut::<SculptState>()
        .ok_or("Sculpt brushes are unavailable.")?;
    state.deformation_type = preset.deformation_type;
    state.brush_radius = preset.radius;
    state.brush_strength = preset.strength;
    state.brush_hardness = preset.hardness;
    state.brush_autosmooth = autosmooth_override;
    state.brush_falloff = preset.falloff;
    if let Some(mut data) = world.get_resource_mut::<SculptingData>() {
        if let Some(pipeline) = data.pipeline.as_mut() {
            pipeline.set_brush_preset(preset);
        }
    }
    Ok(())
}

pub(crate) fn apply_sculpt_command(world: &mut World, command: &SculptCommand) {
    if matches!(command, SculptCommand::SetAutoSmooth { .. }) {
        let active_stroke = world
            .get_resource::<SculptState>()
            .is_some_and(|state| state.current_stroke_id.is_some())
            || world
                .get_resource::<SculptingData>()
                .and_then(|data| data.pipeline.as_ref())
                .is_some_and(|pipeline| pipeline.is_stroke_active());
        let grab = world
            .get_resource::<SculptState>()
            .is_some_and(|state| state.deformation_type == DeformationType::Grab);
        if active_stroke || grab {
            if let Some(mut outbound) = world.get_resource_mut::<OutboundUiMessages>() {
                outbound.send(BevyToUi::Error {
                    code: "sculpt_autosmooth_unavailable".into(),
                    message: if active_stroke {
                        "Finish or cancel the active sculpt stroke before changing auto smoothing."
                    } else {
                        "Auto smoothing applies to stamped sculpt brushes; Grab stays continuous."
                    }
                    .into(),
                });
            }
            return;
        }
    }
    if matches!(command, SculptCommand::Undo | SculptCommand::Redo) {
        if world
            .get_resource::<SculptState>()
            .is_some_and(|state| state.active)
        {
            if let Some(mut events) =
                world.get_resource_mut::<bevy::ecs::message::Messages<SculptEvent>>()
            {
                events.write(if matches!(command, SculptCommand::Undo) {
                    SculptEvent::Undo
                } else {
                    SculptEvent::Redo
                });
            }
        }
        return;
    }
    let Some(mut state) = world.get_resource_mut::<SculptState>() else {
        return;
    };
    match command {
        SculptCommand::SetTool { tool } => {
            state.deformation_type = match engine_tool(*tool) {
                Some(tool) => tool,
                None => return,
            }
        }
        SculptCommand::SetRadius { radius } if radius.is_finite() => {
            state.brush_radius = radius.clamp(0.01, 10.0)
        }
        SculptCommand::SetStrength { strength } if strength.is_finite() => {
            state.brush_strength = strength.clamp(0.0, 1.0)
        }
        SculptCommand::SetHardness { hardness } if hardness.is_finite() => {
            state.brush_hardness = hardness.clamp(0.0, 1.0)
        }
        SculptCommand::SetAutoSmooth { amount } if amount.is_finite() => {
            state.brush_autosmooth = Some(amount.clamp(0.0, 1.0));
        }
        SculptCommand::SetFalloff { falloff } => {
            state.brush_falloff = match falloff {
                SculptFalloff::Linear => FalloffCurve::Linear,
                SculptFalloff::Smooth => FalloffCurve::Smooth,
                SculptFalloff::Sharp => FalloffCurve::Sharp,
                SculptFalloff::Constant => FalloffCurve::Constant,
                SculptFalloff::Sphere => FalloffCurve::Sphere,
            }
        }
        _ => return,
    }
    // Tool-specific engine behavior (e.g. continuous Grab) is preserved, while the
    // user's radius/strength/hardness/falloff survive tool and mode switches.
    let preset = configured_sculpt_preset(&state);
    if let Some(mut data) = world.get_resource_mut::<SculptingData>() {
        if let Some(pipeline) = data.pipeline.as_mut() {
            pipeline.set_brush_preset(preset);
        }
    }
    if matches!(command, SculptCommand::SetRadius { .. })
        && std::env::var_os("PENTIMENTO_NATIVE_DIAGNOSTICS").is_some()
    {
        let radius = world.resource::<SculptState>().brush_radius;
        let pipeline_radius = world
            .get_resource::<SculptingData>()
            .and_then(|data| data.pipeline.as_ref())
            .map(|pipeline| pipeline.brush_preset().radius);
        info!(
            "Sculpt radius accepted: value={} pipeline={:?}",
            radius, pipeline_radius
        );
    }
}
