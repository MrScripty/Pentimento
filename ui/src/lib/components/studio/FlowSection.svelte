<script lang="ts">
    // Rebuilding the object from four-sided faces, and the guides their edges follow.
    import { sculptWith, studio } from '$lib/studio.svelte';
    import type { SculptFlowCommand } from '$lib/types';
    import Check from './Check.svelte';
    import Section from './Section.svelte';
    import Slider from './Slider.svelte';
    const mesh = $derived(studio.mesh);
    const locked = $derived(studio.sculpting);
    const count = $derived(mesh?.guides?.count ?? 0);
    const drawing = $derived(!!mesh?.guides?.drawing);
    const flow = (command: SculptFlowCommand) => sculptWith({ Flow: { command } });
    let quads = $state(10_000);
    let curvature = $state(50);
    let adapt = $state(0);
    let reach = $state(6);
    let sharpEdges = $state(true);
    let finerInMask = $state(false);
    const remesh = () => flow({ Remesh: { settings: { faces: quads, curvature: curvature / 100, adapt: adapt / 100, sharp_edges: sharpEdges, finer_in_mask: finerInMask && !!mesh?.masked, reach } } });
</script>
<Section title="Quad remesh" note={count ? `${count} ${count === 1 ? 'guide' : 'guides'}` : undefined}>
    <div class="line"><Slider label="Quads" value={quads} min={50} max={5_000_000} step={50} power={5} disabled={locked} hint="About this many four-sided faces, in rows that follow the shape." onchange={v => quads = v} /><button type="button" class="action" disabled={locked} onclick={remesh}>Remesh to quads</button></div>
    <Slider label="Follow curvature" value={curvature} min={0} max={100} unit="%" disabled={locked} hint="How much the edges turn into the directions in which the surface bends. Low values give calmer rows on rough sculpts." onchange={v => curvature = v} />
    <Slider label="Smaller on bends" value={adapt} min={0} max={100} unit="%" disabled={locked} hint="Uses smaller faces where the surface bends and larger ones where it is flat." onchange={v => adapt = v} />
    <Check label="Keep sharp edges" checked={sharpEdges} disabled={locked} hint="Rows of edges run along every sharp edge." onchange={v => sharpEdges = v} />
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
