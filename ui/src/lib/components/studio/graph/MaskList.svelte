<script lang="ts">
    // Masks worked out from the shape of the object, joined from the bottom up.
    import { addMask, applies, changeMask, maskInfo, moveMask, valueOf, withValue, type Change, type MaskLayer, type MaskStack, type MaterialCatalog, type Setting } from '$lib/material-graph';
    import { tooltip } from '$lib/tooltip';
    import Icon from '../Icon.svelte';
    import Menu from '../Menu.svelte';
    import SettingField from './SettingField.svelte';
    interface Props {
        catalog: MaterialCatalog; stack: MaskStack; onchange: (stack: MaskStack, change: Change) => void;
        /** Opens the graph of a mask that has one. */
        onedit: (id: number) => void;
    }
    let { catalog, stack, onchange, onedit }: Props = $props();
    let open = $state<number | null>(null);
    let dragged = $state<{ id: number; to: number } | null>(null);
    let list = $state<HTMLElement>();
    // The last one is joined last, and shown on top like the layers are.
    const rows = $derived([...(dragged ? moveMask(stack, dragged.id, dragged.to) : stack)].reverse());
    const end = $derived(catalog.nodes.find(n => n.group === 'Output')!.kind);
    /** The first mask has nothing below it to be joined with. */
    const shape = (mask: MaskLayer) => catalog.mask_shape.filter(s => s.key !== 'blend' || stack[0]?.id !== mask.id);
    const label = (mask: MaskLayer) => maskInfo(catalog, mask.kind)?.label ?? mask.kind;
    function blendOf(mask: MaskLayer): string {
        const setting = shape(mask).find(s => s.key === 'blend');
        if (!setting || typeof setting.control === 'string' || !('Choice' in setting.control)) return '';
        const value = valueOf(mask.values, setting);
        return setting.control.Choice.options.find(o => o.value === value)?.label ?? '';
    }
    function add(kind: string) {
        const graph = kind === 'Graph' ? { nodes: [{ id: 1, kind: end, at: [0, 0] as [number, number] }], links: [] } : undefined;
        const added = addMask(stack, catalog, kind, graph);
        if (!added) return;
        open = added.id;
        onchange(added.stack, { what: `Add ${maskInfo(catalog, kind)!.label.toLowerCase()}` });
        if (graph) onedit(added.id);
    }
    const set = (mask: MaskLayer, setting: Setting, value: Parameters<typeof withValue>[2]) =>
        onchange(changeMask(stack, mask.id, { values: withValue(mask.values, setting, value) }), { what: `Change ${setting.label.toLowerCase()}`, run: `${mask.id}:${setting.key}` });
    function grab(event: PointerEvent, id: number) {
        if (event.button !== 0) return;
        (event.currentTarget as HTMLElement).setPointerCapture(event.pointerId);
        dragged = { id, to: stack.findIndex(m => m.id === id) };
    }
    function drag(event: PointerEvent) {
        if (!dragged || !list) return;
        const others = [...list.querySelectorAll<HTMLElement>('[data-mask]')].filter(e => Number(e.dataset.mask) !== dragged!.id);
        const above = others.filter(e => { const box = e.getBoundingClientRect(); return event.clientY > box.top + Math.min(box.height, 30) / 2; }).length;
        const to = stack.length - 1 - above;
        if (to !== dragged.to) dragged = { ...dragged, to };
    }
    function drop() {
        const done = dragged;
        dragged = null;
        if (done && stack.findIndex(m => m.id === done.id) !== done.to) onchange(moveMask(stack, done.id, done.to), { what: 'Move mask' });
    }
    function gripKey(event: KeyboardEvent, id: number) {
        const by = { ArrowUp: 1, ArrowDown: -1 }[event.key];
        if (!by) return;
        event.preventDefault();
        event.stopPropagation();
        const at = stack.findIndex(m => m.id === id);
        if (stack[at + by]) onchange(moveMask(stack, id, at + by), { what: 'Move mask' });
    }
</script>
<div class="masks">
    <Menu label="Add mask" actions value={null} options={catalog.masks.map(m => ({ value: m.kind as string | null, label: m.label }))} disabled={catalog.max_masks !== null && stack.length >= catalog.max_masks} onchange={kind => kind && add(kind)} />
    {#if rows.length}
        <ul bind:this={list} aria-label="Masks">
            {#each rows as mask (mask.id)}
                {@const info = maskInfo(catalog, mask.kind)}
                {@const on = mask.on ?? true}
                {@const shown = open === mask.id}
                <li data-mask={mask.id} class:dragged={dragged?.id === mask.id}>
                    <div class="head" class:off={!on}>
                        <button type="button" class="tool" aria-label={`${on ? 'Turn off' : 'Turn on'} ${label(mask)}`} aria-pressed={on} onclick={() => onchange(changeMask(stack, mask.id, { on: !on }), { what: on ? 'Turn mask off' : 'Turn mask on' })}><Icon name={on ? 'eye' : 'closedEye'} size={16} /></button>
                        <button type="button" class="name" aria-expanded={shown} use:tooltip={info ? { title: info.label, hint: info.hint, side: 'left' } : null} onclick={() => open = shown ? null : mask.id}>{label(mask)}<em>{blendOf(mask)}</em></button>
                        <button type="button" class="tool grip" aria-label={`Move ${label(mask)}. Use the up and down arrows`} disabled={stack.length < 2} onpointerdown={event => grab(event, mask.id)} onpointermove={drag} onpointerup={drop} onpointercancel={() => dragged = null} onkeydown={event => gripKey(event, mask.id)}><Icon path="M6 9 L18 9 M6 15 L18 15" size={16} /></button>
                        <button type="button" class="tool" aria-label={`Delete ${label(mask)}`} onclick={() => onchange(stack.filter(m => m.id !== mask.id), { what: 'Delete mask' })}><Icon name="trash" size={16} /></button>
                    </div>
                    {#if shown && info && !dragged}
                        <div class="body">
                            {#if mask.graph}<button type="button" class="action" onclick={() => onedit(mask.id)}>Edit graph</button>{/if}
                            {#each [...info.settings, ...shape(mask)] as setting (setting.key)}
                                {#if applies(setting, [...info.settings, ...catalog.mask_shape], mask.values)}<SettingField {setting} value={valueOf(mask.values, setting)} onchange={value => set(mask, setting, value)} />{/if}
                            {/each}
                        </div>
                    {/if}
                </li>
            {/each}
        </ul>
    {:else}<p class="hint">Without a mask the layer covers the whole object.</p>{/if}
</div>
<style>
    .masks { display: flex; flex-direction: column; align-items: flex-start; gap: 5px; }
    ul { width: 100%; margin: 0; padding: 0; list-style: none; border-radius: 3px; background: var(--well); }
    li + li { border-top: 1px solid var(--panel); }
    .dragged { background: var(--active); }
    .head { display: flex; align-items: center; height: 30px; padding: 0 2px; }
    .off .name { opacity: .5; }
    .name { flex: 1; display: flex; justify-content: space-between; gap: 8px; min-width: 0; height: 100%; align-items: center; padding: 0 6px; border: none; background: transparent; color: var(--text); font: inherit; text-align: left; white-space: nowrap; cursor: pointer; }
    em { overflow: hidden; text-overflow: ellipsis; color: var(--muted); font-style: normal; }
    .grip { cursor: ns-resize; touch-action: none; }
    .body { display: flex; flex-direction: column; gap: 5px; padding: 4px 8px 10px; background: var(--panel); }
</style>
