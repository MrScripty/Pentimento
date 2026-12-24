<script lang="ts">
    // The selected object's own material, below whatever is painted on it.
    import { look, lookWith } from '$lib/look.svelte';
    import type { ObjectMaterial } from '$lib/types';
    import Check from './Check.svelte';
    import Section from './Section.svelte';
    import Slider from './Slider.svelte';
    import Swatch from './Swatch.svelte';
    const shown = $derived(look.state?.material ?? null);
    function set(change: Partial<ObjectMaterial>) {
        if (shown) lookWith({ SetMaterial: { ...shown.material, ...change } });
    }
</script>
<Section title="Material" note={shown?.name}>
    {#if shown}
        {@const material = shown.material}
        <Swatch label="Color" color={material.color} onchange={color => set({ color })} />
        <Slider label="Metallic" value={material.metallic} min={0} max={1} step={0.01} onchange={metallic => set({ metallic })} />
        <Slider label="Roughness" value={material.roughness} min={0} max={1} step={0.01} onchange={roughness => set({ roughness })} />
        <Slider label="Reflections" value={material.reflectance} min={0} max={1} step={0.01} hint="Strength of reflections on what is not metal. Most things have 0.5." onchange={reflectance => set({ reflectance })} />
        <Slider label="Opacity" value={material.opacity} min={0} max={1} step={0.01} onchange={opacity => set({ opacity })} />
        <Slider label="Coat" value={material.clearcoat} min={0} max={1} step={0.01} hint="A clear layer like varnish or car paint" onchange={clearcoat => set({ clearcoat })} />
        {#if material.clearcoat > 0}<Slider label="Coat roughness" value={material.clearcoat_roughness} min={0} max={1} step={0.01} onchange={clearcoat_roughness => set({ clearcoat_roughness })} />{/if}
        <Slider label="Glow" value={material.emissive_strength} min={0} max={1000} step={0.1} power={4} hint="Light the object gives off. 1 is white on the screen; more blooms." onchange={emissive_strength => set({ emissive_strength })} />
        {#if material.emissive_strength > 0}<Swatch label="Glow color" color={material.emissive} onchange={emissive => set({ emissive })} />{/if}
        <Check label="Visible from both sides" checked={material.double_sided} onchange={double_sided => set({ double_sided })} />
    {:else}<p class="hint">{(look.state?.selected ?? 0) > 1 ? 'Select a single object to change its material.' : 'Select an object to change its material.'}</p>{/if}
</Section>
