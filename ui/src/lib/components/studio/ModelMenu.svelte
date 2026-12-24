<script lang="ts">
    // Choices for a key such as X, at the pointer. Letters stay with the renderer, so
    // the menu does not take the keyboard.
    import { deleting, merging, type NamedAction } from '$lib/modeling';
    import { modelWith, studio } from '$lib/studio.svelte';
    import type { ModelMenu } from '$lib/types';
    let { menu, at }: { menu: ModelMenu; at: { x: number; y: number } } = $props();
    const title = $derived(menu === 'Delete' ? 'Delete' : 'Merge');
    // D dissolves the kind of element that is being selected.
    const dissolving = $derived({ Vertex: 'DissolveVertices', Edge: 'DissolveEdges', Face: 'DissolveFaces' }[studio.elements]);
    const items = $derived<NamedAction[]>(menu === 'Delete' ? deleting.map(item => item.action === dissolving ? { ...item, key: 'D' } : item) : merging);
    // It opens where the pointer was and stays there.
    // svelte-ignore state_referenced_locally
    const start = { ...at };
    let width = $state(0);
    let height = $state(0);
    const left = $derived(Math.max(8, Math.min(start.x - 20, innerWidth - width - 8)));
    const top = $derived(Math.max(8, Math.min(start.y - 14, innerHeight - height - 8)));
</script>
<div class="menu interactive" role="menu" tabindex="-1" aria-label={title} data-ui-region="model-menu" bind:offsetWidth={width} bind:offsetHeight={height} style:left={`${left}px`} style:top={`${top}px`}>
    {#each items as item}
        <button type="button" role="menuitem" onclick={() => modelWith({ Act: item.action })}>{item.label}{#if item.key}<kbd aria-hidden="true">{item.key}</kbd>{/if}</button>
    {/each}
    {#if menu === 'Merge'}<button type="button" role="menuitem" onclick={() => modelWith({ Run: { MergeByDistance: { distance: 0.01 } } })}>By distance<kbd aria-hidden="true">B</kbd></button>{/if}
    <button type="button" role="menuitem" class="last" onclick={() => modelWith({ SetMenu: null })}>Cancel<kbd aria-hidden="true">Esc</kbd></button>
</div>
<style>
    .menu { position: fixed; z-index: 400; min-width: 170px; padding: 3px; border: 1px solid var(--line); border-radius: 4px; background: var(--raised); box-shadow: 0 6px 18px rgb(0 0 0 / .5); }
    button { display: flex; justify-content: space-between; gap: 18px; width: 100%; padding: 5px 8px; border: none; border-radius: 2px; background: transparent; color: var(--text); font: inherit; text-align: left; cursor: pointer; }
    button:hover, button:focus-visible { background: var(--hover); }
    kbd { color: var(--muted); font: inherit; }
    .last { margin-top: 3px; border-top: 1px solid var(--line); }
</style>
