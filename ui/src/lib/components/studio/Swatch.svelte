<script lang="ts">
    // A color as a small area that opens hue, saturation and brightness below it.
    import { hexToHsv, hsvToHex, parseHex, type Hsv } from '$lib/color';
    import Slider from './Slider.svelte';
    type Rgb = [number, number, number];
    let { label, color, onchange }: { label: string; color: Rgb; onchange: (color: Rgb) => void } = $props();
    const byte = (v: number) => Math.round(Math.max(0, Math.min(1, v)) * 255);
    const toHex = (rgb: Rgb) => `#${rgb.map(v => byte(v).toString(16).padStart(2, '0')).join('')}`;
    const accepted = $derived(toHex(color));
    let open = $state(false);
    // Hue and saturation of the last choice outlive black, white and grey, which have none.
    let hsv = $state<Hsv>([0, 0, 0]);
    let sent = '';
    $effect(() => {
        if (accepted === sent) return;
        sent = accepted;
        const next = hexToHsv(accepted);
        hsv = [next[1] === 0 || next[2] === 0 ? hsv[0] : next[0], next[2] === 0 ? hsv[1] : next[1], next[2]];
    });
    function choose(hex: string) {
        sent = hex;
        const part = (at: number) => parseInt(hex.slice(at, at + 2), 16) / 255;
        onchange([part(1), part(3), part(5)]);
    }
    function pick(at: 0 | 1 | 2, value: number) {
        const next: Hsv = [...hsv];
        next[at] = value;
        hsv = next;
        choose(hsvToHex(next));
    }
    function typed(event: Event) {
        const input = event.currentTarget as HTMLInputElement;
        const hex = parseHex(input.value);
        if (hex) choose(hex);
        input.value = hex ?? accepted;
    }
</script>
<div class="row">
    <button type="button" aria-expanded={open} aria-label={`${label}: ${accepted}`} onclick={() => open = !open}><span class="chip" style:background={accepted}></span>{label}</button>
    <input aria-label={`${label} as hex`} value={accepted} spellcheck="false" onchange={typed} onkeydown={event => { if (event.key === 'Enter') event.currentTarget.blur(); }} />
</div>
{#if open}
    <Slider label="Hue" value={hsv[0]} min={0} max={359} unit="°" onchange={value => pick(0, value)} />
    <Slider label="Saturation" value={hsv[1]} min={0} max={1} step={0.01} onchange={value => pick(1, value)} />
    <Slider label="Brightness" value={hsv[2]} min={0} max={1} step={0.01} onchange={value => pick(2, value)} />
{/if}
<style>
    .row { display: flex; gap: 6px; height: 26px; }
    button { flex: 1; display: flex; align-items: center; gap: 8px; min-width: 0; padding: 0 6px; border: none; border-radius: 3px; background: var(--well); color: var(--text); font: inherit; text-align: left; cursor: pointer; }
    button:hover { box-shadow: inset 0 0 0 1px var(--edge); }
    .chip { flex: none; width: 28px; height: 16px; border-radius: 2px; box-shadow: inset 0 0 0 1px var(--edge); }
    input { width: 72px; padding: 0 6px; border: none; border-radius: 3px; background: var(--well); color: var(--text); font: inherit; }
</style>
