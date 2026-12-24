<script lang="ts">
    // What fills the active layer of an object by itself: its material and its masks.
    import { layerCommand, liveCommand, type LayerRow } from '$lib/layers';
    import { live } from '$lib/live-layer.svelte';
    import { paintWith } from '$lib/studio.svelte';
    import { tooltip } from '$lib/tooltip';
    import MaskList from './graph/MaskList.svelte';
    let { mesh, row, held }: { mesh: number; row: LayerRow; held: boolean } = $props();
    const known = $derived(live.layer?.mesh_id === mesh && live.layer.layer_id === row.id ? live.layer : null);
    const masks = $derived(known?.masks ?? []);
    const filled = $derived(!!row.live?.filled);
    const paintMask = () => paintWith(layerCommand(true, row.id, row.mask ? { paint: 'Mask' } : 'addMask')!);
</script>
{#if live.catalog}
    <fieldset disabled={held || row.locked}>
        {#if filled}
            <button type="button" class="action" aria-pressed={live.editing?.mask === null} onclick={() => live.editing?.mask === null ? live.close() : live.open(mesh, row.id, null)}>Edit material</button>
        {/if}
        <MaskList catalog={live.catalog} stack={masks} onchange={(stack, change) => live.setMasks(mesh, row.id, stack, change)} onedit={mask => live.open(mesh, row.id, mask)} />
        {#if filled && !row.mask?.painting}
            <button type="button" class="action" use:tooltip={{ title: 'Paint where it shows', hint: 'Black hides the material and white brings it back.', side: 'left' }} onclick={paintMask}>Paint where it shows</button>
        {/if}
        {#if row.live}
            <button type="button" class="action" disabled={known?.working ?? true} use:tooltip={{ title: 'Bake to paint', hint: 'Turns this layer into ordinary paint and an ordinary mask, which no longer follow the shape.', side: 'left' }} onclick={() => paintWith(liveCommand({ Bake: { layer_id: row.id } }))}>Bake to paint</button>
        {/if}
    </fieldset>
    <p class="hint" class:quiet={!known?.working} role="status">{known?.working ? 'Working it out…' : ''}</p>
{:else}<p class="hint">Waiting for the renderer.</p>{/if}
<style>
    fieldset { display: flex; flex-direction: column; gap: 5px; min-width: 0; margin: 0; padding: 0; border: none; }
    /* Short work must not flicker, and the panel must not jump. */
    .hint { min-height: 1.3em; margin: 0; opacity: 1; transition: opacity .1s .4s; }
    .quiet { opacity: 0; transition: none; }
</style>
