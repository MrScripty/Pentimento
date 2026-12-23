<script lang="ts">
    // One foldable part of the dock.
    import type { Snippet } from 'svelte';
    import Icon from './Icon.svelte';
    let { title, open = true, note, grow = false, actions, children }: { title: string; open?: boolean; note?: string; grow?: boolean; actions?: Snippet; children: Snippet } = $props();
    // svelte-ignore state_referenced_locally
    let shown = $state(open);
</script>
<section class:grow={grow && shown} aria-label={title}>
    <header>
        <h2><button type="button" aria-expanded={shown} onclick={() => shown = !shown}><Icon name={shown ? 'down' : 'right'} size={14} />{title}{#if note}<span class="note">{note}</span>{/if}</button></h2>
        {#if actions && shown}{@render actions()}{/if}
    </header>
    {#if shown}<div class="body">{@render children()}</div>{/if}
</section>
<style>
    section { flex: none; border-bottom: 1px solid var(--line); }
    .grow { flex: 1 0 auto; display: flex; flex-direction: column; }
    .grow .body { flex: 1; }
    header { display: flex; align-items: center; padding-right: 6px; }
    h2 { flex: 1; margin: 0; font: inherit; min-width: 0; }
    h2 button { display: flex; align-items: center; gap: 4px; width: 100%; padding: 7px 6px; border: none; background: transparent; color: var(--text); font: inherit; font-weight: 600; text-align: left; cursor: pointer; }
    h2 button:hover { color: #fff; }
    .note { margin-left: 6px; overflow: hidden; white-space: nowrap; text-overflow: ellipsis; color: var(--muted); font-weight: 400; }
    .body { display: flex; flex-direction: column; gap: 5px; padding: 2px 10px 11px; }
</style>
