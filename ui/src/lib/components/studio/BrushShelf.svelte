<script lang="ts">
    // Brushes as the strokes they make. The engine draws the samples.
    import { paintWith, sculptWith, studio } from '$lib/studio.svelte';
    import type { BrushPreview } from '$lib/types';
    import { tooltip } from '$lib/tooltip';
    import Icon from './Icon.svelte';
    let { mode }: { mode: 'Paint' | 'Sculpt' } = $props();
    let naming = $state(false);
    let name = $state('');
    const saved = $derived(mode === 'Paint' ? studio.saved.paint : studio.saved.sculpt);
    const savedChoice = $derived(mode === 'Paint' ? studio.saved.selected_paint : studio.saved.selected_sculpt);
    const builtIn = $derived(studio.paint && !studio.paint.customized && savedChoice === null ? studio.paint.preset_id : null);
    const locked = $derived(studio.saved.active || (mode === 'Paint' ? studio.painting : studio.sculpting));
    const canSave = $derived(studio.saved.available && !locked);
    const send = (command: { SaveBrushPreset: { name: string } } | { SelectSavedBrushPreset: { preset_id: number } }) => mode === 'Paint' ? paintWith(command) : sculptWith(command);
    function save(event: SubmitEvent) {
        event.preventDefault();
        if (!canSave || !name.trim()) return;
        send({ SaveBrushPreset: { name: name.trim() } });
        naming = false; name = '';
    }
    function draw(canvas: HTMLCanvasElement, sample: BrushPreview | undefined) {
        const paint = (sample: BrushPreview | undefined) => {
            const size = studio.previews;
            const context = canvas.getContext('2d');
            if (!context || !size) return;
            canvas.width = size.width; canvas.height = size.height;
            if (!sample || sample.coverage.length !== size.width * size.height * 2) return;
            const image = context.createImageData(size.width, size.height);
            for (let i = 0; i < size.width * size.height; i += 1) {
                image.data.set([222, 222, 222, parseInt(sample.coverage.slice(i * 2, i * 2 + 2), 16)], i * 4);
            }
            context.putImageData(image, 0, 0);
        };
        paint(sample);
        return { update: paint };
    }
</script>
{#snippet brush(label: string, chosen: boolean, sample: BrushPreview | undefined, onclick: () => void)}
    <button type="button" class="brush" aria-pressed={chosen} disabled={locked} {onclick}>
        {#if mode === 'Paint'}<canvas aria-hidden="true" use:draw={sample}></canvas>{/if}<span>{label}</span>
    </button>
{/snippet}
{#if mode === 'Paint'}
    <div class="shelf" role="group" aria-label="Brushes">
        {#each studio.presets as preset (preset.id)}
            {@render brush(preset.name, builtIn === preset.id, studio.previews?.built_in.find(p => p.id === preset.id), () => paintWith({ SelectBrushPreset: { preset_id: preset.id } }))}
        {/each}
    </div>
{/if}
{#if saved.length}
    <div class="shelf" class:words={mode === 'Sculpt'} role="group" aria-label="Your brushes">
        {#each saved as entry (entry.id)}
            {@render brush(entry.name, savedChoice === entry.id, studio.previews?.saved.find(p => p.id === entry.id), () => send({ SelectSavedBrushPreset: { preset_id: entry.id } }))}
        {/each}
    </div>
{/if}
{#if naming}
    <form class="line" onsubmit={save}>
        <!-- svelte-ignore a11y_autofocus -->
        <input class="text" type="text" aria-label="Brush name" placeholder="Name" maxlength="64" autofocus bind:value={name} onkeydown={event => { if (event.key === 'Escape') { naming = false; event.stopPropagation(); } }} />
        <button type="submit" class="action" disabled={!canSave || !name.trim()}>Save</button>
        <button type="button" class="tool" aria-label="Cancel" onclick={() => naming = false}><Icon name="close" size={16} /></button>
    </form>
{:else}
    <button type="button" class="action" disabled={!canSave} use:tooltip={{ title: 'Save this brush', hint: 'Keeps every brush setting on this computer. Using a name again replaces that brush.', side: 'left' }} onclick={() => naming = true}>Save this brush</button>
{/if}
{#if studio.saved.notice}<p class="notice" role="status">{studio.saved.notice}</p>{/if}
<style>
    .shelf { display: grid; grid-template-columns: repeat(3, 1fr); gap: 3px; max-height: 214px; overflow-y: auto; }
    .words { grid-template-columns: repeat(2, 1fr); }
    .brush { display: flex; flex-direction: column; align-items: stretch; min-width: 0; padding: 3px 4px 2px; border: none; border-radius: 3px; background: var(--well); color: var(--muted); font-size: 11px; cursor: pointer; }
    .brush:hover { box-shadow: inset 0 0 0 1px var(--edge); color: var(--text); }
    .brush[aria-pressed='true'] { box-shadow: inset 0 0 0 2px var(--accent); color: var(--text); }
    canvas { width: 100%; height: 24px; }
    span { overflow: hidden; white-space: nowrap; text-overflow: ellipsis; }
</style>
