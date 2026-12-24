/**
 * Everything the painting, sculpting and modeling workspace shows, as last reported by the
 * renderer. Components read it and send commands; they never change it themselves.
 */
import { bridge } from './bridge';
import { live } from './live-layer.svelte';
import type {
    BrushPreviews, LayerInfo, MeshEditCommand, MeshEditTool, MeshSelectionMode, ModelingCommand, ModelingState, PaintBrushPresetInfo, PaintBrushSettings, PaintCommand,
    PaintDynamics, PaintFillSettings, PaintMaterial, PaintTargetState, SavedBrushPresetsState,
    SculptBrushSettings, SculptCommand, SculptHistoryState, SculptMeshInfo, ToolCatalog,
} from './types';

const target: PaintTargetState = {
    mode: 'Canvas', direct_available: false, target_name: null, active: false, notice: null,
    retained_bytes: 0, pending_bytes: 0, limit_bytes: 0, evicted_strokes: 0,
};
const catalog: ToolCatalog = {
    sculpt_tools: [], sculpt_alphas: [], paint_tools: [], paint_tips: [], blend_modes: [],
    fill_areas: [], surface_masks: [], texture_sizes: [], model_tools: [],
};

class Studio {
    catalog = $state.raw<ToolCatalog>(catalog);
    previews = $state.raw<BrushPreviews | null>(null);
    paint = $state.raw<PaintBrushSettings | null>(null);
    presets = $state.raw<PaintBrushPresetInfo[]>([]);
    target = $state.raw<PaintTargetState>(target);
    canvasLayers = $state.raw<LayerInfo[]>([]);
    canUndo = $state(false);
    canRedo = $state(false);
    sourceVisible = $state(true);
    liveProjection = $state(false);
    sculpt = $state.raw<SculptBrushSettings | null>(null);
    sculptKnown = $state(false);
    history = $state.raw<SculptHistoryState>({ undo_strokes: 0, redo_strokes: 0, active: false, notice: null });
    mesh = $state.raw<SculptMeshInfo | null>(null);
    saved = $state.raw<SavedBrushPresetsState>({
        paint: [], sculpt: [], selected_paint: null, selected_sculpt: null,
        active: false, available: false, notice: null,
    });
    modeling = $state.raw<ModelingState | null>(null);
    elements = $state<MeshSelectionMode>('Vertex');
    modelTool = $state<MeshEditTool>('Select');
    /** Selected vertices, edges and faces. */
    picked = $state.raw<[number, number, number]>([0, 0, 0]);
    /** Colors used lately, newest first, as hex. */
    recent = $state<string[]>([]);
    /** The export card was asked for from the File menu. */
    exporting = $state(false);
    /** Counts every report, so a refused edit makes its control show the accepted value again. */
    reports = $state(0);

    /** Painting on an object, not on a canvas. */
    onObject = $derived(this.target.mode === 'DirectUv');
    /** A stroke is under way; the renderer refuses changes until it ends. */
    painting = $derived(this.target.active);
    sculpting = $derived(this.history.active || !!this.mesh?.busy);

    connect(): () => void {
        const stop = bridge.subscribe(message => {
            if (live.receive(message)) return;
            switch (message.type) {
                case 'ToolCatalog': this.catalog = message.data; break;
                case 'BrushPreviews': this.previews = message.data; break;
                case 'PaintBrushStateChanged':
                    this.paint = message.data.settings;
                    this.presets = message.data.presets;
                    this.target = message.data.target ?? target;
                    this.canUndo = message.data.can_undo;
                    this.canRedo = message.data.can_redo;
                    this.sourceVisible = message.data.source_visible;
                    break;
                case 'LayerStateChanged': this.canvasLayers = message.data.layers; break;
                case 'ProjectionModeChanged': this.liveProjection = message.data.live_projection; break;
                case 'SculptBrushStateChanged':
                    this.sculpt = message.data.settings;
                    this.sculptKnown = true;
                    break;
                case 'SculptHistoryChanged': this.history = message.data; break;
                case 'SculptMeshChanged': this.mesh = message.data.mesh; break;
                case 'ModelingStateChanged': this.modeling = message.data; break;
                case 'MeshEditModeChanged':
                    this.elements = message.data.selection_mode;
                    this.modelTool = message.data.tool;
                    if (!message.data.active) this.modeling = null;
                    break;
                case 'MeshEditSelectionChanged': this.picked = [message.data.vertex_count, message.data.edge_count, message.data.face_count]; break;
                case 'SavedBrushPresetsChanged': this.saved = message.data; break;
                default: return;
            }
            this.reports += 1;
        });
        bridge.requestBrushState();
        return stop;
    }

    remember(hex: string): void {
        this.recent = [hex, ...this.recent.filter(color => color !== hex)].slice(0, 16);
    }
}

export const studio = new Studio();

export const paintWith = (command: PaintCommand): void => bridge.paintCommand(command);
export const sculptWith = (command: SculptCommand): void => bridge.sculptCommand(command);
export const modelWith = (command: ModelingCommand): void => bridge.modelingCommand(command);
export const pickWith = (command: MeshEditCommand): void => bridge.meshEditCommand(command);

/** Change one part of a group of settings that travels as a whole. */
export function setDynamics(change: Partial<PaintDynamics>): void {
    if (studio.paint) paintWith({ SetDynamics: { dynamics: { ...studio.paint.dynamics, ...change } } });
}
export function setFill(change: Partial<PaintFillSettings>): void {
    if (studio.paint) paintWith({ SetFill: { fill: { ...studio.paint.tools.fill, ...change } } });
}
export function setMaterial(change: Partial<PaintMaterial>): void {
    if (studio.paint) paintWith({ SetMaterial: { material: { ...studio.paint.tools.material, ...change } } });
}
