<script lang="ts">
    // Settings of the chosen node, beside the canvas so they stay readable at any zoom.
    import { applies, nodeInfo, valueOf, type GraphLink, type GraphNode, type MaterialCatalog, type MaterialGraph, type ParamValue, type Setting } from '$lib/material-graph';
    import { tooltip } from '$lib/tooltip';
    import Icon from '../Icon.svelte';
    import SettingField from './SettingField.svelte';
    let { catalog, graph, node, picture, onset, onunlink, onreset }: { catalog: MaterialCatalog; graph: MaterialGraph; node: GraphNode; picture?: string; onset: (setting: Setting, value: ParamValue) => void; onunlink: (link: GraphLink) => void; onreset: () => void } = $props();
    const info = $derived(nodeInfo(catalog, node.kind));
    const linkTo = (key: string) => graph.links.find(l => l.to === node.id && l.input === key);
    function source(link: GraphLink): string {
        const from = nodeInfo(catalog, graph.nodes.find(n => n.id === link.from)?.kind ?? '');
        const output = from?.outputs.find(o => o.key === link.output);
        return from && output ? from.outputs.length > 1 ? `${from.label}, ${output.label}` : from.label : '';
    }
</script>
{#if info}
    <div class="settings" role="group" aria-label={`Settings of ${info.label}`}>
        <header><h2>{info.label}</h2><button type="button" class="tool" aria-label="Back to the first settings" disabled={!Object.keys(node.values ?? {}).length} use:tooltip={{ title: 'Back to the first settings', side: 'left' }} onclick={onreset}><Icon name="reset" size={16} /></button></header>
        <p class="hint">{info.hint}</p>
        {#if picture}<img src={picture} alt={`${info.label} on a sample object`} />{/if}
        {#each info.inputs as setting (setting.key)}
            {@const link = linkTo(setting.key)}
            {#if link}
                <div class="linked"><span>{setting.label}</span><em>{source(link)}</em><button type="button" class="tool" aria-label={`Unlink ${setting.label}`} use:tooltip={{ title: 'Unlink', side: 'left' }} onclick={() => onunlink(link)}><Icon name="close" size={14} /></button></div>
            {:else if applies(setting, info.inputs, node.values)}
                <SettingField {setting} value={valueOf(node.values, setting)} onchange={value => onset(setting, value)} />
            {/if}
        {/each}
        {#if !info.inputs.length}<p class="hint">This node has no settings.</p>{/if}
    </div>
{/if}
<style>
    .settings { display: flex; flex-direction: column; gap: 6px; }
    header { display: flex; align-items: center; justify-content: space-between; }
    h2 { margin: 0; font: inherit; font-weight: 600; }
    img { align-self: center; width: 128px; height: 128px; }
    .linked { display: flex; align-items: center; gap: 8px; height: 26px; padding-left: 8px; border: 1px dashed var(--edge); border-radius: 3px; }
    .linked em { flex: 1; min-width: 0; overflow: hidden; white-space: nowrap; text-overflow: ellipsis; text-align: right; color: var(--muted); font-style: normal; }
</style>
