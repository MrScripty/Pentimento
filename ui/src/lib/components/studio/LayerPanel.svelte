<script lang="ts">
    import { addLayer, layerCommand, layerRows, type LayerEdit, type LayerRow } from '$lib/layers';
    import { paintWith, studio } from '$lib/studio.svelte';
    import { tooltip } from '$lib/tooltip';
    import Icon, { type Mark } from './Icon.svelte';
    import MaterialGallery from './MaterialGallery.svelte';
    import Menu from './Menu.svelte';
    import Slider from './Slider.svelte';
    const rows = $derived(layerRows(studio.target, studio.canvasLayers));
    const active = $derived(rows.find(row => row.active));
    const at = $derived(rows.findIndex(row => row.active));
    const object = $derived(studio.target.uv_layers);
    const held = $derived(studio.painting || !!object?.active || (studio.onObject && !!(object?.conflicted || object?.projection_preview)));
    let renaming = $state<number | null>(null);
    let choosing = $state(false);
    function edit(id: number, change: LayerEdit) {
        const command = layerCommand(studio.onObject, id, change);
        if (command && !held) paintWith(command);
    }
    function rename(event: Event, row: LayerRow) {
        if (renaming !== row.id) return;
        renaming = null;
        const name = (event.currentTarget as HTMLInputElement).value.trim();
        if (name && name !== row.name) edit(row.id, { rename: name });
    }
    // Dragging a layer shows where it will land; its place counts from the bottom.
    let dragged = $state<number | null>(null);
    let over = $state<number | null>(null);
    let list = $state<HTMLElement>();
    function moveDrag(event: PointerEvent) {
        if (dragged === null || !list) return;
        const items = [...list.children];
        const index = items.findIndex(item => event.clientY < item.getBoundingClientRect().bottom);
        const row = index < 0 ? rows.length - 1 : index;
        if (over !== null || row !== rows.findIndex(r => r.id === dragged)) over = row;
    }
    function endDrag() {
        const from = rows.findIndex(row => row.id === dragged);
        if (dragged !== null && over !== null && over !== from) edit(dragged, { moveTo: rows.length - 1 - over });
        dragged = over = null;
    }
    function key(event: KeyboardEvent, row: LayerRow, index: number) {
        if (event.key === 'F2') renaming = row.id;
        else if (event.altKey && event.key === 'ArrowUp' && index > 0) edit(row.id, { moveTo: rows.length - index });
        else if (event.altKey && event.key === 'ArrowDown' && index < rows.length - 1) edit(row.id, { moveTo: rows.length - index - 2 });
        else return;
        event.preventDefault();
    }
</script>
{#snippet tool(icon: Mark, label: string, disabled: boolean, onclick: () => void, pressed?: boolean, hint?: string)}
    <button type="button" class="tool" aria-label={label} aria-pressed={pressed} {disabled} use:tooltip={{ title: label, hint }} {onclick}><Icon name={icon} size={17} /></button>
{/snippet}
{#if studio.onObject && object && object.receivers.length > 0}
    <Menu label="Object" value={object.receiver} placeholder="Click an object to paint it" disabled={studio.painting} options={object.receivers.map(r => ({ value: r.mesh_id as number | null, label: r.name }))} onchange={id => { if (id !== null) paintWith({ UvLayers: { command: { SelectReceiver: { mesh_id: id } } } }); }} />
{/if}
{#if rows.length === 0}
    {#if studio.onObject && object?.receiver != null}
        <button type="button" class="action" disabled={held} onclick={() => paintWith({ UvLayers: { command: 'Enable' } })}>Add layers to this object</button>
    {:else}
        <p class="hint">{studio.onObject ? 'Paint on an object to see its layers here.' : 'This canvas has no layers yet.'}</p>
    {/if}
{:else}
    <div class="line">
        <Menu label="Blending" value={active?.blend ?? null} disabled={held || !active} options={studio.catalog.blend_modes.map(m => ({ value: m.mode as typeof m.mode | null, label: m.label }))} onchange={mode => { if (active && mode) edit(active.id, { blend: mode }); }} />
        {@render tool(active?.alphaLocked ? 'alphaLock' : 'alphaLock', 'Lock transparency', held || !active, () => active && edit(active.id, { alphaLocked: !active.alphaLocked }), !!active?.alphaLocked, 'Recolor what is painted without adding or removing any.')}
        {@render tool(active?.locked ? 'lock' : 'unlock', 'Lock layer', held || !active, () => active && edit(active.id, { locked: !active.locked }), !!active?.locked)}
    </div>
    <Slider label="Layer opacity" value={Math.round((active?.opacity ?? 1) * 100)} min={0} max={100} unit="%" disabled={held || !active} onchange={opacity => active && edit(active.id, { opacity: opacity / 100 })} />
    <div bind:this={list} class="layers" role="list" aria-label="Layers, top first" onpointermove={moveDrag} onpointerup={endDrag} onpointercancel={() => { dragged = over = null; }}>
        {#each rows as row, index (row.id)}
            <div role="listitem" class="layer" class:active={row.active} class:dragged={dragged === row.id && over !== null} class:above={over === index && over < rows.findIndex(r => r.id === dragged)} class:below={over === index && over > rows.findIndex(r => r.id === dragged)}>
                <button type="button" class="tool" aria-label={`Show ${row.name}`} aria-pressed={row.visible} disabled={held} onclick={() => edit(row.id, { visible: !row.visible })}><Icon name={row.visible ? 'eye' : 'closedEye'} size={17} /></button>
                {#if renaming === row.id}
                    <!-- svelte-ignore a11y_autofocus -->
                    <input class="text" type="text" aria-label="Layer name" value={row.name} maxlength="256" autofocus onfocus={event => event.currentTarget.select()} onblur={event => rename(event, row)} onkeydown={event => { if (event.key === 'Enter') event.currentTarget.blur(); if (event.key === 'Escape') { renaming = null; event.stopPropagation(); } }} />
                {:else}
                    <button type="button" class="name" class:dim={!row.visible} aria-label={`${row.name}${row.live?.filled ? ', filled by a material' : row.live ? ', masked by the shape' : ''}${row.active ? ', active layer' : ''}`} aria-pressed={row.active} disabled={held} onclick={() => { if (!row.active) edit(row.id, 'select'); }} ondblclick={() => renaming = row.id} onkeydown={event => key(event, row, index)}
                        onpointerdown={event => { if (event.button === 0 && rows.length > 1) { dragged = row.id; over = null; } }}>{row.name}{#if row.live}<Icon name="graph" size={13} />{/if}{#if row.alphaLocked}<Icon name="alphaLock" size={13} />{/if}{#if row.locked}<Icon name="lock" size={13} />{/if}</button>
                {/if}
                {#if row.mask}
                    <button type="button" class="tool" aria-label={`Paint mask of ${row.name}`} aria-pressed={row.active && row.mask.painting} class:off={!row.mask.enabled} disabled={held || !row.mask.enabled} use:tooltip={{ title: 'Paint this mask', hint: 'White shows the layer and black hides it. Click again to paint color.', side: 'left' }}
                        onclick={() => { if (!row.active) edit(row.id, 'select'); edit(row.id, { paint: row.active && row.mask?.painting ? 'Color' : 'Mask' }); }}><Icon name="mask" size={17} /></button>
                {/if}
            </div>
        {/each}
    </div>
    <div class="bar" role="toolbar" aria-label="Layer actions">
        {@render tool('add', 'New layer', held, () => paintWith(addLayer(studio.onObject)))}
        {#if studio.onObject}{@render tool('graph', 'New material layer', held, () => choosing = !choosing, choosing, 'A layer that follows the shape of the object, such as worn paint, wood or moss.')}{/if}
        {@render tool('duplicate', 'Duplicate layer', held || !active, () => active && edit(active.id, 'duplicate'))}
        {@render tool('merge', 'Merge down', held || !active || at >= rows.length - 1, () => active && edit(active.id, 'mergeDown'), undefined, 'Combine this layer with the one below it.')}
        {#if studio.onObject}
            {#if active?.mask}
                {@render tool(active.mask.enabled ? 'eye' : 'closedEye', active.mask.enabled ? 'Turn mask off' : 'Turn mask on', held, () => active && active.mask && edit(active.id, { maskEnabled: !active.mask.enabled }))}
                {@render tool('close', 'Remove mask', held, () => active && edit(active.id, 'removeMask'))}
            {:else}
                {@render tool('mask', 'Add mask', held || !active, () => active && edit(active.id, 'addMask'), undefined, 'Hide parts of the layer by painting, without losing them.')}
            {/if}
        {/if}
        <span></span>
        {@render tool('trash', 'Delete layer', held || !active || rows.length === 1, () => active && edit(active.id, 'delete'))}
    </div>
{/if}
{#if choosing && studio.onObject && rows.length > 0}<MaterialGallery disabled={held} onclose={() => choosing = false} />{/if}
{#if object?.conflicted}<p class="notice" role="status">This object's texture was changed elsewhere. Reopen the project before painting it.</p>{/if}
<style>
    .layers { display: flex; flex-direction: column; gap: 1px; min-height: 96px; max-height: 260px; overflow-y: auto; border-radius: 3px; background: var(--well); padding: 1px; }
    .layer { position: relative; display: flex; align-items: center; min-height: 30px; padding: 0 2px; background: var(--raised); }
    .layer.active { background: var(--active); }
    .dragged { opacity: .45; }
    .above::before, .below::after { content: ''; position: absolute; left: 0; right: 0; height: 2px; background: var(--accent); z-index: 1; }
    .above::before { top: -1px; }
    .below::after { bottom: -1px; }
    .name { flex: 1; min-width: 0; display: flex; align-items: center; gap: 5px; height: 30px; padding: 0 6px; border: none; background: transparent; color: var(--text); font: inherit; text-align: left; overflow: hidden; white-space: nowrap; cursor: pointer; }
    .dim, .off { opacity: .5; }
    .text { flex: 1; min-width: 0; }
    .bar { display: flex; gap: 2px; }
    .bar span { flex: 1; }
</style>
