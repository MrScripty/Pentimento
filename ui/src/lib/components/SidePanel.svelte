<script lang="ts">
    // What object mode shows at the right: the selected material and painted height, lights and the view.
    import { onMount } from 'svelte';
    import { look } from '$lib/look.svelte';
    import CameraSection from './studio/CameraSection.svelte';
    import HeightSection from './studio/HeightSection.svelte';
    import LightsSection from './studio/LightsSection.svelte';
    import MaterialSection from './studio/MaterialSection.svelte';
    import MediumSection from './studio/MediumSection.svelte';
    import SurroundingsSection from './studio/SurroundingsSection.svelte';
    onMount(() => look.connect());
</script>
<div class="studio">
<aside class="dock interactive object" data-ui-region="dock" aria-label="Scene controls">
    {#if look.state}<MaterialSection />{/if}
    <HeightSection />
    {#if look.state}<LightsSection />{/if}
    <SurroundingsSection />
    {#if look.state}<MediumSection />{/if}
    <CameraSection />
</aside>
</div>
<style>
    /* Object mode has no row of tool options above the dock. */
    .object { top: 48px; }
</style>
