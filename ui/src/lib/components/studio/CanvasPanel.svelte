<script lang="ts">
    // Getting the canvas onto the objects behind it.
    import { bridge } from '$lib/bridge';
    import { paintWith, studio } from '$lib/studio.svelte';
    import Check from './Check.svelte';
    const object = $derived(studio.target.uv_layers);
    const busy = $derived(studio.painting);
</script>
<button type="button" class="action strong" disabled={busy} onclick={() => paintWith('ProjectToScene')}>Project onto objects</button>
{#if object?.can_undo && !object.projection_preview}<button type="button" class="action" disabled={busy || object.active} onclick={() => paintWith({ UvLayers: { command: 'Undo' } })}>Undo last change on {object.receivers.find(r => r.mesh_id === object.receiver)?.name ?? 'the object'}</button>{/if}
{#if object?.projection_preview}<button type="button" class="action" onclick={() => paintWith('CancelUvProjection')}>Discard preview</button>{/if}
<Check label="Project while painting" checked={studio.liveProjection} disabled={busy || !!object?.conflicted} onchange={enabled => paintWith({ SetLiveProjection: { enabled } })} />
<Check label="Show canvas" checked={studio.sourceVisible} hint="Hide it to see the objects while still painting on it." onchange={visible => paintWith({ SetSourceVisible: { visible } })} />
<button type="button" class="action" disabled={busy} onclick={() => bridge.addPaintCanvas()}>New canvas in this view</button>
<p class="hint">Projected paint lands on the active layer of each object the canvas covers. While painting, only the selected object shows it.</p>
