<script lang="ts">
    // Detail levels of the sculpted object: which one is shown, adding and deleting.
    import { sculptWith, studio } from '$lib/studio.svelte';
    import { tooltip } from '$lib/tooltip';
    import type { SculptLevelChange, SculptMeshInfo } from '$lib/types';
    import Icon from './Icon.svelte';
    import Section from './Section.svelte';
    let { mesh }: { mesh: SculptMeshInfo } = $props();
    const levels = $derived(mesh.levels);
    const several = $derived(levels.total > 1);
    const locked = $derived(studio.sculpting);
    const fits = $derived(levels.next_faces <= levels.max_faces);
    const count = new Intl.NumberFormat('en-US');
    const change = (change: SculptLevelChange) => sculptWith({ Level: { change } });
    const show = (level: number) => change({ Show: { level } });
</script>
<Section title="Levels" note={several ? `${levels.current} of ${levels.total}` : undefined}>
    {#if several}
        <div class="step">
            <button type="button" class="action" aria-label="Lower level" disabled={locked || levels.current === 1} use:tooltip={{ title: 'Lower level', key: 'Page Down', hint: 'Change large forms here. The detail of the higher levels moves along.' }} onclick={() => show(levels.current - 1)}><Icon name="down" /></button>
            <span role="status">Level {levels.current}<small>{count.format(mesh.faces)} faces</small></span>
            <button type="button" class="action" aria-label="Higher level" disabled={locked || levels.current === levels.total} use:tooltip={{ title: 'Higher level', key: 'Page Up', hint: 'Work on finer detail.' }} onclick={() => show(levels.current + 1)}><Icon name="up" /></button>
        </div>
    {:else}
        <p class="hint">Levels let you change large forms later, while the fine detail moves along.</p>
    {/if}
    <button type="button" class="action" disabled={locked || !fits} onclick={() => change('Add')}>{several ? `Add level ${levels.total + 1}` : 'Add a level'} with {count.format(levels.next_faces)} faces</button>
    {#if !fits}<p class="hint">The free memory is enough for {count.format(levels.max_faces)} faces at most. Close other programs or reduce the faces first.</p>{/if}
    {#if several}
        <div class="line">
            {#if levels.current > 1}<button type="button" class="action" disabled={locked} use:tooltip={{ title: 'Delete lower levels', hint: `Level ${levels.current} becomes the lowest. The surface stays as it is.` }} onclick={() => change('DeleteLower')}>Delete lower</button>{/if}
            {#if levels.current < levels.total}<button type="button" class="action" disabled={locked} use:tooltip={{ title: 'Delete higher levels', hint: `Level ${levels.current} becomes the highest. The finer detail is lost.` }} onclick={() => change('DeleteHigher')}>Delete higher</button>{/if}
        </div>
    {/if}
</Section>
<style>
    .step { display: grid; grid-template-columns: auto 1fr auto; align-items: center; gap: 6px; }
    .step span { display: flex; flex-direction: column; align-items: center; color: var(--text); font-weight: 600; }
    .step small { color: var(--muted); font-size: inherit; font-weight: 400; }
    .line > button { flex: 1; }
</style>
