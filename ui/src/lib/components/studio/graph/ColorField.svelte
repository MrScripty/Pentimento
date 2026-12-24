<script lang="ts">
    // One color of a material. The picker unfolds in place, so it is never cut off.
    import { colorToHex, hexToColor } from '$lib/brush-values';
    import { hexToHsv, hsvToHex, parseHex, type Hsv } from '$lib/color';
    import type { Triple } from '$lib/material-graph';
    import HueField from '../HueField.svelte';
    let { label, value, onchange }: { label: string; value: Triple; onchange: (value: Triple) => void } = $props();
    let open = $state(false);
    // Hue and saturation of the last choice outlive black, white and grey, which have none.
    let hsv = $state<Hsv>([0, 0, 0]);
    const hex = $derived(colorToHex(value));
    $effect(() => {
        if (hsvToHex(hsv) === hex) return;
        const next = hexToHsv(hex);
        hsv = [next[1] === 0 || next[2] === 0 ? hsv[0] : next[0], next[2] === 0 ? hsv[1] : next[1], next[2]];
    });
    function choose(next: string) {
        const [r, g, b] = hexToColor(next);
        onchange([r, g, b]);
    }
    function pick(next: Hsv) { hsv = next; choose(hsvToHex(next)); }
    function typed(event: Event) {
        const input = event.currentTarget as HTMLInputElement;
        const next = parseHex(input.value);
        if (next) choose(next);
        input.value = next ?? hex;
    }
</script>
<div class="color">
    <button type="button" class="swatch" aria-expanded={open} aria-label={`${label}: ${hex}`} onclick={() => open = !open}><span>{label}</span><i style:background={hex}></i></button>
    {#if open}
        <HueField {hsv} onpick={pick} />
        <input class="text" aria-label={`${label} as hex`} value={hex} spellcheck="false" onchange={typed} />
    {/if}
</div>
<style>
    .color { display: flex; flex-direction: column; gap: 5px; }
    .swatch { display: flex; align-items: center; justify-content: space-between; height: 26px; padding: 0 4px 0 8px; border: none; border-radius: 3px; background: var(--well); color: var(--text); font: inherit; cursor: pointer; }
    .swatch:hover { box-shadow: inset 0 0 0 1px var(--edge); }
    i { width: 62px; height: 18px; border-radius: 2px; box-shadow: inset 0 0 0 1px rgb(255 255 255 / .18); }
</style>
