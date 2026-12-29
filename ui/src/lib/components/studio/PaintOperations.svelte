<script lang="ts">
    // Work on the whole layer: adjustments, fills that follow the shape, texture size, export.
    import { browserHost } from '$lib/browser-files';
    import { files } from '$lib/files.svelte';
    import { paintWith, studio } from '$lib/studio.svelte';
    import type { PaintFilter, PaintHeightEdit, PaintOperation, SurfaceMaskKind, SurfaceMaskSettings } from '$lib/types';
    import Card from './Card.svelte';
    import Check from './Check.svelte';
    import Choice from './Choice.svelte';
    import Menu from './Menu.svelte';
    import Slider from './Slider.svelte';
    type Control = { key: string; label: string; min: number; max: number; start: number; step?: number; unit?: string; scale?: number; power?: number };
    /** `scale` turns the shown number into the one the renderer takes. */
    const filters: { key: string; label: string; controls: Control[]; make: (v: Record<string, number>) => PaintFilter }[] = [
        { key: 'levels', label: 'Levels', make: v => ({ Levels: { black: v.black, white: v.white, gamma: v.gamma } }), controls: [
            { key: 'black', label: 'Black point', min: 0, max: 99, start: 0, unit: '%', scale: .01 },
            { key: 'gamma', label: 'Midtones', min: .1, max: 10, start: 1, step: .01, power: 3 },
            { key: 'white', label: 'White point', min: 1, max: 100, start: 100, unit: '%', scale: .01 }] },
        { key: 'brightness', label: 'Brightness and contrast', make: v => ({ BrightnessContrast: { brightness: v.brightness, contrast: v.contrast } }), controls: [
            { key: 'brightness', label: 'Brightness', min: -100, max: 100, start: 0, scale: .01 },
            { key: 'contrast', label: 'Contrast', min: -100, max: 100, start: 0, scale: .01 }] },
        { key: 'hue', label: 'Hue and saturation', make: v => ({ HueSaturation: { hue: v.hue, saturation: v.saturation, lightness: v.lightness } }), controls: [
            { key: 'hue', label: 'Hue', min: -180, max: 180, start: 0, unit: '°' },
            { key: 'saturation', label: 'Saturation', min: -100, max: 100, start: 0, scale: .01 },
            { key: 'lightness', label: 'Lightness', min: -100, max: 100, start: 0, scale: .01 }] },
        { key: 'blur', label: 'Blur', make: v => ({ Blur: { radius: v.radius } }), controls: [
            { key: 'radius', label: 'Radius', min: .5, max: 256, start: 4, step: .5, unit: 'px', power: 2.5 }] },
        { key: 'sharpen', label: 'Sharpen', make: v => ({ Sharpen: { amount: v.amount, radius: v.radius } }), controls: [
            { key: 'amount', label: 'Amount', min: 0, max: 500, start: 100, unit: '%', scale: .01 },
            { key: 'radius', label: 'Radius', min: .5, max: 64, start: 2, step: .5, unit: 'px', power: 2 }] },
        { key: 'noise', label: 'Add noise', make: v => ({ Noise: { amount: v.amount, size: v.size } }), controls: [
            { key: 'amount', label: 'Amount', min: 0, max: 100, start: 20, unit: '%', scale: .01 },
            { key: 'size', label: 'Grain size', min: 1, max: 128, start: 1, unit: 'px', power: 2 }] },
        { key: 'posterize', label: 'Posterize', make: v => ({ Posterize: { steps: v.steps } }), controls: [
            { key: 'steps', label: 'Steps', min: 2, max: 64, start: 6 }] },
    ];
    const heights: { key: string; label: string; controls: Control[]; make: (v: Record<string, number>) => PaintHeightEdit }[] = [
        { key: 'from-color', label: 'Height from color', make: v => ({ FromColor: { height: v.height } }), controls: [
            { key: 'height', label: 'Height of white', min: -100, max: 100, start: 5, step: .1, unit: 'mm', scale: .1 }] },
        { key: 'smooth-height', label: 'Smooth height', make: v => ({ Smooth: { radius: v.radius } }), controls: [
            { key: 'radius', label: 'Radius', min: .5, max: 256, start: 4, step: .5, unit: 'px', power: 2.5 }] },
        { key: 'scale-height', label: 'Height strength', make: v => ({ Scale: { factor: v.factor } }), controls: [
            { key: 'factor', label: 'Strength', min: -400, max: 400, start: 150, unit: '%', scale: .01 }] },
    ];
    let open = $state<string | null>(null);
    let values = $state<Record<string, number>>({});
    let shape = $state<SurfaceMaskSettings>({ kind: 'Edges', size: 3, amount: .5, contrast: .5, breakup: .4, invert: false });
    let use = $state<'fill' | 'mask'>('fill');
    let folder = $state('');
    const filter = $derived([...filters, ...heights].find(f => f.key === open));
    const locked = $derived(studio.painting);
    const operate = (operation: PaintOperation) => paintWith({ Operation: { operation } });
    const object = $derived(studio.target.uv_layers);
    let edge = $state('');
    const dimensions = $derived(object?.size ?? [0, 0]);
    const longest = $derived(Math.max(...dimensions));
    const custom = $derived(object?.enabled && /^\d+$/.test(edge.trim()) && Number(edge) > 0 &&
        Number(edge) <= 0xffffffff && Number(edge) !== longest ? Number(edge) : null);
    function resolution(size: number) {
        return dimensions.map(n => Math.max(1, Math.floor(n * size / (longest || 1)))).join(' × ') + ' pixels';
    }
    function texture(key: string | null) {
        if (key === 'export') exportImages();
        else if (key === 'custom') { edge = String(longest); open = 'custom'; }
        else if (key) operate({ Resize: { size: Number(key) } });
    }
    const hints: Record<SurfaceMaskKind, string> = {
        Edges: 'Worn paint along edges and ridges.', Cavities: 'Dirt gathered in creases and corners.',
        Top: 'Dust or snow on sides that face up.', Height: 'From the bottom of the object to its top.',
        Noise: 'Scattered patches, for rust or stains.',
    };
    function exportImages() {
        if (browserHost()) files.browser('ExportImages');
        else open = 'export';
    }
    $effect(() => { if (studio.exporting) { exportImages(); studio.exporting = false; } });
    function adjust(key: string) {
        if (key === 'invert') { operate({ Filter: { filter: 'Invert' } }); return; }
        if (key === 'flatten' || key === 'sculpt') { operate({ Height: { edit: key === 'sculpt' ? 'FromSculpt' : 'Clear' } }); return; }
        values = Object.fromEntries([...filters, ...heights].find(f => f.key === key)!.controls.map(c => [c.key, c.start]));
        open = key;
    }
    function layer(key: string) {
        if (key === 'fill') operate('FillLayer');
        else if (key === 'clear') operate('Clear');
        else { shape = { ...shape, kind: key as SurfaceMaskKind }; open = 'shape'; }
    }
    function apply(event: SubmitEvent) {
        event.preventDefault();
        if (locked) return;
        const set = Object.fromEntries((filter?.controls ?? []).map(c => [c.key, values[c.key] * (c.scale ?? 1)]));
        const height = heights.find(h => h.key === open);
        if (height) operate({ Height: { edit: height.make(set) } });
        else if (filter) operate({ Filter: { filter: filters.find(f => f.key === open)!.make(set) } });
        else if (open === 'shape') operate(use === 'fill' ? { FillSurface: { mask: shape } } : { MaskSurface: { mask: shape } });
        else if (open === 'custom' && custom) { operate({ Resize: { size: custom } }); open = null; }
        else if (open === 'export' && folder.trim()) { paintWith({ ExportImages: { folder: folder.trim() } }); open = null; }
    }
</script>
<Menu actions label="Fill layer" value={null} disabled={locked} onchange={key => layer(key!)} options={[
    { value: 'fill' as string | null, label: "With the color" }, { value: 'clear', label: "Clear it" },
    ...(studio.onObject ? studio.catalog.surface_masks.map((m, i) => ({ value: m.kind as string | null, label: `${m.label}...`, line: i === 0 })) : []),
]} />
<Menu actions label="Adjust" value={null} disabled={locked} onchange={key => adjust(key!)} options={[...filters.map(f => ({ value: f.key as string | null, label: `${f.label}...` })), { value: 'invert', label: 'Invert', line: true },
    ...(studio.onObject ? [...heights.map((h, i) => ({ value: h.key as string | null, label: `${h.label}...`, line: i === 0 })), ...(object?.finer_levels ? [{ value: 'sculpt', label: 'Height from sculpted detail' }] : []), { value: 'flatten', label: 'Flatten height' }] : [])]} />
<Menu actions label="Texture" value={null} disabled={locked} onchange={texture} options={[
    { value: 'export' as string | null, label: 'Export images...' },
    ...(studio.onObject ? [...studio.catalog.texture_sizes.map((size, i) => ({ value: String(size),
        label: `${longest === size ? '✓ ' : ''}${resolution(size)}`, line: i === 0,
        disabled: !object?.enabled || longest === size })),
        { value: 'custom', label: 'Custom size...', disabled: !object?.enabled }] : []),
]} />
{#if open}
    <Card title={filter?.label ?? (open === 'shape' ? 'Follow the shape' : open === 'custom' ? 'Resize texture' : 'Export images')} onclose={() => open = null}>
        <form onsubmit={apply}>
            {#if filter}
                {#each filter.controls as c (filter.key + c.key)}<Slider label={c.label} value={values[c.key]} min={c.min} max={c.max} step={c.step ?? 1} unit={c.unit} power={c.power} onchange={v => values[c.key] = v} />{/each}
            {:else if open === 'shape'}
                <Menu label="Where" value={shape.kind} options={studio.catalog.surface_masks.map(m => ({ value: m.kind, label: m.label }))} onchange={kind => shape.kind = kind} />
                <p class="hint">{hints[shape.kind]}</p>
                <Slider label={shape.kind === 'Noise' ? 'Patch size' : 'Reach'} value={shape.size} min={.1} max={200} step={.1} unit="cm" power={3} onchange={v => shape.size = v} />
                <Slider label="Amount" value={Math.round(shape.amount * 100)} min={0} max={100} unit="%" onchange={v => shape.amount = v / 100} />
                <Slider label="Contrast" value={Math.round(shape.contrast * 100)} min={0} max={100} unit="%" onchange={v => shape.contrast = v / 100} />
                <Slider label="Breakup" value={Math.round(shape.breakup * 100)} min={0} max={100} unit="%" hint="Makes the border irregular." onchange={v => shape.breakup = v / 100} />
                <Check label="Everywhere else instead" checked={shape.invert} onchange={on => shape.invert = on} />
                <Choice label="Use it to" value={use} options={[{ value: 'fill', label: 'Paint the color' }, { value: 'mask', label: 'Mask the layer' }]} onchange={v => use = v} />
            {:else if open === 'custom'}
                <p class="hint">Longest side in pixels. Keeps the aspect ratio.</p>
                <!-- svelte-ignore a11y_autofocus -->
                <input class="text" type="text" inputmode="numeric" aria-label="Longest side" autofocus bind:value={edge} />
                {#if custom}<p class="hint">{resolution(custom)}</p>{/if}
            {:else}
                <p class="hint">{studio.onObject ? 'Saves the finished textures of the object as PNG files.' : 'Saves the finished picture as a PNG file.'} Nothing is overwritten.</p>
                <!-- svelte-ignore a11y_autofocus -->
                <input class="text" type="text" aria-label="Folder" placeholder="Folder, for example /home/me/Pictures" autofocus bind:value={folder} />
            {/if}
            <button type="submit" class="action strong" disabled={locked || (open === 'export' && !folder.trim()) || (open === 'custom' && !custom)}>{open === 'export' ? 'Export' : open === 'custom' ? 'Resize' : 'Apply'}</button>
        </form>
    </Card>
{/if}
<style>form { display: flex; flex-direction: column; gap: 6px; }</style>
