<script lang="ts">
    // Trying a rebuild on the object. It follows the settings until it is applied.
    import { sculptWith, studio } from '$lib/studio.svelte';
    import type { SculptPreviewCommand, SculptPreviewStage, SculptRebuild } from '$lib/types';
    import Check from './Check.svelte';
    /** `on` tells whether this rebuild is being tried now. */
    let { rebuild, on = $bindable(false) }: { rebuild: SculptRebuild; on?: boolean } = $props();
    const reduces = $derived('Reduce' in rebuild);
    const preview = $derived(studio.mesh?.preview?.reduces === reduces ? studio.mesh.preview : null);
    const locked = $derived(studio.sculpting || preview?.stage === 'Applying');
    const ask = (command: SculptPreviewCommand) => sculptWith({ Preview: { command } });
    let asked = '';
    function show() {
        asked = JSON.stringify(rebuild);
        ask({ Show: { rebuild: $state.snapshot(rebuild) as SculptRebuild } });
    }
    $effect(() => { on = !!preview; });
    $effect(() => {
        const now = JSON.stringify(rebuild);
        if (preview && preview.stage !== 'Applying' && now !== asked) show();
    });
    const stages: Record<SculptPreviewStage, string> = { Preparing: 'Preparing the object…', Refining: 'Working out the faces…', Ready: '', Applying: 'Applying…' };
</script>
<Check label="Live preview" checked={!!preview} disabled={locked} hint="Shows the new faces on the object while you change settings{reduces ? '' : ' or draw guides'}. Every change starts from the same original, so its shape does not wear down." onchange={enabled => enabled ? show() : ask('Cancel')} />
{#if preview}
    <p class="notice" role="status">{stages[preview.stage] || preview.text || ''}</p>
    <p class="hint">{preview.again ? 'Made from the shape before the last rebuild, which this replaces.' : 'Made from the object as it is. It changes only when you apply this.'}</p>
    <div class="pair">
        <button type="button" class="action" disabled={locked} onclick={() => ask('Apply')}>Apply this result</button>
        <button type="button" class="action" disabled={studio.sculpting} onclick={() => ask('Cancel')}>Back to the original</button>
    </div>
{/if}
<style>.pair { display: grid; grid-template-columns: 1fr 1fr; gap: 4px; }</style>
