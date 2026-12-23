<script lang="ts">
    import { colorToHex, hexToColor } from '$lib/brush-values';
    import { hexToHsv, hsvToHex, parseHex, type Hsv } from '$lib/color';
    import { paintWith, studio } from '$lib/studio.svelte';
    import { tooltip } from '$lib/tooltip';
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
    const pure = $derived(hsvToHex([hsv[0], 1, 1]));
    function choose(hex: string, keep = true) {
        if (locked) return;
        sent = hex;
        paintWith({ SetBrushColor: { color: hexToColor(hex) } });
        if (keep) studio.remember(hex);
    }
    function pick(next: Hsv) { if (!locked) { hsv = next; choose(hsvToHex(next), false); } }
    const clamp = (n: number) => Math.max(0, Math.min(1, n));
    function drag(event: PointerEvent, set: (x: number, y: number) => void) {
        const area = event.currentTarget as HTMLElement;
        if (event.type === 'pointerdown') area.setPointerCapture(event.pointerId);
        else if (!area.hasPointerCapture(event.pointerId)) return;
        const box = area.getBoundingClientRect();
        set(clamp((event.clientX - box.left) / box.width), clamp((event.clientY - box.top) / box.height));
    }
    const field = (event: PointerEvent) => drag(event, (x, y) => pick([hsv[0], x, 1 - y]));
    const hue = (event: PointerEvent) => drag(event, x => pick([Math.min(359.9, x * 360), hsv[1], hsv[2]]));
    const keep = () => studio.remember(shown);
    function fieldKey(event: KeyboardEvent) {
        const by = event.shiftKey ? .1 : .01;
        const move = { ArrowLeft: [-by, 0], ArrowRight: [by, 0], ArrowUp: [0, by], ArrowDown: [0, -by] }[event.key];
        if (!move) return;
        event.preventDefault();
        pick([hsv[0], clamp(hsv[1] + move[0]), clamp(hsv[2] + move[1])]);
    }
    function hueKey(event: KeyboardEvent) {
        const by = { ArrowLeft: -1, ArrowDown: -1, ArrowRight: 1, ArrowUp: 1 }[event.key];
        if (!by) return;
        event.preventDefault();
        pick([(hsv[0] + by * (event.shiftKey ? 10 : 1) + 360) % 360, hsv[1], hsv[2]]);
    }
    function typed(event: Event) {
        const input = event.currentTarget as HTMLInputElement;
        const hex = parseHex(input.value);
        if (hex) choose(hex);
        input.value = hex ?? shown;
    }
    // A small working palette: earths and strong pigments, then neutral steps.
    const palette = ['#f4e3c1', '#d9a441', '#c8692e', '#a63a24', '#6e2b1f', '#8f2f58', '#4b3a86', '#24569c', '#1f8a9c', '#2f7d4f', '#8a9a3b', '#5b4630', '#ffffff', '#c6c6c6', '#8e8e8e', '#5a5a5a', '#2c2c2c', '#000000'];
</script>
<div class="field" class:off={locked} role="slider" tabindex="0" aria-label="Saturation and brightness" aria-valuenow={Math.round(hsv[1] * 100)} aria-valuetext={`Saturation ${Math.round(hsv[1] * 100)}%, brightness ${Math.round(hsv[2] * 100)}%`} style:--pure={pure}
    onpointerdown={field} onpointermove={field} onpointerup={keep} onkeydown={fieldKey}><i style:left={`${hsv[1] * 100}%`} style:top={`${(1 - hsv[2]) * 100}%`} style:background={shown}></i></div>
<div class="hue" class:off={locked} role="slider" tabindex="0" aria-label="Hue" aria-valuemin="0" aria-valuemax="360" aria-valuenow={Math.round(hsv[0])} onpointerdown={hue} onpointermove={hue} onpointerup={keep} onkeydown={hueKey}><i style:left={`${hsv[0] / 3.6}%`}></i></div>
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
    .field { position: relative; height: 132px; border-radius: 3px; cursor: crosshair; touch-action: none; background: linear-gradient(to top, #000, transparent), linear-gradient(to right, #fff, var(--pure)); }
    .hue { position: relative; height: 14px; border-radius: 3px; cursor: ew-resize; touch-action: none; background: linear-gradient(to right, #f00, #ff0, #0f0, #0ff, #00f, #f0f, #f00); }
    .off { opacity: .5; }
    i { position: absolute; pointer-events: none; border: 2px solid #fff; box-shadow: 0 0 0 1px #000, inset 0 0 0 1px #000; }
    .field i { width: 13px; height: 13px; margin: -7px; border-radius: 50%; }
    .hue i { top: -1px; bottom: -1px; width: 6px; margin-left: -3px; border-radius: 2px; }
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
