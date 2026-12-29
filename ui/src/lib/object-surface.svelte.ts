/**
 * The nodes that make the material of the selected object.
 *
 * As in `live-layer.svelte.ts` an edit shows at once, and reports from before the last
 * one are left out. The report with its number is the last word, also when the renderer
 * refused the edit.
 */
import { bridge } from './bridge';
import type { MaterialGraph } from './material-graph';
import type { BevyToUi, SelectedMaterial } from './types';

class ObjectSurface {
    /** Null while the material has no nodes. */
    graph = $state.raw<MaterialGraph | null>(null);
    /** An editor shows the nodes. */
    open = $state(false);
    /** Name of the object. */
    object = $state('');
    owner = $state<string | undefined>();
    pictures = $state.raw<Record<number, string>>({});

    #edit = 0;
    /** The report with the number of the last edit has not come yet. */
    #awaited = false;
    /** Nodes were asked for, and the editor opens as soon as they are there. */
    #opening = false;

    receive(message: BevyToUi): void {
        if (message.type === 'LookStateChanged') this.#report(message.data.material);
        else if (message.type === 'SurfacePictures' && this.open && (message.data.owner === undefined || message.data.owner === this.owner))
            this.pictures = { ...this.pictures, ...Object.fromEntries(message.data.pictures.map(p => [p.node, p.image])) };
    }

    #report(material: SelectedMaterial | null): void {
        const name = material?.name ?? '';
        if (this.owner !== material?.owner || (this.owner === undefined && this.object !== name)) {
            this.owner = material?.owner;
            this.#opening = false;
            this.#awaited = false;
            this.pictures = {};
        }
        this.object = name;
        const state = material?.surface;
        if (!state) { this.graph = null; this.close(); return; }
        if (this.#awaited && state.edit !== this.#edit) return;
        this.#awaited = false;
        this.#edit = Math.max(this.#edit, state.edit);
        this.graph = state.graph;
        if (this.#opening) { this.#opening = false; this.show(); }
    }

    #send(graph: MaterialGraph | null): void {
        this.#edit = (this.#edit + 1) % 2 ** 32;
        this.#awaited = true;
        bridge.lookCommand({ SetSurface: { owner: this.owner, graph, edit: this.#edit } });
    }

    /** Give a material without nodes its first ones, and open them. */
    start(graph: MaterialGraph): void { this.#opening = true; this.#send(graph); }

    set(graph: MaterialGraph): void {
        if (!this.graph) return;
        this.graph = graph;
        this.#send(graph);
    }

    /** Make an ordinary material of it again. */
    remove(): void { this.#send(null); }

    show(): void {
        if (!this.graph || this.open) return;
        this.open = true;
        bridge.lookCommand({ ShowSurface: { shown: true } });
    }

    close(): void {
        if (!this.open) return;
        this.open = false;
        this.pictures = {};
        bridge.lookCommand({ ShowSurface: { shown: false } });
    }
}

export const surface = new ObjectSurface();
