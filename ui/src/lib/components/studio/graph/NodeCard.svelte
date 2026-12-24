<script lang="ts">
    // One node on the canvas: its name, its picture and its sockets.
    import { colorToHex } from '$lib/brush-values';
    import { valueOf, type GraphLink, type Setting, type SocketType, type Triple } from '$lib/material-graph';
    import { tooltip } from '$lib/tooltip';
    import { HEAD, NODE_WIDTH, PICTURE, ROW, socketColor, type NodeShape } from './layout';
    export interface Socket { node: number; side: 'in' | 'out'; key: string; type: SocketType }
    interface Props {
        shape: NodeShape; links: GraphLink[]; chosen: boolean; picture?: string;
        /** Why a link being drawn cannot end at a socket; null when it can. */
        refuses: (socket: Socket) => string | null;
        linking: boolean;
        onsocket: (event: PointerEvent, socket: Socket) => void; onsocketkey: (socket: Socket) => void;
        ongrab: (event: PointerEvent, id: number) => void; onchoose: (id: number, add: boolean) => void;
    }
    let { shape, links, chosen, picture, refuses, linking, onsocket, onsocketkey, ongrab, onchoose }: Props = $props();
    const id = $derived(shape.node.id);
    const linked = (key: string) => links.some(l => l.to === id && l.input === key);
    const used = (key: string) => links.some(l => l.from === id && l.output === key);
    /** The set value of an input nothing is linked to, in short. */
    function brief(setting: Setting): { text?: string; color?: string } {
        if (typeof setting.control === 'string' || linked(setting.key)) return {};
        const value = valueOf(shape.node.values, setting);
        if ('Color' in setting.control) return { color: colorToHex(value as Triple) };
        return 'Number' in setting.control ? { text: String(Number((value as number).toPrecision(3))) } : {};
    }
</script>
{#snippet dot(key: string, label: string, type: SocketType, side: 'in' | 'out', full: boolean)}
    {@const socket = { node: id, side, key, type }}
    {@const no = linking ? refuses(socket) : null}
    <button type="button" class={`socket ${side}`} class:full class:no={!!no} class:yes={linking && !no} style:--type={socketColor[type]} data-socket={`${id}:${side}:${key}`}
        aria-label={`${label}, ${side === 'in' ? 'input' : 'output'} of ${shape.label}${full ? ', linked' : ''}`}
        onpointerdown={event => onsocket(event, socket)} onclick={event => { if (event.detail === 0) onsocketkey(socket); }}></button>
{/snippet}
<!-- The name is a button for the keyboard; the pointer may take the node anywhere. -->
<!-- svelte-ignore a11y_no_static_element_interactions -->
<div class="node" class:chosen class:end={shape.end} role="group" aria-label={shape.label} data-node={id} style:width={`${NODE_WIDTH}px`} style:height={`${shape.height}px`} style:transform={`translate(${shape.node.at[0]}px, ${shape.node.at[1]}px)`} style:--row={`${ROW}px`} onpointerdown={event => ongrab(event, id)}>
    <button type="button" class="name" aria-pressed={chosen} style:height={`${HEAD}px`} use:tooltip={{ title: shape.label, hint: shape.hint }} onclick={event => { if (event.detail === 0) onchoose(id, event.shiftKey); }}>{shape.label}{#if shape.doing}<em>{shape.doing}</em>{/if}</button>
    {#if shape.picture}<div class="picture" style:height={`${PICTURE}px`}>{#if picture}<img src={picture} alt="" draggable="false" />{/if}</div>{/if}
    {#each shape.outputs as output}
        <div class="row right"><span>{output.label}</span>{@render dot(output.key, output.label, output.socket, 'out', used(output.key))}</div>
    {/each}
    {#each shape.inputs as input}
        {@const short = brief(input)}
        <div class="row">{@render dot(input.key, input.label, input.socket!, 'in', linked(input.key))}<span>{input.label}</span>{#if short.color}<i style:background={short.color}></i>{:else if short.text}<b>{short.text}</b>{/if}</div>
    {/each}
</div>
<style>
    .node { position: absolute; top: 0; left: 0; border-radius: 5px; background: var(--panel); box-shadow: 0 0 0 1px var(--line), 0 3px 9px rgb(0 0 0 / .35); cursor: grab; }
    .chosen { box-shadow: 0 0 0 1.5px var(--accent), 0 3px 9px rgb(0 0 0 / .35); z-index: 1; }
    .name { display: block; width: 100%; padding: 0 8px; border: none; border-radius: 5px 5px 0 0; background: var(--raised); color: var(--text); font: inherit; font-weight: 600; text-align: left; overflow: hidden; white-space: nowrap; text-overflow: ellipsis; cursor: inherit; }
    .name em { margin-left: 7px; color: var(--muted); font-style: normal; font-weight: 400; }
    .end .name { background: var(--active); }
    .picture { display: grid; place-items: center; background: var(--well); }
    img { height: 72px; width: 72px; pointer-events: none; }
    .row { position: relative; display: flex; align-items: center; gap: 6px; height: var(--row); padding: 0 11px; }
    .row span { flex: 1; min-width: 0; overflow: hidden; white-space: nowrap; text-overflow: ellipsis; }
    .right { text-align: right; }
    .row b { font-weight: 400; color: var(--muted); font-variant-numeric: tabular-nums; }
    .row i { width: 20px; height: 11px; border-radius: 2px; box-shadow: inset 0 0 0 1px rgb(255 255 255 / .18); }
    /* The button is larger than the mark, to be easy to hit. */
    .socket { position: absolute; top: calc(var(--row) / 2 - 10px); width: 20px; height: 20px; padding: 0; border: none; border-radius: 50%; background: transparent; cursor: crosshair; }
    .in { left: -10px; }
    .out { right: -10px; }
    .socket::before { content: ''; position: absolute; inset: 5px; border: 2px solid var(--type); border-radius: 50%; background: var(--panel); }
    .full::before { background: var(--type); }
    .socket:hover::before, .yes::before { inset: 3.5px; }
    .no { opacity: .25; cursor: not-allowed; }
</style>
