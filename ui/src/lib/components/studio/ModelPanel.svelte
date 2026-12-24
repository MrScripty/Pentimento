<script lang="ts">
    import { modelWith, pickWith, studio } from '$lib/studio.svelte';
    import type { ModelAction, ModelingState, ModelOperation } from '$lib/types';
    import LastOperation from './LastOperation.svelte';
    import Section from './Section.svelte';
    import { deleting, labels, merging } from '$lib/modeling';
    let { modeling }: { modeling: ModelingState } = $props();
    const count = new Intl.NumberFormat('en-US');
    const names = ['Vertices', 'Edges', 'Faces'];
    const some = $derived(studio.picked[0] > 0);
    const edges = $derived(studio.picked[1] > 0);
    const faces = $derived(studio.picked[2] > 0);
    const run = (operation: ModelOperation) => modelWith({ Run: operation });
    const act = (action: ModelAction) => modelWith({ Act: action });
</script>
{#snippet button(label: string, on: boolean, work: () => void)}
    <button type="button" class="action" disabled={!on} onclick={work}>{label}</button>
{/snippet}
<Section title="Selection">
    <dl>{#each names as name, i}<dt>{name}</dt><dd>{count.format(studio.picked[i])} of {count.format(modeling.totals[i])}</dd>{/each}</dl>
    <div class="grid">
        {@render button('All', true, () => pickWith('SelectAll'))}
        {@render button('None', some, () => pickWith('DeselectAll'))}
        {@render button('Invert', true, () => pickWith('InvertSelection'))}
        {@render button('Grow', some, () => modelWith('SelectMore'))}
        {@render button('Shrink', some, () => modelWith('SelectLess'))}
        {@render button('Linked', some, () => modelWith('SelectLinked'))}
        {@render button('Loop', edges, () => modelWith('SelectLoop'))}
    </div>
    <p class="hint">Alt click picks a loop, L what is linked.</p>
</Section>
<Section title="Build">
    <div class="grid">
        {@render button('Subdivide', edges, () => run({ Subdivide: { cuts: 1 } }))}
        {@render button('Fill', some, () => act('Fill'))}
        {@render button('Connect', some, () => act('Connect'))}
        {@render button('Bridge', some, () => run({ Bridge: { segments: 1, twist: 0 } }))}
    </div>
</Section>
<Section title="Merge">
    <div class="grid">
        {#each merging as item}{@render button(item.label, some, () => act(item.action))}{/each}
        {@render button('By distance', some, () => run({ MergeByDistance: { distance: 0.01 } }))}
    </div>
</Section>
<Section title="Remove">
    <div class="pair">{#each deleting as item}{@render button(item.label, some, () => act(item.action))}{/each}</div>
    <p class="hint">Deleting leaves a hole. Dissolving joins the faces around it.</p>
</Section>
<Section title="Surface">
    <div class="pair">
        {@render button('Smooth shading', faces, () => act('ShadeSmooth'))}
        {@render button('Flat shading', faces, () => act('ShadeFlat'))}
        {@render button('Hard edges', edges, () => act('MarkHard'))}
        {@render button('Soft edges', edges, () => act('ClearHard'))}
        {@render button('Turn faces over', faces, () => act('FlipNormals'))}
        {@render button('Face outside', faces, () => act('FaceOutside'))}
    </div>
</Section>
<!-- At the end, so that the buttons above keep their places. -->
{#if modeling.last}
    <Section title={labels[Object.keys(modeling.last)[0]] ?? 'Last operation'} note="last operation"><LastOperation operation={modeling.last} /></Section>
{/if}
<style>
    .grid { display: grid; grid-template-columns: repeat(3, 1fr); gap: 4px; }
    .pair { display: grid; grid-template-columns: repeat(2, 1fr); gap: 4px; }
    dl { display: grid; grid-template-columns: 1fr auto; gap: 2px 8px; margin: 0; color: var(--muted); }
    dd { margin: 0; color: var(--text); font-variant-numeric: tabular-nums; }
</style>
