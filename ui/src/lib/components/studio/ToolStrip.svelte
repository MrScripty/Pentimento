<script lang="ts" generics="Tool extends string, Group extends string">
    // The tools of one workspace, grouped as the catalog groups them.
    import { tooltip } from '$lib/tooltip';
    import type { ToolInfo } from '$lib/types';
    import type { Snippet } from 'svelte';
    import Icon from './Icon.svelte';
    let { label, tools, chosen, disabled = false, onselect, foot }: { label: string; tools: ToolInfo<Tool, Group>[]; chosen: Tool | null; disabled?: boolean; onselect: (tool: Tool) => void; foot?: Snippet } = $props();
    const groups = $derived.by(() => {
        const found: ToolInfo<Tool, Group>[][] = [];
        for (const tool of tools) {
            if (found.at(-1)?.[0].group === tool.group) found.at(-1)!.push(tool); else found.push([tool]);
        }
        return found;
    });
    function keydown(event: KeyboardEvent) {
        const by = { ArrowDown: 1, ArrowRight: 1, ArrowUp: -1, ArrowLeft: -1 }[event.key];
        if (!by) return;
        event.preventDefault();
        const buttons = [...(event.currentTarget as HTMLElement).querySelectorAll('button')];
        const at = buttons.indexOf(document.activeElement as HTMLButtonElement);
        buttons[(at + by + buttons.length) % buttons.length]?.focus();
    }
</script>
<div class="strip interactive" data-ui-region="tool-strip">
    <div role="toolbar" tabindex="-1" aria-label={label} aria-orientation="vertical" onkeydown={keydown}>
        {#each groups as group}
            <div class="group" role="group" aria-label={group[0].group}>
                {#each group as tool (tool.tool)}
                    <button type="button" aria-label={tool.label} aria-pressed={tool.tool === chosen} tabindex={tool.tool === chosen || (chosen === null && tool === tools[0]) ? 0 : -1} {disabled}
                        use:tooltip={{ title: tool.label, hint: tool.hint, key: tool.shortcut, side: 'right' }} onclick={() => onselect(tool.tool)}><Icon path={tool.icon} size={22} /></button>
                {/each}
            </div>
        {/each}
    </div>
    {#if foot}{@render foot()}{/if}
</div>
<style>
    .strip { position: fixed; z-index: 120; left: 0; top: var(--under-options); bottom: 0; width: 44px; display: flex; flex-direction: column; justify-content: space-between; overflow: hidden auto; scrollbar-width: none; background: var(--panel); border-right: 1px solid var(--line); }
    .group { display: flex; flex-direction: column; gap: 1px; padding: 5px; border-bottom: 1px solid var(--line); }
    .group:last-child { border-bottom: none; }
    button { display: grid; place-items: center; width: 34px; height: 32px; padding: 0; border: none; border-radius: 4px; background: transparent; color: var(--text); cursor: pointer; }
    button:hover { background: var(--hover); }
    button[aria-pressed='true'] { background: var(--accent); color: var(--on-accent); }
    button:disabled { cursor: default; }
    @media (max-height: 780px) { button { height: 27px; } .group { padding-block: 3px; } }
</style>
