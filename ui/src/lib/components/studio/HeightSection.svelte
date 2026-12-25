<script lang="ts">
    // Height painted on an object: how it is shown, and turning it into real geometry.
    import { onMount } from 'svelte';
    import { heightWith, paintedHeight, showHeight, suggestedDetail } from '$lib/painted-height.svelte';
    import type { PaintedHeightView } from '$lib/types';
    import Check from './Check.svelte';
    import Choice from './Choice.svelte';
    import Menu from './Menu.svelte';
    import Section from './Section.svelte';
    import Slider from './Slider.svelte';
    let { disabled = false }: { disabled?: boolean } = $props();
    onMount(() => paintedHeight.connect());
    const object = $derived(paintedHeight.object);
    const count = new Intl.NumberFormat('en-US');
    const views: { value: PaintedHeightView; label: string; hint: string }[] = [
        { value: 'Hidden', label: 'Off', hint: 'Does not show the height.' },
        { value: 'Relief', label: 'Shading', hint: 'Shows the height as light and shade. The surface keeps its shape.' },
        { value: 'Displaced', label: 'Real shape', hint: 'Moves the shown surface, so its outline and shadows follow. The geometry of the object stays as it is.' },
    ];
    let chosen = $state<number | null>(null);
    let keep = $state(false);
    const detail = $derived(object ? Math.min(chosen ?? suggestedDetail(object), object.faces.length - 1) : 0);
    const name = $derived(object?.object);
    // Another object starts with what suits it.
    $effect(() => { void name; chosen = null; });
    const details = $derived((object?.faces ?? []).map((faces, splits) => ({
        value: splits,
        label: `${splits === 0 ? 'As it is' : 'Finer'}: ${count.format(faces)} triangles${splits === object?.detailed ? ', all details' : ''}`,
    })));
</script>
{#if object?.painted}
    {@const { settings } = object}
    <Section title="Painted height" note={object.shown_faces ? `${count.format(object.shown_faces)} triangles` : undefined}>
        {#if object.busy}<p class="notice" role="status">{object.busy}</p>{/if}
        <Choice label="Show height" value={settings.view} options={views} {disabled} onchange={view => showHeight({ view })} />
        {#if settings.view !== 'Hidden'}
            <Slider label="Strength" value={settings.amount} min={-10} max={10} step={0.05} unit="×" {disabled} hint="1 is the height as it was painted. Below zero, hills become hollows." onchange={amount => showHeight({ amount })} />
        {/if}
        {#if settings.view === 'Displaced'}
            <Check label="More triangles on screen" checked={settings.finer} {disabled} hint="Shows fine height on objects with few triangles. The object itself keeps its own." onchange={finer => showHeight({ finer })} />
        {/if}
        {#if settings.view === 'Hidden'}
            <p class="hint">Show the height to turn it into geometry.</p>
        {:else}
            <h3>Turn into geometry</h3>
            <Menu label="Detail" value={detail} options={details} disabled={disabled || !!object.busy} onchange={splits => chosen = splits} />
            <Check label="Keep the painted height" checked={keep} {disabled} hint="It stays on its layers, switched off so that it does not show twice. Otherwise it is removed from all visible layers. Color and roughness stay in any case." onchange={on => keep = on} />
            <button type="button" class="action strong" disabled={disabled || !!object.busy || settings.amount === 0} onclick={() => heightWith({ Bake: { splits: detail, keep_height: keep } })}>Bake into geometry</button>
        {/if}
    </Section>
{/if}
