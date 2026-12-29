//! One stack of layers to show, whether it belongs to a canvas or to an object.
use crate::NativeUiState;
use pentimento_ipc::{
    LiveLayerCommand, LiveLayerInfo, PaintCommand, PaintTarget, UvLayerBlendMode, UvLayerCommand,
    UvLayerPaintTarget,
};

#[derive(Debug, Clone, PartialEq)]
pub struct LayerRow {
    pub id: u32,
    pub name: String,
    pub visible: bool,
    pub opacity: f32,
    pub active: bool,
    pub blend: UvLayerBlendMode,
    pub locked: bool,
    pub alpha_locked: bool,
    /// Only layers of an object have one.
    pub mask: Option<LayerMask>,
    /// Present when something fills the layer or its mask by itself.
    pub live: Option<LiveLayerInfo>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LayerMask {
    pub enabled: bool,
    /// Strokes go to the mask instead of the color.
    pub painting: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub enum LayerEdit {
    Select,
    Duplicate,
    Delete,
    MergeDown,
    Rename(String),
    Visible(bool),
    Opacity(f32),
    Lock(bool),
    AlphaLock(bool),
    Blend(UvLayerBlendMode),
    /// New place, counted from the bottom.
    MoveTo(usize),
    AddMask,
    RemoveMask,
    MaskEnabled(bool),
    PaintMask(bool),
    /// Turn a live layer into ordinary paint.
    Bake,
}

/// Top layer first, as painters read a stack.
pub fn layer_rows(state: &NativeUiState) -> Vec<LayerRow> {
    let Some(paint) = &state.paint else {
        return Vec::new();
    };
    if paint.target.mode == PaintTarget::DirectUv {
        // An object already reports its top layer first.
        let layers = paint.target.uv_layers.iter().flat_map(|s| &s.layers);
        return layers
            .map(|l| LayerRow {
                id: l.id,
                name: l.name.clone(),
                visible: l.visible,
                opacity: l.opacity,
                active: l.is_active,
                blend: l.blend_mode,
                locked: l.locked,
                alpha_locked: l.alpha_locked,
                mask: l.has_mask.then_some(LayerMask {
                    enabled: l.mask_enabled,
                    painting: l.paint_target == UvLayerPaintTarget::Mask,
                }),
                live: l.live,
            })
            .collect();
    }
    let layers = state.layers.iter().rev();
    layers
        .map(|l| LayerRow {
            id: l.id,
            name: l.name.clone(),
            visible: l.visible,
            opacity: l.opacity,
            active: l.is_active,
            blend: l.blend_mode,
            locked: l.locked,
            alpha_locked: l.alpha_locked,
            mask: None,
            live: None,
        })
        .collect()
}

pub fn add_layer(on_object: bool) -> PaintCommand {
    let name = String::new();
    if on_object {
        PaintCommand::UvLayers {
            command: UvLayerCommand::Create { name },
        }
    } else {
        PaintCommand::AddLayer { name }
    }
}

/// A new layer filled by one of the materials to start from.
pub fn add_material(key: &str) -> PaintCommand {
    let command = LiveLayerCommand::CreateMaterial {
        material: key.into(),
    };
    PaintCommand::UvLayers {
        command: UvLayerCommand::Live { command },
    }
}

/// The command for an edit; none when a canvas layer has no such thing.
pub fn layer_command(on_object: bool, layer_id: u32, edit: LayerEdit) -> Option<PaintCommand> {
    if on_object {
        let command = object_command(layer_id, edit);
        return Some(PaintCommand::UvLayers { command });
    }
    Some(match edit {
        LayerEdit::Select => PaintCommand::SetActiveLayer { layer_id },
        LayerEdit::Duplicate => PaintCommand::DuplicateLayer { layer_id },
        LayerEdit::Delete => PaintCommand::RemoveLayer { layer_id },
        LayerEdit::MergeDown => PaintCommand::MergeLayerDown { layer_id },
        LayerEdit::Rename(name) => PaintCommand::RenameLayer { layer_id, name },
        LayerEdit::Visible(visible) => PaintCommand::SetLayerVisibility { layer_id, visible },
        LayerEdit::Opacity(opacity) => PaintCommand::SetLayerOpacity { layer_id, opacity },
        LayerEdit::Lock(locked) => PaintCommand::SetLayerLock { layer_id, locked },
        LayerEdit::AlphaLock(locked) => PaintCommand::SetLayerAlphaLock { layer_id, locked },
        LayerEdit::Blend(mode) => PaintCommand::SetLayerBlend { layer_id, mode },
        LayerEdit::MoveTo(index) => PaintCommand::ReorderLayer {
            layer_id,
            new_index: index as u32,
        },
        LayerEdit::AddMask
        | LayerEdit::RemoveMask
        | LayerEdit::MaskEnabled(_)
        | LayerEdit::PaintMask(_)
        | LayerEdit::Bake => return None,
    })
}

fn object_command(layer_id: u32, edit: LayerEdit) -> UvLayerCommand {
    match edit {
        LayerEdit::Select => UvLayerCommand::Select { layer_id },
        LayerEdit::Duplicate => UvLayerCommand::Duplicate { layer_id },
        LayerEdit::Delete => UvLayerCommand::Delete { layer_id },
        LayerEdit::MergeDown => UvLayerCommand::MergeDown { layer_id },
        LayerEdit::Rename(name) => UvLayerCommand::Rename { layer_id, name },
        LayerEdit::Visible(visible) => UvLayerCommand::Visible { layer_id, visible },
        LayerEdit::Opacity(opacity) => UvLayerCommand::Opacity { layer_id, opacity },
        LayerEdit::Lock(locked) => UvLayerCommand::Lock { layer_id, locked },
        LayerEdit::AlphaLock(locked) => UvLayerCommand::AlphaLock { layer_id, locked },
        LayerEdit::Blend(mode) => UvLayerCommand::BlendMode { layer_id, mode },
        LayerEdit::MoveTo(new_index) => UvLayerCommand::Reorder {
            layer_id,
            new_index,
        },
        LayerEdit::AddMask => UvLayerCommand::AddMask { layer_id },
        LayerEdit::RemoveMask => UvLayerCommand::RemoveMask { layer_id },
        LayerEdit::MaskEnabled(enabled) => UvLayerCommand::MaskEnabled { layer_id, enabled },
        LayerEdit::PaintMask(mask) => UvLayerCommand::PaintTarget {
            layer_id,
            target: if mask {
                UvLayerPaintTarget::Mask
            } else {
                UvLayerPaintTarget::Color
            },
        },
        LayerEdit::Bake => UvLayerCommand::Live {
            command: LiveLayerCommand::Bake { layer_id },
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{NativePaintState, apply_native_ui_message};
    use pentimento_ipc::{BevyToUi, LayerInfo, PaintTargetState, UvLayerInfo, UvLayerState};

    #[test]
    fn canvas_and_object_layers_both_read_from_the_top_down() {
        let mut state = NativeUiState::default();
        assert!(layer_rows(&state).is_empty(), "nothing before paint state");
        // A canvas reports its bottom layer first.
        let layers = [1, 2, 3].map(|id| LayerInfo {
            id,
            ..Default::default()
        });
        apply_native_ui_message(
            &mut state,
            &BevyToUi::LayerStateChanged {
                layers: layers.to_vec(),
            },
        );
        state.paint = Some(NativePaintState::default());
        let ids =
            |state: &NativeUiState| layer_rows(state).iter().map(|l| l.id).collect::<Vec<_>>();
        assert_eq!(ids(&state), [3, 2, 1]);
        state.paint.as_mut().unwrap().target = PaintTargetState {
            mode: PaintTarget::DirectUv,
            uv_layers: Some(UvLayerState {
                layers: [9, 8]
                    .map(|id| UvLayerInfo {
                        id,
                        has_mask: id == 9,
                        ..Default::default()
                    })
                    .to_vec(),
                ..Default::default()
            }),
            ..Default::default()
        };
        assert_eq!(ids(&state), [9, 8]);
        assert!(layer_rows(&state)[0].mask.is_some() && layer_rows(&state)[1].mask.is_none());
    }

    #[test]
    fn an_edit_becomes_the_command_of_the_stack_it_belongs_to() {
        assert!(matches!(
            layer_command(false, 4, LayerEdit::MoveTo(0)),
            Some(PaintCommand::ReorderLayer {
                layer_id: 4,
                new_index: 0
            })
        ));
        assert!(matches!(
            layer_command(true, 4, LayerEdit::MoveTo(0)),
            Some(PaintCommand::UvLayers {
                command: UvLayerCommand::Reorder {
                    layer_id: 4,
                    new_index: 0
                }
            })
        ));
        assert!(layer_command(false, 4, LayerEdit::AddMask).is_none());
        assert!(layer_command(true, 4, LayerEdit::AddMask).is_some());
        assert!(layer_command(false, 4, LayerEdit::Bake).is_none());
        assert!(matches!(
            layer_command(true, 4, LayerEdit::Bake),
            Some(PaintCommand::UvLayers {
                command: UvLayerCommand::Live {
                    command: LiveLayerCommand::Bake { layer_id: 4 }
                }
            })
        ));
    }
}
