<script lang="ts">
    // A checkbox that keeps showing the accepted value until a new one is reported.
    import { tooltip } from '$lib/tooltip';
    let { label, checked, disabled = false, hint, onchange }: { label: string; checked: boolean; disabled?: boolean; hint?: string; onchange: (checked: boolean) => void } = $props();
</script>
<button type="button" role="checkbox" aria-checked={checked} {disabled} use:tooltip={hint ? { title: label, hint } : null} onclick={() => onchange(!checked)}>
    <svg width="15" height="15" viewBox="0 0 15 15" aria-hidden="true"><rect x=".5" y=".5" width="14" height="14" rx="2.5" class:checked />{#if checked}<path d="M3.5 7.8 L6.4 10.6 L11.6 4.6" />{/if}</svg>{label}
</button>
<style>
    button { display: flex; align-items: center; gap: 7px; min-height: 24px; padding: 0 2px; border: none; background: transparent; color: var(--text); font: inherit; text-align: left; cursor: pointer; }
    button:disabled { opacity: .45; cursor: default; }
    rect { fill: var(--well); stroke: var(--edge); }
    .checked { fill: var(--accent); stroke: var(--accent); }
    path { fill: none; stroke: var(--on-accent); stroke-width: 2; stroke-linecap: round; stroke-linejoin: round; }
</style>
