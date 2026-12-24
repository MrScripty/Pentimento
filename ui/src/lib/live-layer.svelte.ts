/**
 * The active layer when it fills itself: with a material, with masks from the shape
 * of its object, or both.
 *
 * Unlike the rest of the workspace this shows an edit at once and not only when the
 * renderer reports it, because links and sliders have to follow the pointer. Edits
 * are numbered, and reports from before the last one are left out. A report with its
 * number is the last word, also when the renderer refused the edit.
 */
import { bridge } from './bridge';
import { liveCommand } from './layers';
import type { Change, MaskStack, MaterialCatalog, MaterialGraph } from './material-graph';
import type { BevyToUi, LiveLayerState, MaterialInfo } from './types';

/** A pause this long in milliseconds ends a drag, so the next one undoes alone. */
const PAUSE = 800;

/** The graph an editor shows: that of a layer, or that of one of its masks. */
export interface Edited { mesh: number; layer: number; mask: number | null }

class Live {
    catalog = $state.raw<MaterialCatalog | null>(null);
    materials = $state.raw<MaterialInfo[]>([]);
    /** Pictures of the materials to start from, by their key. */
    samples = $state.raw<Record<string, string>>({});
    layer = $state.raw<LiveLayerState | null>(null);
    editing = $state.raw<Edited | null>(null);
    /** Pictures of the nodes of the graph in the editor. */
    pictures = $state.raw<Record<number, string>>({});

    #sent: { mesh: number; layer: number } | null = null;
    #edit = 0;
    // Runs of an earlier page may still be the last step that can be undone.
    #run = { name: '', at: 0, number: Date.now() % 2 ** 31 };

    /** The graph that is being edited, as long as it is there. */
    graph = $derived.by(() => {
        const { editing, layer } = this;
        if (!editing || editing.layer !== layer?.layer_id || editing.mesh !== layer.mesh_id) return null;
        return editing.mask === null ? layer.graph : layer.masks.find(m => m.id === editing.mask)?.graph ?? null;
    });

    /** Take a message that concerns live layers. */
    receive(message: BevyToUi): boolean {
        switch (message.type) {
            case 'MaterialCatalog':
                this.catalog = message.data.catalog;
                this.materials = message.data.materials;
                return true;
            case 'MaterialPictures':
                this.samples = Object.fromEntries(message.data.pictures.map(p => [p.key, p.image]));
                return true;
            case 'LiveLayerChanged': this.#report(message.data.layer); return true;
            case 'NodePictures': {
                const { layer_id, mask, pictures } = message.data;
                if (this.editing?.layer !== layer_id || this.editing.mask !== mask) return true;
                this.pictures = { ...this.pictures, ...Object.fromEntries(pictures.map(p => [p.node, p.image])) };
                return true;
            }
            default: return false;
        }
    }

    #report(layer: LiveLayerState | null): void {
        const awaited = !!layer && this.#sent?.mesh === layer.mesh_id && this.#sent.layer === layer.layer_id;
        if (awaited && layer.edit !== this.#edit) return;
        this.#edit = Math.max(this.#edit, layer?.edit ?? 0);
        this.layer = layer;
        if (this.editing && !this.graph) this.close();
    }

    #next(): number { return this.#edit = (this.#edit + 1) % 2 ** 32; }

    #runOf(change: Change): number {
        if (!change.run) { this.#run.name = ''; return 0; }
        const now = Date.now();
        if (this.#run.name !== change.run || now - this.#run.at > PAUSE) this.#run.number = this.#run.number % (2 ** 32 - 1) + 1;
        this.#run = { ...this.#run, name: change.run, at: now };
        return this.#run.number;
    }

    setGraph(graph: MaterialGraph, change: Change): void {
        const { layer, editing } = this;
        if (!layer || !editing) return;
        if (editing.mask !== null) {
            const masks = layer.masks.map(m => m.id === editing.mask ? { ...m, graph } : m);
            this.setMasks(layer.mesh_id, layer.layer_id, masks, change);
            return;
        }
        this.layer = { ...layer, graph, working: true };
        this.#sent = { mesh: layer.mesh_id, layer: layer.layer_id };
        bridge.paintCommand(liveCommand({ SetGraph: { layer_id: layer.layer_id, graph, edit: this.#next(), run: this.#runOf(change) } }));
    }

    /** Also for a layer that had no masks yet and was not reported therefore. */
    setMasks(mesh: number, layer: number, masks: MaskStack, change: Change): void {
        const known = this.layer?.mesh_id === mesh && this.layer.layer_id === layer ? this.layer : null;
        this.layer = { mesh_id: mesh, layer_id: layer, graph: known?.graph ?? null, masks, edit: this.#edit, working: true };
        this.#sent = { mesh, layer };
        bridge.paintCommand(liveCommand({ SetMasks: { layer_id: layer, masks, edit: this.#next(), run: this.#runOf(change) } }));
        if (this.editing && !this.graph) this.close();
    }

    open(mesh: number, layer: number, mask: number | null): void {
        this.pictures = {};
        this.editing = { mesh, layer, mask };
        bridge.paintCommand(liveCommand({ ShowGraph: { layer_id: layer, mask } }));
    }

    close(): void {
        if (!this.editing) return;
        this.editing = null;
        this.pictures = {};
        bridge.paintCommand(liveCommand({ ShowGraph: { layer_id: null, mask: null } }));
    }
}

export const live = new Live();
