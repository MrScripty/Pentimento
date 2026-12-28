<script lang="ts">
    // The control of one setting, whichever kind the catalog says it is.
    import type { ParamValue, RampStop, Setting, Triple } from '$lib/material-graph';
    import { tooltip } from '$lib/tooltip';
    import Check from '../Check.svelte';
    import Choice from '../Choice.svelte';
    import Icon from '../Icon.svelte';
    import Menu from '../Menu.svelte';
    import Slider from '../Slider.svelte';
    import ColorField from './ColorField.svelte';
    import RampField from './RampField.svelte';
    let { setting, value, onchange }: { setting: Setting; value: ParamValue; onchange: (value: ParamValue) => void } = $props();
    const control = $derived(setting.control);
    const hint = $derived(setting.hint || undefined);
    const triple = $derived(value as Triple);
    const seeds = 16_777_215;
    function typed(event: Event) {
        const input = event.currentTarget as HTMLInputElement;
        const next = Math.round(input.valueAsNumber);
        if (Number.isFinite(next)) onchange(Math.max(0, Math.min(seeds, next)));
        input.value = String(value);
    }
</script>
{#if control === 'Seed'}
    <div class="line">
        <label><span>{setting.label}</span><input class="text" type="number" min="0" max={seeds} step="1" value={value as number} onchange={typed} /></label>
        <button type="button" class="tool" aria-label="Another variation" use:tooltip={{ title: 'Another variation' }} onclick={() => onchange(((value as number) + 1) % (seeds + 1))}><Icon name="reset" size={16} /></button>
    </div>
{:else if 'Number' in control}
    {@const n = control.Number}
    <Slider label={setting.label} {hint} value={value as number} min={n.min} max={n.max} step={n.step} power={n.power} unit={n.unit} {onchange} />
{:else if 'Toggle' in control}
    <Check label={setting.label} {hint} checked={value as boolean} {onchange} />
{:else if 'Color' in control}
    <ColorField label={setting.label} value={triple} {onchange} />
{:else if 'Ramp' in control}
    <RampField label={setting.label} value={value as RampStop[]} {onchange} />
{:else if 'Choice' in control}
    {@const options = control.Choice.options}
    <div class="named" role="group" aria-label={setting.label} use:tooltip={hint ? { title: setting.label, hint } : null}><span>{setting.label}</span>
        {#if options.length <= 3}<Choice label={setting.label} value={value as string} {options} {onchange} />
        {:else}<Menu label={setting.label} value={value as string} {options} {onchange} />{/if}
    </div>
{:else if 'Vector' in control}
    {@const v = control.Vector}
    <div class="named" role="group" aria-label={setting.label}><span>{setting.label}</span>
        {#each ['X', 'Y', 'Z'] as axis, i}
            <Slider label={axis} {hint} value={triple[i]} min={v.min} max={v.max} step={v.step} unit={v.unit} onchange={next => onchange(triple.map((old, at) => at === i ? next : old) as Triple)} />
        {/each}
    </div>
{:else}
    <p class="named"><span>{setting.label}</span>{'Link' in control ? control.Link.label : control.Surface.label}</p>
{/if}
<style>
    .named { display: flex; flex-direction: column; gap: 3px; }
    .named > span { color: var(--muted); }
    label { display: flex; align-items: center; justify-content: space-between; gap: 8px; padding-left: 8px; }
    label .text { width: 96px; text-align: right; }
    .text::-webkit-inner-spin-button { appearance: none; }
</style>
