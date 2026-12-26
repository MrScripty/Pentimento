<script lang="ts">
    // The painting, sculpting or modeling workspace: tools at the left, their options along the
    // top, and what they work on at the right.
    import { onMount } from 'svelte';
    import { bridge } from '$lib/bridge';
    import { layerRows } from '$lib/layers';
    import { live } from '$lib/live-layer.svelte';
    import { paintWith, pickWith, sculptWith, studio } from '$lib/studio.svelte';
    import type { ColorSampleSource, EditMode } from '$lib/types';
    import BrushSettings from './BrushSettings.svelte';
    import BrushShelf from './BrushShelf.svelte';
    import CanvasPanel from './CanvasPanel.svelte';
    import ColorPicker from './ColorPicker.svelte';
    import GraphPane from './GraphPane.svelte';
    import HeightSection from './HeightSection.svelte';
    import LayerPanel from './LayerPanel.svelte';
    import LiveLayer from './LiveLayer.svelte';
    import MaskShade from './MaskShade.svelte';
    import MaterialPanel from './MaterialPanel.svelte';
    import ModelMenu from './ModelMenu.svelte';
    import ModelOptions from './ModelOptions.svelte';
    import ModelPanel from './ModelPanel.svelte';
    import PaintOptions from './PaintOptions.svelte';
    import SculptOptions from './SculptOptions.svelte';
    import SculptPanel from './SculptPanel.svelte';
    import Section from './Section.svelte';
    import ToolStrip from './ToolStrip.svelte';
    let { mode, pointer }: { mode: EditMode; pointer: { x: number; y: number } } = $props();
    let sampleSource = $state<ColorSampleSource>('VisibleLayers');
    onMount(() => {
        const stop = bridge.subscribe(message => { if (message.type === 'PaintColorSamplingChanged') sampleSource = message.data.source; });
        const disconnect = studio.connect();
        return () => { stop(); disconnect(); };
    });
    const masking = $derived(studio.onObject && studio.target.uv_layers?.layers.find(l => l.is_active)?.paint_target === 'Mask');
    const painting = $derived(mode === 'Paint');
    const object = $derived(studio.onObject ? studio.target.uv_layers : null);
    const row = $derived(object ? layerRows(studio.target, []).find(row => row.active) : undefined);
    const held = $derived(studio.painting || !!(object?.active || object?.conflicted || object?.projection_preview));
    // A graph belongs to the layer that is being worked on, and to painting.
    $effect(() => { if (live.editing && (!painting || live.editing.layer !== row?.id || live.editing.mesh !== object?.receiver)) live.close(); });
    const ready = $derived(painting ? studio.paint !== null : studio.sculpt !== null);
</script>
{#if mode === 'MeshEdit'}
    <div class="studio">
        <div class="options interactive" data-ui-region="tool-options" role="toolbar" aria-label="Tool options">
            {#if studio.modeling}<ModelOptions modeling={studio.modeling} />{:else}<p class="hint">Waiting for the renderer.</p>{/if}
        </div>
        {#if studio.modeling}
            <ToolStrip label="Modeling tools" tools={studio.catalog.model_tools} chosen={studio.modelTool} onselect={tool => pickWith({ SetTool: tool })} />
            <aside class="dock interactive" data-ui-region="dock" aria-label="Modeling controls"><ModelPanel modeling={studio.modeling} /></aside>
            {#if studio.modeling.menu}<ModelMenu menu={studio.modeling.menu} at={pointer} />{/if}
        {/if}
    </div>
{:else if mode === 'Paint' || mode === 'Sculpt'}
    <div class="studio">
        <div class="options interactive" data-ui-region="tool-options" role="toolbar" aria-label="Tool options">
            {#if !ready}
                <p class="hint">{!painting && studio.sculptKnown ? 'This build has no sculpting engine.' : 'Waiting for the renderer.'}</p>
            {:else if painting}<PaintOptions {sampleSource} />
            {:else}<SculptOptions />{/if}
        </div>
        {#if ready}
            {#if painting}
                <ToolStrip label="Paint tools" tools={studio.catalog.paint_tools} chosen={studio.paint!.tools.tool} disabled={studio.painting} onselect={tool => paintWith({ SelectTool: { tool } })} />
            {:else}
                <ToolStrip label="Sculpt tools" tools={studio.catalog.sculpt_tools} chosen={studio.sculpt!.tool} disabled={!!studio.mesh?.busy} onselect={tool => sculptWith({ SetTool: { tool } })} />
            {/if}
            <aside class="dock interactive" data-ui-region="dock" aria-label={painting ? 'Paint controls' : 'Sculpt controls'}>
                {#if painting}
                    {#if masking}<Section title="Mask"><MaskShade /></Section>
                    {:else}<Section title="Color"><ColorPicker /></Section>{/if}
                    <Section title="Brushes"><BrushShelf mode="Paint" /></Section>
                    <Section title="Brush settings" open={false}><BrushSettings /></Section>
                    {#if studio.onObject}<Section title="Material" open={false}><MaterialPanel /></Section>
                    {:else}<Section title="Projection"><CanvasPanel /></Section>{/if}
                    <Section title="Layers" note={studio.onObject ? studio.target.target_name ?? undefined : undefined} grow><LayerPanel /></Section>
                    {#if row && object?.receiver != null}
                        <!-- A layer that fills itself unfolds when it is chosen. -->
                        {#key `${object.receiver}:${row.id}`}<Section title={row.live?.filled ? 'Layer material' : 'Automatic masks'} open={!!row.live}><LiveLayer mesh={object.receiver} {row} {held} /></Section>{/key}
                    {/if}
                    {#if studio.onObject}<HeightSection disabled={held} />{/if}
                {:else}<SculptPanel />{/if}
            </aside>
            {#if painting && live.catalog && live.graph && live.editing}
                <GraphPane title={`${live.editing.mask === null ? 'Material' : 'Mask'} of ${row?.name ?? 'the layer'}`} catalog={live.catalog} graph={live.graph} pictures={live.pictures}
                    subject={`${live.editing.mesh}:${live.editing.layer}:${live.editing.mask}`} onchange={(graph, change) => { if (!studio.painting) live.setGraph(graph, change); }}
                    onundo={() => paintWith({ UvLayers: { command: 'Undo' } })} onredo={() => paintWith({ UvLayers: { command: 'Redo' } })} onclose={() => live.close()} />
            {/if}
        {/if}
    </div>
{/if}
