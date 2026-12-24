<script lang="ts">
    import { sculptWith, studio } from '$lib/studio.svelte';
    import Choice from './Choice.svelte';
    import History from './History.svelte';
    import Icon from './Icon.svelte';
    import Mirror from './Mirror.svelte';
    import Slider from './Slider.svelte';
    const brush = $derived(studio.sculpt!);
    const info = $derived(studio.catalog.sculpt_tools.find(t => t.tool === brush.tool));
    const locked = $derived(studio.sculpting);
    const moves = $derived(info?.group === 'Move');
    // Tools that raise by default have an opposite; Ctrl gives it for one stroke.
    const opposite = $derived(({ Mask: ['Protect', 'Release'], Pinch: ['Gather', 'Spread'], Crease: ['Groove', 'Ridge'], Smooth: null, Flatten: null, Fill: null, Scrape: null } as Record<string, [string, string] | null>)[brush.tool] ?? (moves || ['Smooth', 'Flatten', 'Fill', 'Scrape'].includes(brush.tool) ? null : ['Raise', 'Carve']));
</script>
<div class="current">{#if info}<Icon path={info.icon} size={18} />{info.label}{/if}</div>
<div class="wide"><Slider label="Radius" value={brush.radius} min={0.01} max={10} step={0.01} power={3} disabled={locked} hint="In the units of the mesh. F, then move, sets it on the surface." onchange={radius => sculptWith({ SetRadius: { radius } })} /></div>
<div class="wide"><Slider label="Strength" value={Math.round(brush.strength * 100)} min={0} max={100} unit="%" disabled={locked} hint="Shift F, then move, sets it on the surface." onchange={v => sculptWith({ SetStrength: { strength: v / 100 } })} /></div>
{#if !moves && brush.tool !== 'Mask'}
    <div class="wide"><Slider label="Smoothing" value={Math.round(brush.autosmooth * 100)} min={0} max={100} unit="%" disabled={locked} hint="Evens out small ripples behind the brush. Lower it to keep sharp detail." onchange={v => sculptWith({ SetAutoSmooth: { amount: v / 100 } })} /></div>
{/if}
{#if opposite}
    <Choice label="Direction" value={brush.subtract ? 'down' : 'up'} disabled={locked} options={[{ value: 'up', label: opposite[0], hint: 'Hold Ctrl for the opposite.' }, { value: 'down', label: opposite[1], hint: 'Hold Ctrl for the opposite.' }]} onchange={way => sculptWith({ SetSubtract: { subtract: way === 'down' } })} />
{/if}
<div class="wide"><Slider label="Steady" value={Math.round(brush.stabilizer * 100)} min={0} max={100} unit="%" disabled={locked} hint="The brush trails the pointer, which smooths shaky lines." onchange={v => sculptWith({ SetStabilizer: { amount: v / 100 } })} /></div>
<Mirror axes={brush.symmetry} disabled={locked} onchange={axes => sculptWith({ SetSymmetry: { axes } })} />
<span class="spring"></span>
<p class="hint">Shift smooths, Ctrl reverses</p>
<History canUndo={!locked && studio.history.undo_strokes > 0} canRedo={!locked && studio.history.redo_strokes > 0} onundo={() => sculptWith('Undo')} onredo={() => sculptWith('Redo')} />
