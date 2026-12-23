<script lang="ts">
    // Settings of one operation, beside the work so its result stays in view.
    import type { Snippet } from 'svelte';
    import Icon from './Icon.svelte';
    let { title, onclose, children }: { title: string; onclose: () => void; children: Snippet } = $props();
</script>
<div class="card interactive" role="dialog" tabindex="-1" aria-label={title} data-ui-region="operation" onkeydown={event => { if (event.key === 'Escape') { event.stopPropagation(); onclose(); } }}>
    <header><h2>{title}</h2><button type="button" class="tool" aria-label="Close" onclick={onclose}><Icon name="close" size={16} /></button></header>
    {@render children()}
</div>
<style>
    .card { position: fixed; z-index: 160; top: calc(var(--under-options) + 10px); right: calc(var(--dock) + 10px); width: 264px; padding: 6px 10px 11px; border: 1px solid var(--line); border-radius: 5px; background: var(--panel); box-shadow: 0 8px 24px rgb(0 0 0 / .45); }
    header { display: flex; align-items: center; justify-content: space-between; margin-bottom: 5px; }
    h2 { margin: 0; font: inherit; font-weight: 600; }
</style>
