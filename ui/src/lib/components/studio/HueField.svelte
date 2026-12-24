<script lang="ts">
    // Choosing a color by its hue, saturation and brightness.
    import { hsvToHex, type Hsv } from '$lib/color';
    let { hsv, disabled = false, onpick, onsettle }: { hsv: Hsv; disabled?: boolean; onpick: (hsv: Hsv) => void; onsettle?: () => void } = $props();
    const pure = $derived(hsvToHex([hsv[0], 1, 1]));
    const shown = $derived(hsvToHex(hsv));
    const clamp = (n: number) => Math.max(0, Math.min(1, n));
    const pick = (next: Hsv) => { if (!disabled) onpick(next); };
    function drag(event: PointerEvent, set: (x: number, y: number) => void) {
        const area = event.currentTarget as HTMLElement;
        if (event.type === 'pointerdown') area.setPointerCapture(event.pointerId);
        else if (!area.hasPointerCapture(event.pointerId)) return;
        const box = area.getBoundingClientRect();
        set(clamp((event.clientX - box.left) / box.width), clamp((event.clientY - box.top) / box.height));
    }
    const field = (event: PointerEvent) => drag(event, (x, y) => pick([hsv[0], x, 1 - y]));
    const hue = (event: PointerEvent) => drag(event, x => pick([Math.min(359.9, x * 360), hsv[1], hsv[2]]));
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
</script>
<div class="field" class:off={disabled} role="slider" tabindex="0" aria-label="Saturation and brightness" aria-valuenow={Math.round(hsv[1] * 100)} aria-valuetext={`Saturation ${Math.round(hsv[1] * 100)}%, brightness ${Math.round(hsv[2] * 100)}%`} style:--pure={pure}
    onpointerdown={field} onpointermove={field} onpointerup={onsettle} onkeydown={fieldKey}><i style:left={`${hsv[1] * 100}%`} style:top={`${(1 - hsv[2]) * 100}%`} style:background={shown}></i></div>
<div class="hue" class:off={disabled} role="slider" tabindex="0" aria-label="Hue" aria-valuemin="0" aria-valuemax="360" aria-valuenow={Math.round(hsv[0])} onpointerdown={hue} onpointermove={hue} onpointerup={onsettle} onkeydown={hueKey}><i style:left={`${hsv[0] / 3.6}%`}></i></div>
<style>
    .field { position: relative; height: 132px; border-radius: 3px; cursor: crosshair; touch-action: none; background: linear-gradient(to top, #000, transparent), linear-gradient(to right, #fff, var(--pure)); }
    .hue { position: relative; height: 14px; border-radius: 3px; cursor: ew-resize; touch-action: none; background: linear-gradient(to right, #f00, #ff0, #0f0, #0ff, #00f, #f0f, #f00); }
    .off { opacity: .5; }
    i { position: absolute; pointer-events: none; border: 2px solid #fff; box-shadow: 0 0 0 1px #000, inset 0 0 0 1px #000; }
    .field i { width: 13px; height: 13px; margin: -7px; border-radius: 50%; }
    .hue i { top: -1px; bottom: -1px; width: 6px; margin-left: -3px; border-radius: 2px; }
</style>
