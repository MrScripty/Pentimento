<script lang="ts">
    import { modelWith, pickWith, studio } from '$lib/studio.svelte';
    import type { ModelingState } from '$lib/types';
    import Check from './Check.svelte';
    import Choice from './Choice.svelte';
    import History from './History.svelte';
    import Icon from './Icon.svelte';
    import Slider from './Slider.svelte';
    let { modeling }: { modeling: ModelingState } = $props();
    const info = $derived(studio.catalog.model_tools.find(t => t.tool === studio.modelTool));
</script>
<div class="current">{#if info}<Icon path={info.icon} size={18} />{info.label}{/if}</div>
<Choice label="Select" value={studio.elements} options={[
    { value: 'Vertex', label: 'Vertices', hint: 'Key 1' }, { value: 'Edge', label: 'Edges', hint: 'Key 2' }, { value: 'Face', label: 'Faces', hint: 'Key 3' },
]} onchange={mode => pickWith({ SetSelectionMode: mode })} />
<Check label="See through" checked={modeling.see_through} hint="Show and select what lies behind the surface, too. Alt Z" onchange={on => modelWith({ SetSeeThrough: on })} />
<div class="wide"><Slider label="Soft radius" value={modeling.soft_radius} min={0} max={10} step={0.01} power={3} hint="How far around the selection the surface follows when you move, rotate or scale. O switches it, and scrolling changes it while you drag." onchange={radius => modelWith({ SetSoftRadius: radius })} /></div>
{#if modeling.running}<p class="running" role="status">{modeling.running}</p>{:else}<span class="spring"></span>{/if}
<History canUndo={modeling.can_undo} canRedo={modeling.can_redo} onundo={() => modelWith('Undo')} onredo={() => modelWith('Redo')} />
<style>.running { flex: 1; min-width: 0; margin: 0; overflow: hidden; white-space: nowrap; text-overflow: ellipsis; color: var(--text); }</style>
