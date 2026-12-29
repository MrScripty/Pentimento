<script module lang="ts">
    import type { MaterialGraph as Copied } from '$lib/material-graph';
    // Copied nodes can be pasted into the graph of another layer.
    let copied: Copied | null = null;
</script>
<script lang="ts">
    // Nodes and the links between them. The document belongs to the owner: every edit
    // is handed over as a whole new graph, and shown once it comes back.
    import { tick, untrack, type Snippet } from 'svelte';
    import { addLink, addNode, copyNodes, curvePath, cuts, isEnd, moveNodes, nodeInfo, pasteNodes, refusal, removeLinks, removeNodes, sameLink, setNodeValue, type Change, type GraphLink, type GraphNode, type MaterialCatalog, type MaterialGraph } from '$lib/material-graph';
    import { tooltip } from '$lib/tooltip';
    import Icon, { type Mark } from '../Icon.svelte';
    import AddNodeMenu from './AddNodeMenu.svelte';
    import NodeCard, { type Socket } from './NodeCard.svelte';
    import NodeSettings from './NodeSettings.svelte';
    import { around, boxOf, endsOf, framed, NODE_WIDTH, shapeOf, socketAt, socketColor, touches, zoomAt, type NodeShape, type View } from './layout';
    type Point = [number, number];
    interface Props {
        catalog: MaterialCatalog; graph: MaterialGraph;
        /** Pictures of nodes by their number, as image addresses. Without it nodes are shorter. */
        pictures?: Record<number, string>;
        /** Another graph is shown when this changes, and the view starts anew. */
        subject?: string | number;
        onchange: (graph: MaterialGraph, change: Change) => void;
        onundo?: () => void; onredo?: () => void;
        actions?: Snippet;
    }
    let { catalog, graph, pictures, subject = 0, onchange, onundo, onredo, actions }: Props = $props();

    let canvas: HTMLElement;
    let size = $state({ width: 0, height: 0 });
    let view = $state<View>({ x: 0, y: 0, zoom: 1 });
    let chosen = $state<Set<number>>(new Set());
    let chosenLink = $state<GraphLink | null>(null);
    let menu = $state<{ x: number; y: number; at: Point; link?: Socket } | null>(null);
    let notice = $state('');
    type Gesture =
        | { kind: 'pan'; from: Point; view: View }
        | { kind: 'move'; from: Point; by: Point; moved: boolean }
        | { kind: 'box'; from: Point; to: Point; keep: Set<number> }
        | { kind: 'cut'; from: Point; to: Point }
        /** `lifted` is a link taken off its input, which goes when it is dropped anywhere else. */
        | { kind: 'link'; from: Socket; to: Point; lifted: GraphLink | null };
    let gesture = $state<Gesture | null>(null);
    /** A link begun with the keyboard, waiting for its other end. */
    let pending = $state<Socket | null>(null);
    let spaceHeld = false;
    // A canvas reached with the Tab key must let go of it again.
    let byPointer = false;
    let pasted = 0;

    // What is shown: the owner's graph, with a move or a lifted link that is still going on.
    const shownGraph = $derived.by(() => {
        if (gesture?.kind === 'move' && gesture.moved) return moveNodes(graph, chosen, gesture.by);
        if (gesture?.kind === 'link' && gesture.lifted) return removeLinks(graph, [gesture.lifted]);
        return graph;
    });
    const shapes = $derived.by(() => {
        const found = new Map<number, NodeShape>();
        for (const node of shownGraph.nodes) {
            const shape = shapeOf(shownGraph, catalog, node, !!pictures);
            if (shape) found.set(node.id, shape);
        }
        return found;
    });
    const only = $derived(chosen.size === 1 ? graph.nodes.find(n => chosen.has(n.id)) : undefined);
    const canChange = $derived([...chosen].some(id => { const n = graph.nodes.find(n => n.id === id); return n && !isEnd(catalog, n); }));

    // Numbers of nodes that an undo took away are forgotten.
    $effect(() => {
        const ids = new Set(graph.nodes.map(n => n.id));
        untrack(() => {
            if ([...chosen].some(id => !ids.has(id))) chosen = new Set([...chosen].filter(id => ids.has(id)));
            if (chosenLink && !graph.links.some(l => sameLink(l, chosenLink!))) chosenLink = null;
        });
    });
    let framedFor: string | number | undefined;
    $effect(() => {
        if (!size.width || framedFor === subject) return;
        framedFor = subject;
        untrack(() => {
            const end = graph.nodes.find(n => isEnd(catalog, n));
            chosen = new Set(end ? [end.id] : []);
            chosenLink = null; pending = null; gesture = null; menu = null;
            frame(false);
        });
    });
    $effect(() => {
        const watch = new ResizeObserver(() => size = { width: canvas.clientWidth, height: canvas.clientHeight });
        watch.observe(canvas);
        // Svelte listens to the wheel passively, but the page must not scroll with it.
        canvas.addEventListener('wheel', wheel, { passive: false });
        return () => { watch.disconnect(); canvas.removeEventListener('wheel', wheel); };
    });

    const onScreen = (event: { clientX: number; clientY: number }): Point => {
        const box = canvas.getBoundingClientRect();
        return [event.clientX - box.left, event.clientY - box.top];
    };
    const toWorld = ([x, y]: Point): Point => [(x - view.x) / view.zoom, (y - view.y) / view.zoom];
    const worldAt = (event: { clientX: number; clientY: number }) => toWorld(onScreen(event));

    function commit(next: MaterialGraph, what: string, run?: string) { notice = ''; if (next !== graph) onchange(next, { what, run }); }
    function choose(id: number, add: boolean) {
        chosenLink = null;
        const next = new Set(add ? chosen : []);
        if (add && chosen.has(id)) next.delete(id); else next.add(id);
        chosen = next;
    }
    function frame(some = chosen.size > 1) {
        const kept = [...shapes.values()].filter(s => !some || chosen.has(s.node.id));
        view = framed(around(kept.map(boxOf)), size.width, size.height);
    }

    function wheel(event: WheelEvent) {
        event.preventDefault();
        const unit = event.deltaMode === 1 ? 30 : 1;
        if (event.shiftKey) view = { ...view, x: view.x - (event.deltaX || event.deltaY) * unit };
        else view = zoomAt(view, Math.exp(-event.deltaY * unit * (event.ctrlKey ? .01 : .0015)), onScreen(event));
    }

    function begin(event: PointerEvent, next: Gesture) {
        // Handled here, by the canvas, wherever on it the pointer went down.
        event.preventDefault();
        event.stopPropagation();
        canvas.setPointerCapture(event.pointerId);
        byPointer = true;
        canvas.focus({ preventScroll: true });
        menu = null; pending = null;
        gesture = next;
    }
    /** Moving the view works from anywhere on the canvas. */
    function pans(event: PointerEvent): boolean {
        if (event.button !== 1 && !(event.button === 0 && (spaceHeld || event.altKey))) return false;
        begin(event, { kind: 'pan', from: onScreen(event), view });
        return true;
    }
    function down(event: PointerEvent) {
        if (pans(event)) return;
        const at = worldAt(event);
        if (event.button === 0 && event.ctrlKey) begin(event, { kind: 'cut', from: at, to: at });
        else if (event.button === 0) {
            const keep = new Set(event.shiftKey ? chosen : []);
            chosenLink = null; chosen = keep;
            begin(event, { kind: 'box', from: at, to: at, keep });
        }
    }
    function grab(event: PointerEvent, id: number) {
        if (pans(event)) return;
        if (event.button !== 0) return;
        if (event.shiftKey) choose(id, true); else if (!chosen.has(id)) choose(id, false);
        begin(event, { kind: 'move', from: worldAt(event), by: [0, 0], moved: false });
    }
    function grabSocket(event: PointerEvent, socket: Socket) {
        if (pans(event)) return;
        if (event.button !== 0) return;
        const lifted = socket.side === 'in' ? graph.links.find(l => l.to === socket.node && l.input === socket.key) ?? null : null;
        const from: Socket = lifted ? outputOf(lifted) : socket;
        begin(event, { kind: 'link', from, to: worldAt(event), lifted });
    }
    function outputOf(link: GraphLink): Socket {
        const type = shapes.get(link.from)?.outputs.find(o => o.key === link.output)?.socket ?? 'Value';
        return { node: link.from, side: 'out', key: link.output, type };
    }

    const joined = (a: Socket, b: Socket): GraphLink => {
        const [out, into] = a.side === 'out' ? [a, b] : [b, a];
        return { from: out.node, output: out.key, to: into.node, input: into.key };
    };
    const linkingFrom = $derived(gesture?.kind === 'link' ? gesture.from : pending);
    function refuses(socket: Socket): string | null {
        if (!linkingFrom) return null;
        if (linkingFrom.side === socket.side) return socket.side === 'in' ? 'Two inputs cannot be linked.' : 'Two outputs cannot be linked.';
        return refusal(shownGraph, catalog, joined(linkingFrom, socket));
    }
    function socketUnder(event: PointerEvent): Socket | null {
        const found = document.elementFromPoint(event.clientX, event.clientY)?.closest<HTMLElement>('[data-socket]');
        if (!found || !canvas.contains(found)) return null;
        const [node, side, key] = found.dataset.socket!.split(':');
        const shape = shapes.get(Number(node));
        const type = side === 'in' ? shape?.inputs.find(s => s.key === key)?.socket : shape?.outputs.find(s => s.key === key)?.socket;
        return type ? { node: Number(node), side: side as 'in' | 'out', key, type } : null;
    }

    function move(event: PointerEvent) {
        if (!gesture) return;
        const at = worldAt(event);
        if (gesture.kind === 'pan') {
            const [x, y] = onScreen(event);
            view = { ...gesture.view, x: gesture.view.x + x - gesture.from[0], y: gesture.view.y + y - gesture.from[1] };
        } else if (gesture.kind === 'move') {
            const by: Point = [at[0] - gesture.from[0], at[1] - gesture.from[1]];
            gesture = { ...gesture, by, moved: gesture.moved || Math.hypot(...by) * view.zoom > 3 };
        } else {
            gesture = { ...gesture, to: at };
            if (gesture.kind === 'box') chosen = boxed(gesture.from, at, gesture.keep);
        }
    }
    function boxed(from: Point, to: Point, keep: Set<number>): Set<number> {
        const box = { left: Math.min(from[0], to[0]), top: Math.min(from[1], to[1]), right: Math.max(from[0], to[0]), bottom: Math.max(from[1], to[1]) };
        if (box.right - box.left < 2 && box.bottom - box.top < 2) return keep;
        return new Set([...keep, ...[...shapes.values()].filter(s => touches(boxOf(s), box)).map(s => s.node.id)]);
    }
    function up(event: PointerEvent) {
        const done = gesture;
        if (!done) return;
        if (done.kind === 'move' && done.moved) commit(moveNodes(graph, chosen, done.by), chosen.size > 1 ? 'Move nodes' : 'Move node');
        else if (done.kind === 'cut') {
            const gone = graph.links.filter(l => { const ends = endsOf(l, shapes); return ends && cuts([done.from, done.to], ...ends); });
            if (gone.length) commit(removeLinks(graph, gone), gone.length > 1 ? 'Cut links' : 'Cut link');
        } else if (done.kind === 'link') dropLink(event, done);
        gesture = null;
    }
    function dropLink(event: PointerEvent, { from, lifted }: { from: Socket; lifted: GraphLink | null }) {
        const socket = socketUnder(event);
        if (!socket) {
            const over = document.elementFromPoint(event.clientX, event.clientY)?.closest('[data-node]');
            if (lifted) commit(removeLinks(graph, [lifted]), 'Unlink');
            // A link dropped on nothing asks what should be there.
            else if (!over) menu = { x: event.clientX, y: event.clientY, at: worldAt(event), link: from };
            return;
        }
        if (socket.node === from.node && socket.side === from.side && socket.key === from.key) return;
        const no = refuses(socket);
        if (no) { notice = no; return; }
        const link = joined(from, socket);
        if (lifted && sameLink(lifted, link)) return;
        commit(addLink(shownGraph, catalog, link) ?? graph, 'Link');
    }
    function socketKey(socket: Socket) {
        if (!pending) { pending = socket; notice = 'Choose the other end of the link, or press Escape.'; return; }
        const no = refuses(socket);
        const link = joined(pending, socket);
        pending = null;
        if (no) notice = no; else commit(addLink(graph, catalog, link) ?? graph, 'Link');
    }

    function openMenu(at?: { clientX: number; clientY: number }) {
        const box = canvas.getBoundingClientRect();
        const place = at ?? { clientX: box.left + box.width / 2 - 118, clientY: box.top + 60 };
        menu = { x: place.clientX, y: place.clientY, at: worldAt(place) };
    }
    function closeMenu() { menu = null; canvas.focus({ preventScroll: true }); }
    function pick(kind: string) {
        const { at, link } = menu!;
        closeMenu();
        // A node put at the start of a link lies to its left.
        const place: Point = link?.side === 'in' ? [at[0] - NODE_WIDTH, at[1] - 20] : [at[0], at[1] - 20];
        const added = addNode(graph, catalog, kind, place);
        if (!added) { notice = catalog.max_nodes === null ? 'There is no free node number, or the node is unavailable.' : `This renderer accepts at most ${catalog.max_nodes} nodes.`; return; }
        commit(link ? joinNew(added.graph, added.id, link) : added.graph, `Add ${nodeInfo(catalog, kind)!.label}`);
        chosenLink = null;
        chosen = new Set([added.id]);
    }
    /** Link a new node by its first socket of the same type, or else its first one. */
    function joinNew(next: MaterialGraph, id: number, from: Socket): MaterialGraph {
        const shape = shapeOf(next, catalog, next.nodes.find(n => n.id === id)!, false)!;
        const sockets: Socket[] = from.side === 'out' ? shape.inputs.map(s => ({ node: id, side: 'in', key: s.key, type: s.socket! })) : shape.outputs.map(s => ({ node: id, side: 'out', key: s.key, type: s.socket }));
        const socket = sockets.find(s => s.type === from.type) ?? sockets[0];
        return (socket && addLink(next, catalog, joined(from, socket))) ?? next;
    }

    function remove() {
        if (chosenLink) commit(removeLinks(graph, [chosenLink]), 'Cut link');
        else if (canChange) commit(removeNodes(graph, catalog, chosen), chosen.size > 1 ? 'Delete nodes' : 'Delete node');
    }
    function copy() { if (canChange) { copied = copyNodes(graph, catalog, chosen); pasted = 0; } }
    function paste(from: MaterialGraph | null, by: Point, what: string) {
        const added = from && pasteNodes(graph, catalog, from, by);
        if (!added) { if (from?.nodes.length) notice = catalog.max_nodes === null ? 'There is no free node number, or the node is unavailable.' : `This renderer accepts at most ${catalog.max_nodes} nodes.`; return; }
        commit(added.graph, what);
        chosenLink = null;
        chosen = added.ids;
    }
    const duplicate = () => paste(copyNodes(graph, catalog, chosen), [28, 28], 'Duplicate');
    function pasteCopied() {
        pasted += 1;
        paste(copied, [28 * pasted, 28 * pasted], 'Paste');
    }

    function key(event: KeyboardEvent) {
        const command = event.ctrlKey || event.metaKey;
        const name = event.key.length === 1 ? event.key.toLowerCase() : event.key;
        const inField = (event.target as HTMLElement).matches('input');
        const nudge = { ArrowLeft: [-1, 0], ArrowRight: [1, 0], ArrowUp: [0, -1], ArrowDown: [0, 1] }[name] as Point | undefined;
        let done = true;
        if (command && name === 'z' && !inField) (event.shiftKey ? onredo : onundo)?.();
        else if (command && name === 'y' && !inField) onredo?.();
        else if (!canvas.contains(event.target as Node)) done = false;
        else if (command && name === 'c') copy();
        else if (command && name === 'x') { copy(); if (canChange) commit(removeNodes(graph, catalog, chosen), 'Cut'); }
        else if (command && name === 'v') pasteCopied();
        else if (command && name === 'd' || event.shiftKey && name === 'd') duplicate();
        else if (command && name === 'a') { chosenLink = null; chosen = new Set(graph.nodes.map(n => n.id)); }
        else if (command) done = false;
        else if (event.shiftKey && name === 'a') openMenu(lastPointer);
        else if (name === 'Tab' && byPointer && event.target === canvas && !event.shiftKey) openMenu(lastPointer);
        else if (name === 'Delete' || name === 'Backspace') remove();
        else if (name === 'f') frame();
        else if (name === 'Home') frame(false);
        else if (name === 'Escape' && (gesture || pending || chosen.size || chosenLink)) {
            if (!gesture && !pending) { chosen = new Set(); chosenLink = null; }
            gesture = null; pending = null; notice = '';
        } else if (nudge && chosen.size) commit(moveNodes(graph, chosen, [nudge[0] * (event.shiftKey ? 50 : 10), nudge[1] * (event.shiftKey ? 50 : 10)]), 'Move', 'nudge');
        else if (nudge) view = { ...view, x: view.x - nudge[0] * 40, y: view.y - nudge[1] * 40 };
        else if (name === ' ' && event.target === canvas) spaceHeld = true;
        else done = false;
        if (done) { event.preventDefault(); event.stopPropagation(); }
    }
    let lastPointer: { clientX: number; clientY: number } | undefined;

    // A node reached with the Tab key is brought into view.
    async function focused(event: FocusEvent) {
        const card = (event.target as HTMLElement).closest<HTMLElement>('[data-node]');
        if (!card || gesture) return;
        await tick();
        canvas.scrollTo(0, 0);
        const [box, node] = [canvas.getBoundingClientRect(), card.getBoundingClientRect()];
        const shift = (low: number, high: number, start: number, end: number) => low < start ? start - low + 16 : high > end ? Math.max(end - high - 16, start - low + 16) : 0;
        const by = [shift(node.left, node.right, box.left, box.right), shift(node.top, node.bottom, box.top, box.bottom)];
        if (by[0] || by[1]) view = { ...view, x: view.x + by[0], y: view.y + by[1] };
    }
    const setValue = (node: GraphNode) => (setting: Parameters<typeof setNodeValue>[2], value: Parameters<typeof setNodeValue>[3]) => commit(setNodeValue(graph, node.id, setting, value), `Change ${setting.label.toLowerCase()}`, `${node.id}:${setting.key}`);
    const drawn = $derived.by(() => {
        if (gesture?.kind !== 'link') return null;
        const shape = shapes.get(gesture.from.node);
        if (!shape) return null;
        const fixed = socketAt(shape, gesture.from.side, gesture.from.key);
        return { path: gesture.from.side === 'out' ? curvePath(fixed, gesture.to) : curvePath(gesture.to, fixed), color: socketColor[gesture.from.type] };
    });
</script>
{#snippet tool(name: Mark, label: string, shortcut: string | null, act: () => void, off = false)}
    <button type="button" class="tool" aria-label={label} disabled={off} use:tooltip={{ title: label, key: shortcut }} onclick={act}><Icon {name} size={17} /></button>
{/snippet}
<svelte:window onkeyup={event => { if (event.key === ' ') spaceHeld = false; }} onblur={() => spaceHeld = false} />
<!-- Shortcuts work anywhere in the editor; every one of them also has a button or menu. -->
<!-- svelte-ignore a11y_no_static_element_interactions -->
<div class="graph" data-takes-keys onkeydown={key}>
    <div class="bar" role="toolbar" aria-label="Material graph">
        <button type="button" class="action" onclick={event => { const box = event.currentTarget.getBoundingClientRect(); const c = canvas.getBoundingClientRect(); menu = { x: box.left, y: box.bottom + 4, at: toWorld([c.width / 2 - NODE_WIDTH / 2, c.height / 2 - 60]) }; }} onpointerdown={event => event.stopPropagation()} use:tooltip={{ title: 'Add a node', hint: 'Right click, Shift+A or Tab does it at the pointer.' }}>Add node</button>
        {@render tool('duplicate', 'Duplicate', 'Ctrl+D', duplicate, !canChange)}
        {@render tool('trash', 'Delete', 'Delete', remove, !canChange && !chosenLink)}
        {@render tool('frame', 'Show everything', 'Home', () => frame(false))}
        {#if onundo}{@render tool('undo', 'Undo', 'Ctrl+Z', onundo)}{/if}
        {#if onredo}{@render tool('redo', 'Redo', 'Ctrl+Shift+Z', onredo)}{/if}
        <p class="notice" role="status">{notice}</p>
        {@render actions?.()}
    </div>
    <!-- svelte-ignore a11y_no_noninteractive_tabindex -->
    <div bind:this={canvas} class="canvas" class:panning={gesture?.kind === 'pan'} role="application" aria-label="Nodes and links" tabindex="0" style:--grid={`${24 * view.zoom}px`} style:--x={`${view.x}px`} style:--y={`${view.y}px`}
        onpointerdown={down} onpointermove={event => { lastPointer = { clientX: event.clientX, clientY: event.clientY }; move(event); }} onpointerup={up} onpointercancel={() => gesture = null} onpointerleave={() => lastPointer = undefined}
        onfocusin={focused} onblur={() => byPointer = false} oncontextmenu={event => { event.preventDefault(); openMenu(event); }}>
        <div class="world" style:transform={`translate(${view.x}px, ${view.y}px) scale(${view.zoom})`}>
            <svg aria-hidden="true">
                {#each shownGraph.links as link (`${link.to}:${link.input}`)}
                    {@const ends = endsOf(link, shapes)}
                    {#if ends}
                        <path class="wire" class:chosen={chosenLink && sameLink(chosenLink, link)} d={curvePath(...ends)} style:stroke={socketColor[outputOf(link).type]} />
                        <!-- Links are chosen by pointer here; the settings of a node unlink them too. -->
                        <!-- svelte-ignore a11y_no_static_element_interactions -->
                        <path class="hit" d={curvePath(...ends)} onpointerdown={event => { if (event.button !== 0 || event.ctrlKey || event.altKey || spaceHeld) return; event.stopPropagation(); chosen = new Set(); chosenLink = link; byPointer = true; canvas.focus({ preventScroll: true }); }} />
                    {/if}
                {/each}
                {#if drawn}<path class="wire drawn" d={drawn.path} style:stroke={drawn.color} />{/if}
                {#if gesture?.kind === 'cut'}<path class="cut" d={`M${gesture.from} L${gesture.to}`} />{/if}
                {#if gesture?.kind === 'box'}<rect class="box" x={Math.min(gesture.from[0], gesture.to[0])} y={Math.min(gesture.from[1], gesture.to[1])} width={Math.abs(gesture.to[0] - gesture.from[0])} height={Math.abs(gesture.to[1] - gesture.from[1])} />{/if}
            </svg>
            {#each [...shapes.values()] as shape (shape.node.id)}
                <NodeCard {shape} links={shownGraph.links} chosen={chosen.has(shape.node.id)} picture={pictures?.[shape.node.id]} {refuses} linking={!!linkingFrom} onsocket={grabSocket} onsocketkey={socketKey} ongrab={grab} onchoose={choose} />
            {/each}
        </div>
    </div>
    <aside aria-label="Node settings">
        {#if only}
            {#key only.id}<NodeSettings {catalog} {graph} node={only} picture={pictures?.[only.id]} onset={setValue(only)} onunlink={link => commit(removeLinks(graph, [link]), 'Unlink')} onreset={() => commit({ ...graph, nodes: graph.nodes.map(n => n.id === only.id ? { id: n.id, kind: n.kind, at: n.at } : n) }, 'Reset node')} />{/key}
        {:else}<p class="hint">{chosen.size ? `${chosen.size} nodes chosen.` : 'Choose a node to see its settings.'}</p>{/if}
    </aside>
    {#if menu}<AddNodeMenu {catalog} at={menu} onpick={pick} onclose={closeMenu} />{/if}
</div>
<style>
    .graph { display: grid; grid-template: auto minmax(0, 1fr) / minmax(0, 1fr) 264px; width: 100%; height: 100%; overflow: hidden; background: var(--panel); }
    .bar { grid-column: 1 / -1; display: flex; align-items: center; gap: 4px; height: 36px; padding: 0 8px; border-bottom: 1px solid var(--line); }
    .bar .notice { flex: 1; min-width: 0; padding: 0 8px; background: none; color: var(--muted); overflow: hidden; white-space: nowrap; text-overflow: ellipsis; }
    .canvas { position: relative; overflow: hidden; touch-action: none; user-select: none; background: var(--well) radial-gradient(circle, #343434 1px, transparent 1.4px) var(--x) var(--y) / var(--grid) var(--grid); }
    .canvas:focus { outline: none; }
    .canvas:focus-visible { box-shadow: inset 0 0 0 1px var(--accent); }
    .panning { cursor: grabbing; }
    .world { position: absolute; top: 0; left: 0; width: 0; height: 0; transform-origin: 0 0; }
    svg { position: absolute; width: 1px; height: 1px; overflow: visible; fill: none; }
    .wire { stroke-width: 2; pointer-events: none; opacity: .8; }
    .wire.chosen { stroke-width: 4; opacity: 1; }
    .drawn { opacity: 1; stroke-dasharray: 5 4; }
    .hit { stroke: transparent; stroke-width: 11; pointer-events: stroke; cursor: pointer; }
    .cut { stroke: #e07a6a; stroke-width: 1.5; stroke-dasharray: 6 4; }
    .box { fill: rgb(169 191 147 / .12); stroke: var(--accent); stroke-width: 1; vector-effect: non-scaling-stroke; }
    aside { overflow-y: auto; padding: 8px 10px 14px; border-left: 1px solid var(--line); }
</style>
