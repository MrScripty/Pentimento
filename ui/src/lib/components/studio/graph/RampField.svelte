<script lang="ts">
    // Colors along a line. A click on the bar adds one, dragging moves it.
    import { colorToHex } from '$lib/brush-values';
    import type { RampStop, Triple } from '$lib/material-graph';
    import { tooltip } from '$lib/tooltip';
    import Icon from '../Icon.svelte';
    import Slider from '../Slider.svelte';
    import ColorField from './ColorField.svelte';
    const MOST = 16;
    let { label, value, onchange }: { label: string; value: RampStop[]; onchange: (value: RampStop[]) => void } = $props();
    let chosen = $state(0);
    let bar: HTMLElement;
    const at = $derived(Math.min(chosen, value.length - 1));
    const stop = $derived(value[at]);
    const clamp = (n: number) => Math.max(0, Math.min(1, n));
    function colorAt(place: number): Triple {
        const next = value.findIndex(s => s.at > place);
        if (next === 0) return value[0].color;
        if (next < 0) return value[value.length - 1].color;
        const [a, b] = [value[next - 1], value[next]];
        const t = (place - a.at) / Math.max(b.at - a.at, 1e-6);
        return a.color.map((c, i) => c + (b.color[i] - c) * t) as Triple;
    }
    // Colors mix as light, which a plain CSS gradient would not show.
    const shown = $derived(`linear-gradient(to right, ${Array.from({ length: 33 }, (_, i) => colorToHex(colorAt(i / 32))).join(', ')})`);
    /** Change the chosen stop. It keeps its place in the list, and so cannot pass a neighbor. */
    function change(edit: Partial<RampStop>) {
        const low = value[at - 1]?.at ?? 0;
        const high = value[at + 1]?.at ?? 1;
        const place = edit.at === undefined ? {} : { at: Number(Math.max(low, Math.min(high, edit.at)).toFixed(3)) };
        onchange(value.map((s, i) => i === at ? { ...s, ...edit, ...place } : s));
    }
    const placeOf = (event: PointerEvent) => {
        const box = bar.getBoundingClientRect();
        return clamp((event.clientX - box.left) / box.width);
    };
    function add(place: number) {
        if (value.length >= MOST) return;
        const index = value.filter(s => s.at <= place).length;
        chosen = index;
        onchange([...value.slice(0, index), { at: Number(place.toFixed(3)), color: colorAt(place) }, ...value.slice(index)]);
    }
    function remove() {
        if (value.length <= 1) return;
        const gone = at;
        chosen = Math.max(0, gone - 1);
        onchange(value.filter((_, i) => i !== gone));
    }
    function grab(event: PointerEvent, index: number) {
        if (event.button !== 0) return;
        event.stopPropagation();
        chosen = index;
        (event.currentTarget as HTMLElement).setPointerCapture(event.pointerId);
    }
    function drag(event: PointerEvent) {
        if ((event.currentTarget as HTMLElement).hasPointerCapture(event.pointerId)) change({ at: placeOf(event) });
    }
    function key(event: KeyboardEvent, index: number) {
        const by = { ArrowLeft: -.01, ArrowDown: -.01, ArrowRight: .01, ArrowUp: .01 }[event.key];
        if (by === undefined && event.key !== 'Delete' && event.key !== 'Backspace') return;
        event.preventDefault();
        event.stopPropagation();
        chosen = index;
        if (by === undefined) remove(); else change({ at: value[index].at + by * (event.shiftKey ? 10 : 1) });
    }
</script>
<div class="ramp" role="group" aria-label={label}>
    <div class="head"><span>{label}</span>
        <button type="button" class="tool" aria-label="Add a color" disabled={value.length >= MOST} use:tooltip={{ title: 'Add a color', hint: 'Or click on the bar.' }} onclick={() => add((stop.at + (value[at + 1]?.at ?? (stop.at < 1 ? 1 : 0))) / 2)}><Icon name="add" size={16} /></button>
        <button type="button" class="tool" aria-label="Remove this color" disabled={value.length <= 1} use:tooltip={{ title: 'Remove this color' }} onclick={remove}><Icon name="trash" size={16} /></button>
    </div>
    <!-- Adding by keyboard is what the button above does. -->
    <!-- svelte-ignore a11y_no_static_element_interactions -->
    <div bind:this={bar} class="bar" style:background={shown} onpointerdown={event => { if (event.button === 0) add(placeOf(event)); }}>
        {#each value as s, i}
            <button type="button" class="stop" class:chosen={i === at} role="slider" aria-label={`Color ${i + 1}`} aria-valuemin="0" aria-valuemax="1" aria-valuenow={s.at} aria-valuetext={`${colorToHex(s.color)} at ${s.at}`} style:left={`${s.at * 100}%`} style:background={colorToHex(s.color)}
                onpointerdown={event => grab(event, i)} onpointermove={drag} onfocus={() => chosen = i} onkeydown={event => key(event, i)}></button>
        {/each}
    </div>
    <Slider label="Place" value={stop.at} min={0} max={1} step={.001} onchange={at => change({ at })} />
    <ColorField label={`Color ${at + 1}`} value={stop.color} onchange={color => change({ color })} />
</div>
<style>
    .ramp { display: flex; flex-direction: column; gap: 5px; }
    .head { display: flex; align-items: center; color: var(--muted); }
    .head span { flex: 1; }
    .bar { position: relative; height: 26px; margin: 0 6px 5px; border-radius: 3px; cursor: copy; touch-action: none; }
    .stop { position: absolute; top: 9px; width: 12px; height: 22px; margin-left: -6px; padding: 0; border: 2px solid #ddd; border-radius: 3px; box-shadow: 0 0 0 1px #000; cursor: ew-resize; touch-action: none; }
    .chosen { border-color: var(--accent); z-index: 1; }
</style>
