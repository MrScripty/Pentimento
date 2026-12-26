<script lang="ts">
    // The selected object's own material, below whatever is painted on it.
    import { hexToColor } from '$lib/brush-values';
    import { live } from '$lib/live-layer.svelte';
    import { liveCommand } from '$lib/layers';
    import { look, lookWith } from '$lib/look.svelte';
    import { surfaceGraph, surfaces } from '$lib/material-graph';
    import { surface } from '$lib/object-surface.svelte';
    import { paintWith } from '$lib/studio.svelte';
    import { tooltip } from '$lib/tooltip';
    import type { ObjectMaterial } from '$lib/types';
    import Check from './Check.svelte';
    import Menu from './Menu.svelte';
    import Section from './Section.svelte';
    import Slider from './Slider.svelte';
    import Swatch from './Swatch.svelte';
    const shown = $derived(look.state?.material ?? null);
    function set(change: Partial<ObjectMaterial>) {
        if (shown) lookWith({ SetMaterial: { ...shown.material, ...change } });
    }
    // Which nodes there are is told once, when they can be of use.
    let asked = false;
    $effect(() => {
        if (!shown || live.catalog || asked) return;
        asked = true;
        paintWith(liveCommand('ShowMaterials'));
    });
    const kinds = $derived(live.catalog ? surfaces(live.catalog).map(n => ({ value: n.kind, label: n.label })) : []);
    /** Begin with the looks that the object has. */
    function start(kind: string) {
        if (!shown || !live.catalog) return;
        const { color, roughness, metallic, reflectance } = shown.material;
        const [r, g, b] = hexToColor(`#${color.map(v => Math.round(v * 255).toString(16).padStart(2, '0')).join('')}`);
        const graph = surfaceGraph(live.catalog, kind, { color: [r, g, b], roughness, metallic, reflections: reflectance });
        if (graph) surface.start(graph);
    }
</script>
<Section title="Material" note={shown?.name}>
    {#if shown}
        {@const material = shown.material}
        {#if shown.surface}
            <p class="hint">Color, roughness and reflections come from nodes.</p>
            <div class="nodes">
                <button type="button" class="action" aria-pressed={surface.open} disabled={!live.catalog} onclick={() => surface.open ? surface.close() : surface.show()}>{surface.open ? 'Close the nodes' : 'Edit the nodes'}</button>
                <button type="button" class="action" use:tooltip={{ title: 'Remove the nodes', hint: 'The color, roughness and reflections stay. Light no longer enters the object.' }} onclick={() => surface.remove()}>Remove the nodes</button>
            </div>
        {:else}
            <Swatch label="Color" color={material.color} onchange={color => set({ color })} />
            <Slider label="Metallic" value={material.metallic} min={0} max={1} step={0.01} onchange={metallic => set({ metallic })} />
            <Slider label="Roughness" value={material.roughness} min={0} max={1} step={0.01} onchange={roughness => set({ roughness })} />
            <Slider label="Reflections" value={material.reflectance} min={0} max={1} step={0.01} hint="Strength of reflections on what is not metal. Most things have 0.5." onchange={reflectance => set({ reflectance })} />
            {#if kinds.length}<Menu label="Make it of nodes" value="" options={kinds} actions onchange={start} />{/if}
        {/if}
        <Slider label="Opacity" value={material.opacity} min={0} max={1} step={0.01} onchange={opacity => set({ opacity })} />
        <Slider label="Coat" value={material.clearcoat} min={0} max={1} step={0.01} hint="A clear layer like varnish or car paint" onchange={clearcoat => set({ clearcoat })} />
        {#if material.clearcoat > 0}<Slider label="Coat roughness" value={material.clearcoat_roughness} min={0} max={1} step={0.01} onchange={clearcoat_roughness => set({ clearcoat_roughness })} />{/if}
        <Slider label="Glow" value={material.emissive_strength} min={0} max={1000} step={0.1} power={4} hint="Light the object gives off. 1 is white on the screen; more blooms." onchange={emissive_strength => set({ emissive_strength })} />
        {#if material.emissive_strength > 0}<Swatch label="Glow color" color={material.emissive} onchange={emissive => set({ emissive })} />{/if}
        <Check label="Visible from both sides" checked={material.double_sided} onchange={double_sided => set({ double_sided })} />
    {:else}<p class="hint">{(look.state?.selected ?? 0) > 1 ? 'Select a single object to change its material.' : 'Select an object to change its material.'}</p>{/if}
</Section>
<style>
    .nodes { display: flex; gap: 6px; }
    .nodes > button { flex: 1; }
</style>
