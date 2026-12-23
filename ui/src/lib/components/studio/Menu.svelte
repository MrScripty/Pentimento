<script lang="ts" generics="T">
    // A drop-down list drawn by the page: the native host never shows the browser's own.
    import { tick } from 'svelte';
    import Icon from './Icon.svelte';
    interface Props {
        label: string; value: T; options: { value: T; label: string; disabled?: boolean; line?: boolean }[];
        /** Shown when no option has the current value. */
        placeholder?: string; disabled?: boolean;
        /** A menu of things to do instead of a choice; it always shows its label. */
        actions?: boolean; onchange: (value: T) => void;
    }
    let { label, value, options, placeholder = '', disabled = false, actions = false, onchange }: Props = $props();
    let open = $state(false);
    let button: HTMLButtonElement;
    let list = $state<HTMLElement>();
    let place = $state('');
    const role = $derived(actions ? 'menuitem' : 'option');
    const chosen = $derived(options.find(option => option.value === value));
    $effect(() => { if (disabled) open = false; });
    async function show() {
        open = true;
        await tick();
        if (!list) return;
        const at = button.getBoundingClientRect();
        const height = Math.min(list.scrollHeight + 2, innerHeight - 16);
        const below = innerHeight - at.bottom - 8 >= height;
        const top = below ? at.bottom + 2 : Math.max(8, Math.min(at.top - height - 2, innerHeight - height - 8));
        const width = Math.max(at.width, list.offsetWidth);
        place = `left:${Math.max(8, Math.min(at.left, innerWidth - width - 8))}px;top:${top}px;min-width:${at.width}px;max-height:${height}px;visibility:visible`;
        (list.querySelector<HTMLElement>('[aria-selected="true"]') ?? list.querySelector<HTMLElement>(`[role="${role}"]`))?.focus();
    }
    function close(refocus = false) { open = false; place = ''; if (refocus) button.focus(); }
    function keydown(event: KeyboardEvent) {
        const items = [...(list?.querySelectorAll<HTMLElement>(`[role="${role}"]:not(:disabled)`) ?? [])];
        const at = items.indexOf(document.activeElement as HTMLElement);
        const to = { ArrowDown: at + 1, ArrowUp: at - 1, Home: 0, End: items.length - 1 }[event.key];
        if (event.key === 'Escape' || event.key === 'Tab') close(event.key === 'Escape');
        else if (to !== undefined) items[(to + items.length) % items.length]?.focus();
        else if (event.key.length === 1) {
            const letter = event.key.toLowerCase();
            [...items.slice(at + 1), ...items.slice(0, at + 1)].find(item => item.textContent?.trim().toLowerCase().startsWith(letter))?.focus();
        } else return;
        if (event.key !== 'Tab') { event.preventDefault(); event.stopPropagation(); }
    }
</script>
<svelte:window onpointerdown={event => { if (open && !list?.contains(event.target as Node) && !button.contains(event.target as Node)) close(); }} onresize={() => close()} />
<button bind:this={button} type="button" class="menu" class:bare={actions} aria-haspopup={actions ? 'menu' : 'listbox'} aria-expanded={open} aria-label={actions ? label : `${label}: ${chosen?.label ?? placeholder}`} {disabled} onclick={() => open ? close() : show()}
    onkeydown={event => { if (!open && event.key === 'ArrowDown') { event.preventDefault(); void show(); } }}>
    <span>{actions ? label : chosen?.label ?? placeholder}</span><Icon name="down" size={14} />
</button>
{#if open}
    <div bind:this={list} class="list" role={actions ? 'menu' : 'listbox'} tabindex="-1" aria-label={label} data-ui-region={`menu-${label}`} style={place} onkeydown={keydown}>
        {#each options as option}
            <button type="button" {role} class:line={option.line} tabindex="-1" aria-selected={actions ? undefined : option.value === value} disabled={option.disabled} onclick={() => { close(true); if (actions || option.value !== value) onchange(option.value); }}>{option.label}</button>
        {/each}
    </div>
{/if}
<style>
    .menu { display: flex; align-items: center; justify-content: space-between; gap: 6px; width: 100%; height: 26px; padding: 0 6px 0 8px; border: none; border-radius: 3px; background: var(--well); color: var(--text); font: inherit; cursor: pointer; }
    .menu span { overflow: hidden; white-space: nowrap; text-overflow: ellipsis; }
    .menu:hover { box-shadow: inset 0 0 0 1px var(--edge); }
    .bare { width: auto; background: transparent; }
    .menu:disabled { opacity: .45; cursor: default; }
    .list { position: fixed; visibility: hidden; z-index: 400; overflow-y: auto; padding: 3px; border: 1px solid var(--line); border-radius: 4px; background: var(--raised); box-shadow: 0 6px 18px rgb(0 0 0 / .5); pointer-events: auto; }
    .list button { display: block; width: 100%; padding: 5px 22px 5px 8px; border: none; border-radius: 2px; background: transparent; color: var(--text); font: inherit; text-align: left; white-space: nowrap; cursor: pointer; }
    .list button:hover, .list button:focus { background: var(--hover); outline: none; }
    .list button[aria-selected='true'] { background: var(--accent); color: var(--on-accent); }
    .list .line { margin-top: 7px; }
    .list .line::before { content: ''; position: absolute; left: 6px; right: 6px; margin-top: -9px; border-top: 1px solid var(--edge); }
    .list button:disabled { opacity: .45; }
</style>
