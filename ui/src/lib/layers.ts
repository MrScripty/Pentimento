/** One stack of layers to show, whether it belongs to a canvas or to an object. */
import type { LayerBlendMode, LayerInfo, LiveLayerCommand, LiveLayerInfo, PaintCommand, PaintTargetState, UvLayerCommand, UvLayerPaintTarget } from './types';

export interface LayerRow {
    id: number; name: string; visible: boolean; opacity: number; active: boolean; blend: LayerBlendMode;
    locked: boolean; alphaLocked: boolean;
    /** Only layers of an object have one. */
    mask: { enabled: boolean; painting: boolean } | null;
    /** Present when something fills the layer or its mask by itself. */
    live: LiveLayerInfo | null;
}
export type LayerEdit = 'duplicate' | 'delete' | 'mergeDown' | 'select' | 'addMask' | 'removeMask'
    | { rename: string } | { visible: boolean } | { opacity: number } | { locked: boolean }
    | { alphaLocked: boolean } | { blend: LayerBlendMode } | { moveTo: number }
    | { maskEnabled: boolean } | { paint: UvLayerPaintTarget };

/** Top layer first, as painters read a stack. */
export function layerRows(target: PaintTargetState, canvas: LayerInfo[]): LayerRow[] {
    if (target.mode === 'DirectUv') {
        return (target.uv_layers?.layers ?? []).map(l => ({
            id: l.id, name: l.name, visible: l.visible, opacity: l.opacity, active: l.is_active,
            blend: l.blend_mode, locked: l.locked, alphaLocked: l.alpha_locked,
            mask: l.has_mask ? { enabled: l.mask_enabled, painting: l.paint_target === 'Mask' } : null,
            live: l.live ?? null,
        }));
    }
    return canvas.map(l => ({
        id: l.id, name: l.name, visible: l.visible, opacity: l.opacity, active: l.is_active,
        blend: l.blend_mode, locked: l.locked, alphaLocked: l.alpha_locked, mask: null, live: null,
    })).reverse();
}

export function addLayer(onObject: boolean): PaintCommand {
    return onObject ? { UvLayers: { command: { Create: { name: '' } } } } : { AddLayer: { name: '' } };
}

/** Commands for layers that fill themselves; only objects have them. */
export const liveCommand = (command: LiveLayerCommand): PaintCommand => ({ UvLayers: { command: { Live: { command } } } });

/** The command for an edit, or null when a canvas layer has no such thing. */
export function layerCommand(onObject: boolean, layer_id: number, edit: LayerEdit): PaintCommand | null {
    if (onObject) {
        const command = objectCommand(layer_id, edit);
        return { UvLayers: { command } };
    }
    if (edit === 'duplicate') return { DuplicateLayer: { layer_id } };
    if (edit === 'delete') return { RemoveLayer: { layer_id } };
    if (edit === 'mergeDown') return { MergeLayerDown: { layer_id } };
    if (edit === 'select') return { SetActiveLayer: { layer_id } };
    if (typeof edit === 'string') return null;
    if ('rename' in edit) return { RenameLayer: { layer_id, name: edit.rename } };
    if ('visible' in edit) return { SetLayerVisibility: { layer_id, visible: edit.visible } };
    if ('opacity' in edit) return { SetLayerOpacity: { layer_id, opacity: edit.opacity } };
    if ('locked' in edit) return { SetLayerLock: { layer_id, locked: edit.locked } };
    if ('alphaLocked' in edit) return { SetLayerAlphaLock: { layer_id, locked: edit.alphaLocked } };
    if ('blend' in edit) return { SetLayerBlend: { layer_id, mode: edit.blend } };
    if ('moveTo' in edit) return { ReorderLayer: { layer_id, new_index: edit.moveTo } };
    return null;
}

function objectCommand(layer_id: number, edit: LayerEdit): UvLayerCommand {
    if (edit === 'duplicate') return { Duplicate: { layer_id } };
    if (edit === 'delete') return { Delete: { layer_id } };
    if (edit === 'mergeDown') return { MergeDown: { layer_id } };
    if (edit === 'select') return { Select: { layer_id } };
    if (edit === 'addMask') return { AddMask: { layer_id } };
    if (edit === 'removeMask') return { RemoveMask: { layer_id } };
    if ('rename' in edit) return { Rename: { layer_id, name: edit.rename } };
    if ('visible' in edit) return { Visible: { layer_id, visible: edit.visible } };
    if ('opacity' in edit) return { Opacity: { layer_id, opacity: edit.opacity } };
    if ('locked' in edit) return { Lock: { layer_id, locked: edit.locked } };
    if ('alphaLocked' in edit) return { AlphaLock: { layer_id, locked: edit.alphaLocked } };
    if ('blend' in edit) return { BlendMode: { layer_id, mode: edit.blend } };
    if ('moveTo' in edit) return { Reorder: { layer_id, new_index: edit.moveTo } };
    if ('maskEnabled' in edit) return { MaskEnabled: { layer_id, enabled: edit.maskEnabled } };
    return { PaintTarget: { layer_id, target: edit.paint } };
}
