<script lang="ts">
    // Fewer faces from those that are there.
    import { sculptWith, studio } from '$lib/studio.svelte';
    import Choice from './Choice.svelte';
    import RebuildPreview from './RebuildPreview.svelte';
    import Slider from './Slider.svelte';
    const locked = $derived(studio.sculpting);
    let keep = $state(50);
    // Quads stay quads unless asked otherwise.
    let chosen = $state<'Quads' | 'Triangles' | null>(null);
    const into = $derived(chosen ?? (studio.mesh?.quads ? 'Quads' : 'Triangles'));
    let limit = $state<'Share' | 'Distance'>('Share');
    let distance = $state(0.1);
    let previewing = $state(false);
    const settings = $derived({ ratio: keep / 100, quads: into === 'Quads', deviation: limit === 'Distance' ? distance / 100 : null });
</script>
<Choice label="Reduce to" value={into} disabled={locked} options={[
    { value: 'Quads', label: 'Quads', hint: 'Joins the quads that are there. Edge loops and sharp edges stay, and flat areas lose most faces. An object of triangles is paired to quads first.' },
    { value: 'Triangles', label: 'Triangles', hint: 'Needs the fewest faces for a shape.' },
]} onchange={v => chosen = v} />
<Choice label="Reduce until" value={limit} disabled={locked} options={[
    { value: 'Share', label: 'Share of faces' },
    { value: 'Distance', label: 'Distance limit', hint: 'Removes as many faces as this distance allows.' },
]} onchange={v => limit = v} />
<div class="line">
    {#if limit === 'Share'}
        <Slider label="Keep" value={keep} min={1} max={99} unit="%" disabled={locked} hint="Removes faces where the shape needs them least." onchange={v => keep = v} />
    {:else}
        <Slider label="Stay within" value={distance} min={0.001} max={5} step={0.001} power={3} unit="%" disabled={locked} hint="How far the new surface may be from the old one anywhere, as a part of the object’s longest side." onchange={v => distance = v} />
    {/if}
    {#if !previewing}<button type="button" class="action" disabled={locked} onclick={() => sculptWith({ Operation: { operation: { Decimate: settings } } })}>Reduce</button>{/if}
</div>
<RebuildPreview rebuild={{ Reduce: settings }} bind:on={previewing} />
