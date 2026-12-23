<script lang="ts">
    // Mirrored strokes, one switch for each axis.
    import { tooltip } from '$lib/tooltip';
    import type { Axes } from '$lib/types';
    let { axes, flat = false, disabled = false, onchange }: { axes: Axes; flat?: boolean; disabled?: boolean; onchange: (axes: Axes) => void } = $props();
    const names = $derived(flat ? ['X', 'Y'] : ['X', 'Y', 'Z']);
    const hint = $derived(flat ? ['Mirror left and right', 'Mirror top and bottom'] : ['Mirror across the object’s X axis', 'Mirror across the object’s Y axis', 'Mirror across the object’s Z axis']);
</script>
<div role="group" aria-label="Mirror strokes"><span aria-hidden="true">Mirror</span>
    {#each names as name, i}<button type="button" aria-label={hint[i]} aria-pressed={axes[i]} {disabled} use:tooltip={{ title: hint[i] }} onclick={() => onchange(axes.map((on, at) => at === i ? !on : on) as Axes)}>{name}</button>{/each}
</div>
<style>
    div { display: flex; align-items: center; gap: 2px; }
    span { margin-right: 4px; color: var(--muted); }
    button { width: 24px; height: 26px; padding: 0; border: none; border-radius: 3px; background: var(--well); color: var(--muted); font: inherit; cursor: pointer; }
    button:hover { background: var(--hover); color: var(--text); }
    button[aria-pressed='true'] { background: var(--accent); color: var(--on-accent); }
    button:disabled { opacity: .45; cursor: default; }
</style>
