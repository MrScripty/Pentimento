<script lang="ts">
    // Every node there is, by group, with a search that is ready for typing.
    import { onMount, tick } from 'svelte';
    import type { MaterialCatalog, NodeInfo } from '$lib/material-graph';
    import { clampMenuPosition } from '$lib/menuPosition';
    import Icon from '../Icon.svelte';
    let { catalog, at, onpick, onclose }: { catalog: MaterialCatalog; at: { x: number; y: number }; onpick: (kind: string) => void; onclose: () => void } = $props();
    let search = $state('');
    let chosen = $state(0);
    let box: HTMLElement;
    let input: HTMLInputElement;
    let place = $state('visibility:hidden');
    const words = $derived(search.trim().toLowerCase().split(/\s+/).filter(Boolean));
    const matches = (n: NodeInfo) => words.every(w => `${n.label} ${n.hint}`.toLowerCase().includes(w));
    // Names that begin with the search come before those that only mention it.
    const rank = (n: NodeInfo) => words.length && !n.label.toLowerCase().startsWith(words[0]) ? 1 : 0;
    const groups = $derived.by(() => {
        const nodes = catalog.nodes.filter(n => n.group !== 'Output' && matches(n));
        if (words.length) return nodes.length ? [{ label: '', nodes: nodes.sort((a, b) => rank(a) - rank(b)) }] : [];
        return catalog.groups.map(([group, label]) => ({ label, nodes: nodes.filter(n => n.group === group) })).filter(g => g.nodes.length);
    });
    const flat = $derived(groups.flatMap(g => g.nodes));
    onMount(() => {
        const { x, y } = clampMenuPosition(at, { width: box.offsetWidth, height: box.offsetHeight }, { width: innerWidth, height: innerHeight });
        place = `left:${x}px;top:${y}px`;
        // Nothing hidden takes the keyboard, so it must be placed before.
        void tick().then(() => input?.focus({ preventScroll: true }));
    });
    function key(event: KeyboardEvent) {
        event.stopPropagation();
        const by = { ArrowDown: 1, ArrowUp: -1 }[event.key];
        if (by !== undefined && flat.length) {
            chosen = (chosen + by + flat.length) % flat.length;
            box.querySelectorAll('[role="option"]')[chosen]?.scrollIntoView({ block: 'nearest' });
        } else if (event.key === 'Enter') { if (flat[chosen]) onpick(flat[chosen].kind); }
        else if (event.key === 'Escape' || event.key === 'Tab') onclose();
        else return;
        event.preventDefault();
    }
</script>
<svelte:window onpointerdown={event => { if (!box.contains(event.target as Node)) onclose(); }} />
<div bind:this={box} class="add-node" role="dialog" tabindex="-1" aria-label="Add a node" data-ui-region="add-node" style={place} onkeydown={key}>
    <div class="search"><Icon name="search" size={15} /><input bind:this={input} class="text" role="combobox" aria-label="Search nodes" aria-expanded="true" aria-controls="add-node-list" aria-activedescendant={flat[chosen] ? `add-${flat[chosen].kind}` : undefined} placeholder="Search nodes" bind:value={search} oninput={() => chosen = 0} spellcheck="false" autocomplete="off" /></div>
    <div id="add-node-list" class="list" role="listbox" aria-label="Nodes">
        {#each groups as group}
            {#if group.label}<h3 role="presentation">{group.label}</h3>{/if}
            {#each group.nodes as node}
                {@const index = flat.indexOf(node)}
                <button type="button" role="option" id={`add-${node.kind}`} tabindex="-1" aria-selected={index === chosen} onpointerenter={() => chosen = index} onclick={() => onpick(node.kind)}>{node.label}</button>
            {/each}
        {:else}<p class="hint">No node has this name.</p>{/each}
    </div>
    <p class="about">{flat[chosen]?.hint ?? ''}</p>
</div>
<style>
    .add-node { position: fixed; z-index: 400; width: 236px; padding: 6px; border: 1px solid var(--line); border-radius: 5px; background: var(--raised); box-shadow: 0 8px 24px rgb(0 0 0 / .5); pointer-events: auto; }
    .search { display: flex; align-items: center; gap: 6px; padding: 0 2px 5px; color: var(--muted); }
    .search .text { flex: 1; min-width: 0; }
    .list { height: 292px; overflow-y: auto; }
    h3 { margin: 7px 0 2px 6px !important; }
    .list button { display: block; width: 100%; padding: 4px 8px; border: none; border-radius: 2px; background: transparent; color: var(--text); font: inherit; text-align: left; cursor: pointer; }
    .list button[aria-selected='true'] { background: var(--accent); color: var(--on-accent); }
    .hint { padding: 8px; }
    .about { height: 34px; margin-top: 5px !important; padding: 0 8px; overflow: hidden; color: var(--muted); }
</style>
