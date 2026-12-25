<script lang="ts">
    // The graph of a material or mask, below the object it is for.
    import type { Change, MaterialCatalog, MaterialGraph } from '$lib/material-graph';
    import { tooltip } from '$lib/tooltip';
    import GraphEditor from './graph/GraphEditor.svelte';
    import Icon from './Icon.svelte';
    interface Props {
        title: string; catalog: MaterialCatalog; graph: MaterialGraph; pictures: Record<number, string>;
        /** Another one is shown from its beginning. */
        subject: string;
        /** There is no strip of tools at its left. */
        wide?: boolean;
        onchange: (graph: MaterialGraph, change: Change) => void; onundo: () => void; onredo: () => void; onclose: () => void;
    }
    let { title, catalog, graph, pictures, subject, wide = false, onchange, onundo, onredo, onclose }: Props = $props();
    const HEIGHTS = { least: 200, most: () => Math.max(200, window.innerHeight - 200) };
    let height = $state(Math.round(window.innerHeight * 0.46));
    let grip = $state<{ y: number; height: number } | null>(null);
    const resize = (to: number) => { height = Math.round(Math.min(Math.max(to, HEIGHTS.least), HEIGHTS.most())); };
    function key(event: KeyboardEvent) {
        const by = { ArrowUp: 24, ArrowDown: -24 }[event.key];
        if (!by) return;
        event.preventDefault();
        resize(height + by);
    }
</script>
<svelte:window onresize={() => resize(height)} />
<section class="pane interactive" class:wide data-ui-region="graph" aria-label={title} style:height={`${height}px`}>
    <!-- svelte-ignore a11y_no_noninteractive_tabindex, a11y_no_noninteractive_element_interactions -->
    <div class="grip" role="separator" tabindex="0" aria-orientation="horizontal" aria-label="Height of the graph" aria-valuenow={height} aria-valuemin={HEIGHTS.least} aria-valuemax={HEIGHTS.most()} onkeydown={key}
        onpointerdown={event => { event.currentTarget.setPointerCapture(event.pointerId); grip = { y: event.clientY, height }; }}
        onpointermove={event => { if (grip) resize(grip.height + grip.y - event.clientY); }}
        onpointerup={() => grip = null} onpointercancel={() => grip = null}></div>
    <GraphEditor {catalog} {graph} {pictures} {subject} {onchange} {onundo} {onredo}>
        {#snippet actions()}
            <span class="title">{title}</span>
            <button type="button" class="tool" aria-label="Close the graph" use:tooltip={{ title: 'Close the graph' }} onclick={onclose}><Icon name="close" size={16} /></button>
        {/snippet}
    </GraphEditor>
</section>
<style>
    .pane { position: fixed; z-index: 115; left: 44px; right: var(--dock); bottom: 0; display: flex; flex-direction: column; border-top: 1px solid var(--line); background: var(--panel); }
    .pane > :global(:last-child) { flex: 1; min-height: 0; }
    .wide { left: 0; }
    .grip { flex: none; height: 6px; cursor: ns-resize; touch-action: none; }
    .grip:hover, .grip:focus-visible { background: var(--accent); }
    .title { max-width: 220px; overflow: hidden; white-space: nowrap; text-overflow: ellipsis; color: var(--muted); }
</style>
