<script lang="ts">
    // A bar that shows its value, moves by dragging and takes an exact number.
    import { studio } from '$lib/studio.svelte';
    import { fromTravel, toTravel } from '$lib/color';
    import { tooltip } from '$lib/tooltip';
    interface Props {
        label: string; value: number; min: number; max: number; step?: number; unit?: string;
        /** Above 1, small values get more of the bar. */
        power?: number;
        hint?: string; disabled?: boolean; onchange: (value: number) => void;
    }
    let { label, value, min, max, step = 1, unit = '', power = 1, hint, disabled = false, onchange }: Props = $props();
    const TRAVEL = 1000;
    let shown = $state(0);
    $effect(() => {
        // A refused edit is reported with the old value, which must come back too.
        void studio.reports; void disabled;
        shown = value;
    });
    const places = $derived(Math.max(0, Math.ceil(-Math.log10(step) - 1e-9)));
    const travel = $derived(toTravel(shown, min, max, power));
    const snap = (next: number) => Number(Math.max(min, Math.min(max, Math.round(next / step) * step)).toFixed(places + 1));
    function set(next: number) {
        if (disabled || !Number.isFinite(next)) return;
        shown = next;
        onchange(next);
    }
    function type(event: Event) {
        const input = event.currentTarget as HTMLInputElement;
        if (!Number.isFinite(input.valueAsNumber)) { input.value = String(shown); return; }
        set(Math.max(min, Math.min(max, input.valueAsNumber)));
        input.value = String(shown);
    }
    function key(event: KeyboardEvent) {
        const steps = { ArrowUp: 1, ArrowRight: 1, ArrowDown: -1, ArrowLeft: -1, PageUp: 10, PageDown: -10 }[event.key];
        if (steps === undefined) return;
        event.preventDefault();
        // On a stretched bar one step at the small end is finer than one step of travel.
        const by = power === 1 ? steps * step : Math.sign(steps) * Math.max(step, shown * 0.02 * Math.abs(steps));
        set(snap(shown + by));
    }
    // Dragging anywhere moves the value. A click on the number opens it for typing.
    let number: HTMLInputElement;
    let pressed: { x: number; moved: boolean } | null = null;
    const valueAt = (event: PointerEvent) => {
        const box = (event.currentTarget as HTMLElement).getBoundingClientRect();
        return snap(fromTravel((event.clientX - box.left) / box.width, min, max, power));
    };
    function down(event: PointerEvent) {
        if (disabled || event.button !== 0 || document.activeElement === number) return;
        event.preventDefault();
        (event.currentTarget as HTMLElement).setPointerCapture(event.pointerId);
        pressed = { x: event.clientX, moved: false };
    }
    function move(event: PointerEvent) {
        if (!pressed || (!pressed.moved && Math.abs(event.clientX - pressed.x) < 3)) return;
        pressed.moved = true;
        const next = valueAt(event);
        if (next !== shown) set(next);
    }
    function up(event: PointerEvent) {
        if (!pressed) return;
        const { moved } = pressed;
        pressed = null;
        if (moved) return;
        if (event.clientX >= number.getBoundingClientRect().left) number.focus(); else set(valueAt(event));
    }
    // Enter and Escape hand the keyboard back to the viewport.
    function leave(event: KeyboardEvent) {
        const input = event.currentTarget as HTMLInputElement;
        if (event.key === 'Escape') { input.value = String(Number(shown.toFixed(places))); event.stopPropagation(); }
        if (event.key === 'Enter' || event.key === 'Escape') input.blur();
    }
</script>
<!-- The range input carries the keyboard and the accessible value; the pointer is handled for both. -->
<!-- svelte-ignore a11y_no_static_element_interactions -->
<div class="slider" onpointerdown={down} onpointermove={move} onpointerup={up} onpointercancel={() => pressed = null} class:off={disabled} style:--fill={`${travel * 100}%`} use:tooltip={hint ? { title: label, hint } : null}>
    <span class="name" aria-hidden="true">{label}</span>
    <input class="bar" type="range" aria-label={label} aria-valuetext={`${shown}${unit ? ` ${unit}` : ''}`} min="0" max={TRAVEL} step="1" {disabled} value={Math.round(travel * TRAVEL)}
        oninput={event => set(snap(fromTravel(event.currentTarget.valueAsNumber / TRAVEL, min, max, power)))} onkeydown={key} />
    <input bind:this={number} class="number" style:min-width={`${String(Math.trunc(max)).length + 1}ch`} type="number" aria-label={`${label} value`} {min} {max} step="any" {disabled} value={Number(shown.toFixed(places))} onchange={type} onfocus={event => event.currentTarget.select()} onkeydown={leave} />
    <span class="unit" aria-hidden="true">{unit}</span>
</div>
<style>
    .slider { cursor: ew-resize; touch-action: none; position: relative; display: flex; align-items: center; height: 26px; border-radius: 3px; overflow: hidden; background: linear-gradient(to right, var(--fill-color) var(--fill), var(--well) var(--fill)); }
    .slider:hover { box-shadow: inset 0 0 0 1px var(--edge); }
    .slider:focus-within { box-shadow: inset 0 0 0 1px var(--accent); }
    .off { opacity: .45; cursor: default; }
    .name { position: absolute; left: 8px; max-width: calc(100% - 78px); overflow: hidden; white-space: nowrap; text-overflow: ellipsis; pointer-events: none; }
    .bar { position: absolute; inset: 0; width: 100%; height: 100%; margin: 0; opacity: 0; pointer-events: none; }
    .number { position: relative; margin-left: auto; width: 48px; border: none; background: transparent; color: var(--text); font: inherit; font-variant-numeric: tabular-nums; text-align: right; padding: 0 0 0 4px; height: 100%; appearance: textfield; -moz-appearance: textfield; cursor: inherit; }
    .number::-webkit-inner-spin-button { appearance: none; }
    .number:focus { outline: none; cursor: text; background: var(--panel); }
    .unit { position: relative; pointer-events: none; min-width: 6px; padding: 0 8px 0 3px; color: var(--muted); }
</style>
