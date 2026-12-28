<script lang="ts">
    import { colorToHex, hexToColor } from '$lib/brush-values';
    import { hexToHsv, hsvToHex, parseHex, type Hsv } from '$lib/color';
    import { paintWith, studio } from '$lib/studio.svelte';
    import { tooltip } from '$lib/tooltip';
    import HueField from './HueField.svelte';
    import Icon from './Icon.svelte';
    // Hue and saturation of the last choice outlive black, white and grey, which have none.
    let hsv = $state<Hsv>([0, 0, 0]);
    let sent = '';
    const accepted = $derived(studio.paint ? colorToHex(studio.paint.color) : '#000000');
    const second = $derived(studio.paint ? colorToHex(studio.paint.tools.secondary) : '#ffffff');
    const locked = $derived(studio.painting);
    $effect(() => {
        void studio.reports;
        if (accepted === sent) return;
        sent = accepted;
        const next = hexToHsv(accepted);
        hsv = [next[1] === 0 || next[2] === 0 ? hsv[0] : next[0], next[2] === 0 ? hsv[1] : next[1], next[2]];
    });
    const shown = $derived(hsvToHex(hsv));
    function choose(hex: string, keep = true) {
        if (locked) return;
        // A drag has already set HSV. A swatch or typed hex still needs
        // the accepted value, even when the engine returns the exact request.
        sent = keep ? '' : hex;
        paintWith({ SetBrushColor: { color: hexToColor(hex) } });
        if (keep) studio.remember(hex);
    }
    function pick(next: Hsv) { if (!locked) { hsv = next; choose(hsvToHex(next), false); } }
    const keep = () => studio.remember(shown);
    function typed(event: Event) {
        const input = event.currentTarget as HTMLInputElement;
        const hex = parseHex(input.value);
        if (hex) choose(hex);
        input.value = hex ?? shown;
    }
    // A small working palette: earths and strong pigments, then neutral steps.
    const palette = ['#f4e3c1', '#d9a441', '#c8692e', '#a63a24', '#6e2b1f', '#8f2f58', '#4b3a86', '#24569c', '#1f8a9c', '#2f7d4f', '#8a9a3b', '#5b4630', '#ffffff', '#c6c6c6', '#8e8e8e', '#5a5a5a', '#2c2c2c', '#000000'];
</script>
<HueField {hsv} disabled={locked} onpick={pick} onsettle={keep} />
<div class="row">
    <div class="pair">
        <button type="button" class="second" aria-label={`Second color ${second}. Swap`} disabled={locked} style:background={second} onclick={() => paintWith('SwapColors')}></button>
        <span class="first" style:background={shown}></span>
    </div>
    <button type="button" class="tool" aria-label="Swap colors" disabled={locked} use:tooltip={{ title: 'Swap colors', key: 'X', hint: 'Gradients run from the first color to the second.' }} onclick={() => paintWith('SwapColors')}><Icon name="swap" size={18} /></button>
    <input class="text" type="text" aria-label="Hex color" maxlength="7" spellcheck="false" value={shown} disabled={locked} onchange={typed} onfocus={event => event.currentTarget.select()} onkeydown={event => { if (event.key === 'Enter') event.currentTarget.blur(); }} />
</div>
<div class="swatches" role="group" aria-label="Palette">
    {#each palette as color}<button type="button" aria-label={`Use ${color}`} disabled={locked} style:background={color} onclick={() => choose(color)}></button>{/each}
    {#each studio.recent.slice(0, 9) as color}<button type="button" aria-label={`Use recent ${color}`} disabled={locked} style:background={color} onclick={() => choose(color)}></button>{/each}
</div>
<style>
    .row { display: flex; align-items: center; gap: 6px; }
    .pair { position: relative; width: 54px; height: 32px; }
    .pair > * { position: absolute; border: 1px solid #000; box-shadow: inset 0 0 0 1px rgb(255 255 255 / .35); border-radius: 2px; padding: 0; }
    .first { left: 0; top: 0; width: 34px; height: 24px; }
    .second { right: 0; bottom: 0; width: 30px; height: 22px; cursor: pointer; }
    .text { flex: 1; min-width: 0; }
    .swatches { display: grid; grid-template-columns: repeat(9, 1fr); gap: 2px; }
    .swatches button { height: 18px; padding: 0; border: 1px solid rgb(0 0 0 / .5); border-radius: 2px; cursor: pointer; }
    .swatches button:hover { box-shadow: 0 0 0 1px #fff; }
</style>
