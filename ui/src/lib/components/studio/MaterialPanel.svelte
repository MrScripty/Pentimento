<script lang="ts">
    // Which surface properties a stroke lays on an object.
    import { setMaterial, studio } from '$lib/studio.svelte';
    import Check from './Check.svelte';
    import Slider from './Slider.svelte';
    const material = $derived(studio.paint!.tools.material);
    const locked = $derived(studio.painting);
    const percent = (value: number | null) => Math.round((value ?? 0) * 100);
</script>
<Check label="Paint color" checked={material.color} disabled={locked} onchange={color => setMaterial({ color })} />
<Check label="Paint roughness" checked={material.roughness !== null} disabled={locked} onchange={on => setMaterial({ roughness: on ? 0.5 : null })} />
{#if material.roughness !== null}<Slider label="Roughness" value={percent(material.roughness)} min={0} max={100} unit="%" hint="0% is polished, 100% is matte." disabled={locked} onchange={v => setMaterial({ roughness: v / 100 })} />{/if}
<Check label="Paint metal" checked={material.metallic !== null} disabled={locked} onchange={on => setMaterial({ metallic: on ? 1 : null })} />
{#if material.metallic !== null}<Slider label="Metal" value={percent(material.metallic)} min={0} max={100} unit="%" disabled={locked} onchange={v => setMaterial({ metallic: v / 100 })} />{/if}
