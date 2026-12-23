<script lang="ts">
    // What the chosen paint tool offers, in reach along the top.
    import { bridge } from '$lib/bridge';
    import { paintWith, setDynamics, setFill, studio } from '$lib/studio.svelte';
    import type { ColorSampleSource } from '$lib/types';
    import Check from './Check.svelte';
    import Choice from './Choice.svelte';
    import History from './History.svelte';
    import Icon from './Icon.svelte';
    import Menu from './Menu.svelte';
    import Mirror from './Mirror.svelte';
    import PaintOperations from './PaintOperations.svelte';
    import Slider from './Slider.svelte';
    let { sampleSource }: { sampleSource: ColorSampleSource } = $props();
    const brush = $derived(studio.paint!);
    const tools = $derived(brush.tools);
    const info = $derived(studio.catalog.paint_tools.find(t => t.tool === tools.tool));
    const locked = $derived(studio.painting);
    const strokes = $derived(!['Fill', 'Gradient', 'Picker'].includes(tools.tool));
    const lays = $derived(['Brush', 'Fill', 'Gradient'].includes(tools.tool));
    const areas = $derived(studio.catalog.fill_areas.filter(a => studio.onObject || a.on_canvas));
</script>
<Choice label="Paint on" value={studio.onObject ? 'DirectUv' : 'Canvas'} disabled={locked}
    options={[
        { value: 'DirectUv', label: '3D surface', hint: 'The brush lies on the surface and follows its curves.', disabled: !studio.target.direct_available || studio.target.uv_layers?.projection_preview },
        { value: 'Canvas', label: 'Canvas', hint: 'Paint a flat canvas, then project it onto the objects behind it.' },
    ]} onchange={target => paintWith({ SetTarget: { target } })} />
<div class="current">{#if info}<Icon path={info.icon} size={18} />{info.label}{/if}</div>
{#if strokes}
    <div class="wide"><Slider label="Size" value={brush.size} min={1} max={512} step={brush.size < 10 ? 0.1 : 1} power={2.5} unit={studio.onObject ? 'cm' : 'px'} disabled={locked} hint="Width of the brush. [ and ] change it too." onchange={size => paintWith({ SetBrushSize: { size } })} /></div>
{/if}
{#if tools.tool !== 'Picker'}
    <div class="wide"><Slider label={strokes && !lays && tools.tool !== 'Eraser' ? 'Strength' : 'Opacity'} value={Math.round(brush.opacity * 100)} min={0} max={100} unit="%" disabled={locked} hint="Most the whole stroke covers. Keys 1 to 0 set it." onchange={v => paintWith({ SetBrushOpacity: { opacity: v / 100 } })} /></div>
{/if}
{#if strokes}
    <div class="wide"><Slider label="Flow" value={Math.round(brush.dynamics.flow * 100)} min={1} max={100} unit="%" disabled={locked} hint="Paint each dab lays. Low flow builds up slowly." onchange={v => setDynamics({ flow: v / 100 })} /></div>
{/if}
{#if tools.tool === 'Fill'}
    <div class="wide"><Menu label="Fill area" value={tools.fill.area} disabled={locked} options={areas.map(a => ({ value: a.area, label: a.label }))} onchange={area => setFill({ area })} /></div>
    {#if tools.fill.area === 'Similar'}
        <div class="wide"><Slider label="Tolerance" value={Math.round(tools.fill.tolerance * 100)} min={0} max={100} unit="%" disabled={locked} onchange={v => setFill({ tolerance: v / 100 })} /></div>
        <Check label="Judge all layers" checked={tools.fill.sample_all} disabled={locked} onchange={sample_all => setFill({ sample_all })} />
    {/if}
{:else if tools.tool === 'Gradient'}
    <Choice label="Gradient shape" value={tools.fill.radial ? 'radial' : 'linear'} disabled={locked} options={[{ value: 'linear', label: 'Straight' }, { value: 'radial', label: 'Round' }]} onchange={shape => setFill({ radial: shape === 'radial' })} />
    <Check label="Fade out" checked={tools.fill.fade} disabled={locked} hint="End in nothing instead of the second color." onchange={fade => setFill({ fade })} />
{:else if tools.tool === 'Picker'}
    <Choice label="Pick from" value={sampleSource} disabled={locked} options={[{ value: 'VisibleLayers', label: 'All layers' }, { value: 'ActiveLayer', label: 'Active layer' }]} onchange={source => paintWith({ SetColorSampleSource: { source } })} />
{/if}
{#if lays}
    <div class="wide"><Menu label="Brush blending" value={tools.blend} disabled={locked} options={studio.catalog.blend_modes.map(m => ({ value: m.mode, label: m.label }))} onchange={mode => paintWith({ SetBrushBlend: { mode } })} /></div>
{/if}
{#if strokes}
    <div class="wide"><Slider label="Steady" value={Math.round(tools.stabilizer * 100)} min={0} max={100} unit="%" disabled={locked} hint="The brush trails the pointer, which smooths shaky lines." onchange={v => paintWith({ SetStabilizer: { amount: v / 100 } })} /></div>
    <Mirror axes={tools.symmetry} flat={!studio.onObject} disabled={locked} onchange={axes => paintWith({ SetSymmetry: { axes } })} />
{/if}
{#if tools.tool === 'Clone' && !tools.clone_source}<p class="hint">Ctrl-click where to copy from.</p>{/if}
<span class="spring"></span>
<PaintOperations />
<History canUndo={studio.canUndo && !locked} canRedo={studio.canRedo && !locked} onundo={() => bridge.paintCommand('Undo')} onredo={() => bridge.paintCommand('Redo')} />
