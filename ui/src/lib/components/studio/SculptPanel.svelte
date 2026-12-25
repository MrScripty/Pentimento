<script lang="ts">
    import { sculptWith, studio } from '$lib/studio.svelte';
    import type { SculptAxis, SculptDetail, SculptFalloff, SculptFilter, SculptOperation, SculptShading } from '$lib/types';
    import BrushShelf from './BrushShelf.svelte';
    import Check from './Check.svelte';
    import Choice from './Choice.svelte';
    import FlowSection from './FlowSection.svelte';
    import HeightSection from './HeightSection.svelte';
    import Menu from './Menu.svelte';
    import SculptLevels from './SculptLevels.svelte';
    import Section from './Section.svelte';
    import Slider from './Slider.svelte';
    const brush = $derived(studio.sculpt!);
    const mesh = $derived(studio.mesh);
    const locked = $derived(studio.sculpting);
    const layered = $derived((mesh?.levels.total ?? 1) > 1);
    const count = new Intl.NumberFormat('en-US');
    const operate = (operation: SculptOperation) => sculptWith({ Operation: { operation } });
    const falloffs: { value: SculptFalloff; label: string; path: string }[] = [
        { value: 'Smooth', label: 'Smooth falloff', path: 'M2 17 C9 17 9 3 15 3 C21 3 21 17 28 17' },
        { value: 'Sphere', label: 'Round falloff', path: 'M2 17 C2 -1.5 28 -1.5 28 17' },
        { value: 'Linear', label: 'Straight falloff', path: 'M2 17 L15 3 L28 17' },
        { value: 'Sharp', label: 'Sharp falloff', path: 'M2 17 C12 16 14 10 15 3 C16 10 18 16 28 17' },
        { value: 'Constant', label: 'No falloff', path: 'M2 17 L4 17 L4 4 L26 4 L26 17 L28 17' },
    ];
    const kind = $derived(brush.detail === 'Fixed' ? 'Fixed' : 'Screen' in brush.detail ? 'Screen' : 'Constant');
    const details: Record<string, SculptDetail> = { Fixed: 'Fixed', Screen: { Screen: { pixels: 6 } }, Constant: { Constant: { size: 0.02 } } };
    const screen = $derived(typeof brush.detail === 'object' && 'Screen' in brush.detail ? brush.detail.Screen.pixels : 6);
    const constant = $derived(typeof brush.detail === 'object' && 'Constant' in brush.detail ? brush.detail.Constant.size : 0.02);
    let faces = $state(100_000);
    let keep = $state(50);
    // Quads stay quads unless asked otherwise.
    let chosen = $state<'Quads' | 'Triangles' | null>(null);
    const into = $derived(chosen ?? (mesh?.quads ? 'Quads' : 'Triangles'));
    let limit = $state<'Share' | 'Distance'>('Share');
    let distance = $state(0.1);
    let side = $state<string>('X+');
    let filter = $state<SculptFilter>('Smooth');
    let amount = $state(50);
    const shadings: { value: SculptShading; label: string }[] = [
        { value: 'Object', label: 'Own material' }, { value: 'Clay', label: 'Clay' }, { value: 'Wax', label: 'Red wax' },
        { value: 'Metal', label: 'Dark metal' }, { value: 'Normals', label: 'Surface direction' },
    ];
    const filters: { value: SculptFilter; label: string }[] = [
        { value: 'Smooth', label: 'Smooth' }, { value: 'Sharpen', label: 'Sharpen' }, { value: 'Inflate', label: 'Inflate' },
        { value: 'Relax', label: 'Even out triangles' }, { value: 'Noise', label: 'Roughen' },
    ];
</script>
<Section title="Brush">
    <Choice label="Falloff" value={brush.falloff} options={falloffs} disabled={locked} onchange={falloff => sculptWith({ SetFalloff: { falloff } })} />
    <Slider label="Hardness" value={Math.round(brush.hardness * 100)} min={0} max={100} unit="%" disabled={locked} hint="Share of the brush at full strength before the falloff starts." onchange={v => sculptWith({ SetHardness: { hardness: v / 100 } })} />
    <Slider label="Spacing" value={Math.round(brush.spacing * 100)} min={1} max={100} unit="%" disabled={locked} onchange={v => sculptWith({ SetSpacing: { spacing: v / 100 } })} />
    <Menu label="Relief" value={brush.alpha} disabled={locked} options={studio.catalog.sculpt_alphas.map(a => ({ value: a.alpha, label: a.alpha === 'None' ? 'No relief' : `${a.label} relief` }))} onchange={alpha => sculptWith({ SetAlpha: { alpha } })} />
    <Check label="Only the side facing me" checked={brush.front_faces_only} disabled={locked} hint="Leaves the back of thin parts alone." onchange={enabled => sculptWith({ SetFrontFacesOnly: { enabled } })} />
    <Check label="Pen pressure changes size" checked={brush.pressure_size} disabled={locked} onchange={size => sculptWith({ SetPressure: { size, strength: brush.pressure_strength } })} />
    <Check label="Pen pressure changes strength" checked={brush.pressure_strength} disabled={locked} onchange={strength => sculptWith({ SetPressure: { size: brush.pressure_size, strength } })} />
    <button type="button" class="action" disabled={locked} onclick={() => sculptWith('ResetTool')}>Reset this tool</button>
    <BrushShelf mode="Sculpt" />
</Section>
{#if mesh}<SculptLevels {mesh} />{/if}
<Section title="Mesh" note={mesh ? `${count.format(mesh.faces)} faces${mesh.quads ? `, ${count.format(mesh.quads)} quads` : ''}` : undefined}>
    {#if mesh?.busy}<p class="notice" role="status">{mesh.busy}</p>{/if}
    {#if studio.history.notice}<p class="notice" role="status">{studio.history.notice}</p>{/if}
    <h3>Detail added by strokes</h3>
    <Choice label="Detail" value={layered ? 'Fixed' : kind} disabled={locked || layered} options={[
        { value: 'Fixed', label: 'None', hint: 'Strokes only move what is there.' },
        { value: 'Screen', label: 'By view', hint: 'Finer when you work closer.' },
        { value: 'Constant', label: 'By size', hint: 'The same everywhere.' },
    ]} onchange={next => sculptWith({ SetDetail: { detail: details[next] } })} />
    {#if layered}
        <p class="hint">Strokes only move what is there, so that all levels keep fitting together. Add a level for finer detail.</p>
    {:else if kind === 'Screen'}
        <Slider label="Triangle size" value={screen} min={2} max={40} step={0.5} unit="px" disabled={locked} onchange={pixels => sculptWith({ SetDetail: { detail: { Screen: { pixels } } } })} />
    {:else if kind === 'Constant'}
        <Slider label="Triangle size" value={constant} min={0.001} max={1} step={0.001} power={3} disabled={locked} onchange={size => sculptWith({ SetDetail: { detail: { Constant: { size } } } })} />
    {/if}
    <h3>Rebuild</h3>
    {#if layered}
        <p class="hint">These remove all levels except the shown one. Undo brings them back.</p>
    {:else}
        <button type="button" class="action" disabled={locked} onclick={() => operate('Subdivide')}>Subdivide{mesh ? ` to ${count.format(mesh.faces * 4)} faces` : ''}</button>
    {/if}
    <div class="line"><Slider label="Faces" value={faces} min={1000} max={100_000_000} step={1000} power={5} disabled={locked} hint="Rebuilds the mesh evenly and joins parts that overlap." onchange={v => faces = v} /><button type="button" class="action" disabled={locked} onclick={() => operate({ Remesh: { faces } })}>Remesh</button></div>
    <Choice label="Reduce to" value={into} disabled={locked} options={[
        { value: 'Quads', label: 'Quads', hint: 'Joins the quads that are there. Edge loops and sharp edges stay, and flat areas lose most faces. An object of triangles is paired to quads first.' },
        { value: 'Triangles', label: 'Triangles', hint: 'Needs the fewest faces for a shape.' },
    ]} onchange={v => chosen = v} />
    <Choice label="Reduce until" value={limit} disabled={locked} options={[
        { value: 'Share', label: 'Share of faces' },
        { value: 'Distance', label: 'Distance limit', hint: 'Removes as many faces as this distance allows.' },
    ]} onchange={v => limit = v} />
    <div class="line">
        {#if limit === 'Share'}
            <Slider label="Keep" value={keep} min={1} max={99} unit="%" disabled={locked} hint="Removes faces where the shape needs them least." onchange={v => keep = v} />
        {:else}
            <Slider label="Stay within" value={distance} min={0.001} max={5} step={0.001} power={3} unit="%" disabled={locked} hint="How far the new surface may be from the old one anywhere, as a part of the object’s longest side." onchange={v => distance = v} />
        {/if}
        <button type="button" class="action" disabled={locked} onclick={() => operate({ Decimate: { ratio: keep / 100, quads: into === 'Quads', deviation: limit === 'Distance' ? distance / 100 : null } })}>Reduce</button>
    </div>
    {#if mesh?.outcome}<p class="notice" role="status">{mesh.outcome}</p>{/if}
    <div class="line"><Menu label="Side to copy" value={side} disabled={locked} options={['X+', 'X-', 'Y+', 'Y-', 'Z+', 'Z-'].map(s => ({ value: s, label: `Copy ${s[0]}${s[1] === '+' ? '+' : '−'} side over` }))} onchange={s => side = s} /><button type="button" class="action" disabled={locked} onclick={() => operate({ Symmetrize: { axis: side[0] as SculptAxis, positive: side[1] === '+' } })}>Mirror</button></div>
</Section>
<FlowSection />
<Section title="Mask" note={mesh?.masked ? 'part of the object is protected' : undefined}>
    <div class="three">
        <button type="button" class="action" disabled={locked || !mesh?.masked} onclick={() => operate('ClearMask')}>Clear</button>
        <button type="button" class="action" disabled={locked} onclick={() => operate('InvertMask')}>Invert</button>
        <button type="button" class="action" disabled={locked} onclick={() => operate('FillMask')}>Mask all</button>
        <button type="button" class="action" disabled={locked || !mesh?.masked} onclick={() => operate('BlurMask')}>Soften</button>
        <button type="button" class="action" disabled={locked || !mesh?.masked} onclick={() => operate('SharpenMask')}>Sharpen</button>
        <span></span>
        <button type="button" class="action" disabled={locked || !mesh?.masked} onclick={() => operate('GrowMask')}>Grow</button>
        <button type="button" class="action" disabled={locked || !mesh?.masked} onclick={() => operate('ShrinkMask')}>Shrink</button>
    </div>
</Section>
<Section title="Whole object">
    <Menu label="Filter" value={filter} disabled={locked} options={filters} onchange={f => filter = f} />
    <div class="line"><Slider label="Amount" value={amount} min={0} max={100} unit="%" disabled={locked} onchange={v => amount = v} /><button type="button" class="action" disabled={locked} onclick={() => operate({ Filter: { filter, amount: amount / 100 } })}>Apply</button></div>
    <p class="hint">Masked areas stay as they are.</p>
</Section>
<Section title="Display">
    <Menu label="Shading" value={brush.shading} options={shadings} onchange={shading => sculptWith({ SetShading: { shading } })} />
    <Check label="Show edges" checked={brush.wireframe} onchange={visible => sculptWith({ SetWireframe: { visible } })} />
    <Check label="Show painted height" checked={brush.painted_height} hint="Shows height from Paint mode on the surface, as light and shade or as real shape. Strokes work on the geometry below it." onchange={visible => sculptWith({ SetPaintedHeight: { visible } })} />
</Section>
<HeightSection disabled={locked} />
<style>.three { display: grid; grid-template-columns: repeat(3, 1fr); gap: 4px; }</style>
