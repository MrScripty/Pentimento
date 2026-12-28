<script lang="ts">
    // What object mode shows at the right: the selected material and painted height, lights and the view.
    import { onMount } from 'svelte';
    import { live } from '$lib/live-layer.svelte';
    import { look, objectsWith } from '$lib/look.svelte';
    import { surface } from '$lib/object-surface.svelte';
    import CameraSection from './studio/CameraSection.svelte';
    import GraphPane from './studio/GraphPane.svelte';
    import HeightSection from './studio/HeightSection.svelte';
    import TimelineSection from './studio/TimelineSection.svelte';
    import LightsSection from './studio/LightsSection.svelte';
    import MaterialSection from './studio/MaterialSection.svelte';
    import MediumSection from './studio/MediumSection.svelte';
    import SurroundingsSection from './studio/SurroundingsSection.svelte';
    let { active }: { active: boolean } = $props();
    onMount(() => look.connect());
    // Another mode may show a graph of its own.
    $effect(() => { if (!active) surface.close(); });
</script>
<div class="studio">
<aside class="dock interactive object" data-ui-region="dock" aria-label="Scene controls">
    {#if look.state}<MaterialSection />{/if}
    <HeightSection />
    {#if look.timeline}{#key look.timeline.object}<TimelineSection current={look.timeline} />{/key}{/if}
    {#if look.state}<LightsSection />{/if}
    <SurroundingsSection />
    {#if look.state}<MediumSection />{/if}
    <CameraSection />
</aside>
{#if surface.open && surface.graph && live.catalog}
    <GraphPane wide title={`Material of ${surface.object}`} subject={surface.owner ?? surface.object} catalog={live.catalog} graph={surface.graph} pictures={surface.pictures}
        onchange={graph => surface.set(graph)} onundo={() => objectsWith('Undo')} onredo={() => objectsWith('Redo')} onclose={() => surface.close()} />
{/if}
</div>
<style>
    /* Object mode has no row of tool options above the dock. */
    .object { top: 48px; }
</style>
