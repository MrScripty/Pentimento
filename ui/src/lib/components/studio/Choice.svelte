<script lang="ts" generics="T extends string">
    // A few alternatives side by side.
    import { tooltip, type Tooltip } from '$lib/tooltip';
    let { label, value, options, disabled = false, onchange }: { label: string; value: T | null; options: { value: T; label: string; path?: string; hint?: string; disabled?: boolean }[]; disabled?: boolean; onchange: (value: T) => void } = $props();
    const tip = (option: { label: string; hint?: string; path?: string }): Tooltip | null => option.hint || option.path ? { title: option.label, hint: option.hint } : null;
</script>
<div role="group" aria-label={label}>
    {#each options as option}
        <button type="button" aria-pressed={option.value === value} aria-label={option.path ? option.label : undefined} disabled={disabled || option.disabled} use:tooltip={tip(option)} onclick={() => { if (option.value !== value) onchange(option.value); }}>{#if option.path}<svg width="30" height="20" viewBox="0 0 30 20" aria-hidden="true"><path d={option.path} /></svg>{:else}{option.label}{/if}</button>
    {/each}
</div>
<style>
    div { display: flex; border-radius: 3px; overflow: hidden; background: var(--well); }
    button { flex: 1; display: grid; place-items: center; height: 26px; padding: 0 9px; border: none; border-right: 1px solid var(--panel); background: transparent; color: var(--muted); font: inherit; white-space: nowrap; cursor: pointer; }
    button:last-child { border-right: none; }
    button:hover { background: var(--hover); color: var(--text); }
    button[aria-pressed='true'] { background: var(--accent); color: var(--on-accent); }
    button:disabled { opacity: .45; cursor: default; }
    path { fill: none; stroke: currentColor; stroke-width: 1.6; }
</style>
