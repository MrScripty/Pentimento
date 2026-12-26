<script lang="ts">
    // Rebuilding the object from four-sided faces, and the guides their edges follow.
    import { sculptWith, studio } from '$lib/studio.svelte';
    import type { SculptFlowCommand } from '$lib/types';
    import Check from './Check.svelte';
    import Choice from './Choice.svelte';
    import RebuildPreview from './RebuildPreview.svelte';
    import Section from './Section.svelte';
    import Slider from './Slider.svelte';
    const mesh = $derived(studio.mesh);
    const locked = $derived(studio.sculpting);
    const count = $derived(mesh?.guides?.count ?? 0);
    const drawing = $derived(!!mesh?.guides?.drawing);
    const flow = (command: SculptFlowCommand) => sculptWith({ Flow: { command } });
    let goal = $state<'Count' | 'Distance'>('Count');
    let quads = $state(10_000);
    let distance = $state(0.1);
    let curvature = $state(50);
    let adapt = $state(50);
    let largest = $state(8);
    let reach = $state(6);
    let sharpEdges = $state(true);
    let finerAtEdges = $state(false);
    let finerInMask = $state(false);
    let previewing = $state(false);
    const settings = $derived({ faces: quads, deviation: goal === 'Distance' ? distance / 100 : null, curvature: curvature / 100, adapt: adapt / 100, largest, sharp_edges: sharpEdges, finer_at_edges: finerAtEdges && sharpEdges, finer_in_mask: finerInMask && !!mesh?.masked, reach });
    const remesh = () => flow({ Remesh: { settings } });
</script>
<Section title="Quad remesh" note={count ? `${count} ${count === 1 ? 'guide' : 'guides'}` : undefined}>
    <Choice label="Decided by" value={goal} disabled={locked} options={[
        { value: 'Count', label: 'Number of quads' },
        { value: 'Distance', label: 'Largest distance', hint: 'Finds the number and the sizes of the quads that stay this close to the shape.' },
    ]} onchange={v => goal = v} />
    <div class="line">
        {#if goal === 'Count'}
            <Slider label="Quads" value={quads} min={50} max={5_000_000} step={50} power={5} disabled={locked} hint="About this many four-sided faces, in rows that follow the shape." onchange={v => quads = v} />
        {:else}
            <Slider label="Distance" value={distance} min={0.001} max={5} step={0.001} power={3} unit="%" disabled={locked} hint="How far the new surface may be from the old one anywhere, as a part of the object’s longest side." onchange={v => distance = v} />
        {/if}
        {#if !previewing}<button type="button" class="action" disabled={locked} onclick={remesh}>Remesh to quads</button>{/if}
    </div>
    <RebuildPreview rebuild={{ Flow: { settings } }} bind:on={previewing} />
    <Slider label="Follow curvature" value={curvature} min={0} max={100} unit="%" disabled={locked} hint="How much the edges turn into the directions in which the surface bends. Low values give calmer rows on rough sculpts." onchange={v => curvature = v} />
    {#if goal === 'Count'}<Slider label="Smaller on bends" value={adapt} min={0} max={100} unit="%" disabled={locked} hint="Uses smaller faces where the surface bends and larger ones where it is flat. Where sizes change, some rows of faces have to end." onchange={v => adapt = v} />{/if}
    {#if goal === 'Distance' || adapt > 0}<Slider label="Flat faces up to" value={largest} min={1} max={30} step={0.5} unit="×" disabled={locked} hint="How many times as long as the smallest edges those on flat areas may get{goal === 'Count' ? ', when faces are 100% smaller on bends' : ''}." onchange={v => largest = v} />{/if}
    <Check label="Keep sharp edges" checked={sharpEdges} disabled={locked} hint="Rows of edges run along every sharp edge." onchange={v => sharpEdges = v} />
    {#if sharpEdges}<Check label="Smaller at sharp edges" checked={finerAtEdges} disabled={locked} hint="Uses smaller faces beside sharp edges." onchange={v => finerAtEdges = v} />{/if}
    {#if mesh?.masked}<Check label="Smaller on the mask" checked={finerInMask} disabled={locked} onchange={v => finerInMask = v} />{/if}
    <Check label="Draw guides" checked={drawing} disabled={locked} hint="Strokes draw lines on the object that the edges will run along. Ctrl-drag over a line removes it. Undo takes back guides while this is on." onchange={enabled => flow({ SetDrawing: { enabled } })} />
    {#if drawing}<p class="hint">Draw on the object. Ctrl-drag removes lines.</p>{/if}
    {#if count}
        <Slider label="Guide reach" value={reach} min={0} max={30} step={0.5} disabled={locked} hint="How many faces beside a guide turn along with it." onchange={v => reach = v} />
        <div class="pair">
            <button type="button" class="action" disabled={locked} onclick={() => flow('RemoveLast')}>Remove last guide</button>
            <button type="button" class="action" disabled={locked} onclick={() => flow('ClearGuides')}>Remove all guides</button>
        </div>
    {/if}
</Section>
<style>.pair { display: grid; grid-template-columns: 1fr 1fr; gap: 4px; }</style>
