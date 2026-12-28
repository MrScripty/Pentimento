/**
 * Material graphs and mask stacks as documents, and every edit of them.
 *
 * Which nodes, masks and settings exist is told by the renderer's catalog; nothing
 * here knows one by name except the Material node that every graph ends in. Edits
 * return a new document and leave the old one as it was, so an owner can undo.
 */
/** A surface is everything about how a material takes light. It joins only its like. */
export type SocketType = 'Value' | 'Color' | 'Vector' | 'Surface';
export type Triple = [number, number, number];
export interface RampStop { at: number; color: Triple }
export type ParamValue = boolean | number | string | Triple | RampStop[];
export type Values = Record<string, ParamValue>;

export interface ChoiceOption { value: string; label: string }
export type Control =
    | { Number: { min: number; max: number; step: number; power: number; unit: string; start: number } }
    | { Color: { start: Triple } }
    | { Vector: { min: number; max: number; step: number; unit: string; start: Triple } }
    | { Toggle: { start: boolean } }
    | { Choice: { options: ChoiceOption[]; start: string } }
    | { Ramp: { start: RampStop[] } }
    | { Surface: { label: string } }
    /** Has no value of its own. The label says what counts until something is linked. */
    | { Link: { label: string } }
    | 'Seed';
export interface Setting {
    key: string; label: string; hint: string; control: Control;
    /** Present when the setting can be linked. */
    socket: SocketType | null;
    /** Only used while another setting has one of these choices. */
    when: { key: string; is: string[] } | null;
}
export interface OutputSocket { key: string; label: string; socket: SocketType }
export interface NodeInfo { kind: string; label: string; hint: string; group: string; inputs: Setting[]; outputs: OutputSocket[] }
export interface MaskInfo { kind: string; label: string; hint: string; settings: Setting[] }
export interface MaterialCatalog {
    groups: [string, string][]; nodes: NodeInfo[]; masks: MaskInfo[]; mask_shape: Setting[];
    max_nodes: number | null; max_masks: number | null;
}

export interface GraphNode { id: number; kind: string; values?: Values; at: [number, number] }
export interface GraphLink { from: number; output: string; to: number; input: string }
export interface MaterialGraph { nodes: GraphNode[]; links: GraphLink[] }
export interface MaskLayer { id: number; kind: string; on?: boolean; values?: Values; graph?: MaterialGraph }
export type MaskStack = MaskLayer[];

/** Edits with the same `run` follow each other in one drag and undo as one. */
export interface Change { what: string; run?: string }

export const nodeInfo = (catalog: MaterialCatalog, kind: string) => catalog.nodes.find(n => n.kind === kind);
export const maskInfo = (catalog: MaterialCatalog, kind: string) => catalog.masks.find(m => m.kind === kind);

export function startValue(control: Control): ParamValue {
    if (control === 'Seed') return 0;
    if ('Surface' in control || 'Link' in control) return 0;
    return Object.values(control)[0].start;
}
export const valueOf = (values: Values | undefined, setting: Setting): ParamValue =>
    values?.[setting.key] ?? startValue(setting.control);

/** Whether a setting has any effect, given the others. */
export function applies(setting: Setting, all: Setting[], values: Values | undefined): boolean {
    if (!setting.when) return true;
    const other = all.find(s => s.key === setting.when!.key);
    return !!other && setting.when.is.includes(String(valueOf(values, other)));
}

/** What a node that can do several things is set to do: its first setting, if a choice. */
export function doing(info: NodeInfo, values: Values | undefined): string {
    const [first] = info.inputs;
    if (!first || typeof first.control === 'string' || !('Choice' in first.control)) return '';
    const value = valueOf(values, first);
    return first.control.Choice.options.find(o => o.value === value)?.label ?? '';
}

const same = (a: ParamValue, b: ParamValue) => JSON.stringify(a) === JSON.stringify(b);

/** Values with one changed. What equals the start is left out, as in saved files. */
export function withValue(values: Values | undefined, setting: Setting, value: ParamValue): Values {
    const next = { ...values };
    if (same(value, startValue(setting.control))) delete next[setting.key];
    else next[setting.key] = value;
    return next;
}

// Preserve positive u32 identities from imported projects. Allocate above
// the high-water mark first, then fill holes if it has already reached u32::MAX.
function* freeIds(items: { id: number }[]): Generator<number, undefined> {
    const last = items.reduce((most, item) => Math.max(most, item.id), 0);
    for (let id = last + 1; id <= 0xffff_ffff; id++) yield id;
    const taken = new Set(items.map(item => item.id));
    for (let id = 1; id <= last; id++) if (!taken.has(id)) yield id;
    return undefined;
}

/** The Material node ends every graph: there is always exactly one. */
export const isEnd = (catalog: MaterialCatalog, node: GraphNode) => nodeInfo(catalog, node.kind)?.group === 'Output';

export function addNode(graph: MaterialGraph, catalog: MaterialCatalog, kind: string, at: [number, number]): { graph: MaterialGraph; id: number } | null {
    const info = nodeInfo(catalog, kind);
    if (!info || info.group === 'Output' || (catalog.max_nodes !== null && graph.nodes.length >= catalog.max_nodes)) return null;
    const id = freeIds(graph.nodes).next().value;
    if (id === undefined) return null;
    return { graph: { ...graph, nodes: [...graph.nodes, { id, kind, at: round(at) }] }, id };
}

/** Nodes that are a whole surface by themselves, with which one can begin. */
export const surfaces = (catalog: MaterialCatalog): NodeInfo[] =>
    catalog.nodes.filter(n => n.outputs.some(o => o.socket === 'Surface') && n.inputs.every(s => s.socket !== 'Surface'));

/** A graph with one node that is a whole surface. It takes over the values given for settings that it has. */
export function surfaceGraph(catalog: MaterialCatalog, kind: string, given: Values): MaterialGraph | null {
    const info = surfaces(catalog).find(n => n.kind === kind);
    const end = catalog.nodes.find(n => n.group === 'Output');
    const input = end?.inputs.find(s => s.socket === 'Surface');
    if (!info || !end || !input) return null;
    const kept = info.inputs.filter(s => s.key in given);
    const values = kept.reduce((values: Values, s) => withValue(values, s, given[s.key]), {});
    return {
        nodes: [{ id: 1, kind: end.kind, at: [0, 0] }, { id: 2, kind, values, at: [-240, 0] }],
        links: [{ from: 2, output: info.outputs[0].key, to: 1, input: input.key }],
    };
}

export function setNodeValue(graph: MaterialGraph, id: number, setting: Setting, value: ParamValue): MaterialGraph {
    return { ...graph, nodes: graph.nodes.map(n => n.id === id ? { ...n, values: withValue(n.values, setting, value) } : n) };
}

const round = (at: [number, number]): [number, number] => [Math.round(at[0]), Math.round(at[1])];

export function moveNodes(graph: MaterialGraph, ids: ReadonlySet<number>, by: [number, number]): MaterialGraph {
    return { ...graph, nodes: graph.nodes.map(n => ids.has(n.id) ? { ...n, at: round([n.at[0] + by[0], n.at[1] + by[1]]) } : n) };
}

/** Whether `to` is needed, directly or not, to work out `from`. */
function leadsTo(graph: MaterialGraph, to: number, from: number): boolean {
    const open = [from];
    const seen = new Set<number>();
    while (open.length) {
        const id = open.pop()!;
        if (id === to) return true;
        if (seen.has(id)) continue;
        seen.add(id);
        for (const link of graph.links) if (link.to === id) open.push(link.from);
    }
    return false;
}

/** Why a link cannot be made, in words for the user, or null when it can. */
export function refusal(graph: MaterialGraph, catalog: MaterialCatalog, link: GraphLink): string | null {
    const [from, to] = [link.from, link.to].map(id => graph.nodes.find(n => n.id === id));
    const output = from && nodeInfo(catalog, from.kind)?.outputs.find(o => o.key === link.output);
    const input = to && nodeInfo(catalog, to.kind)?.inputs.find(s => s.key === link.input);
    if (!output || !input?.socket) return 'Nothing can be linked here.';
    const [gives, takes] = [output.socket, input.socket].map(socket => socket === 'Surface');
    if (gives && !takes) return 'A surface can only be linked to an input for a surface.';
    if (takes && !gives) return 'This input takes only a surface, from a node of the group Shading.';
    if (leadsTo(graph, link.to, link.from)) return 'This would lead in a circle.';
    return null;
}

/** An input takes one link; a new one replaces it. */
export function addLink(graph: MaterialGraph, catalog: MaterialCatalog, link: GraphLink): MaterialGraph | null {
    if (refusal(graph, catalog, link)) return null;
    const others = graph.links.filter(l => l.to !== link.to || l.input !== link.input);
    return { ...graph, links: [...others, link] };
}

export const sameLink = (a: GraphLink, b: GraphLink) => a.to === b.to && a.input === b.input && a.from === b.from && a.output === b.output;

export function removeLinks(graph: MaterialGraph, gone: GraphLink[]): MaterialGraph {
    return { ...graph, links: graph.links.filter(l => !gone.some(g => sameLink(g, l))) };
}

export function removeNodes(graph: MaterialGraph, catalog: MaterialCatalog, ids: ReadonlySet<number>): MaterialGraph {
    const gone = new Set(graph.nodes.filter(n => ids.has(n.id) && !isEnd(catalog, n)).map(n => n.id));
    return { nodes: graph.nodes.filter(n => !gone.has(n.id)), links: graph.links.filter(l => !gone.has(l.from) && !gone.has(l.to)) };
}

/** The chosen nodes with the links between them, for pasting. */
export function copyNodes(graph: MaterialGraph, catalog: MaterialCatalog, ids: ReadonlySet<number>): MaterialGraph {
    const nodes = graph.nodes.filter(n => ids.has(n.id) && !isEnd(catalog, n));
    const kept = new Set(nodes.map(n => n.id));
    return structuredClone({ nodes, links: graph.links.filter(l => kept.has(l.from) && kept.has(l.to)) });
}

export function pasteNodes(graph: MaterialGraph, catalog: MaterialCatalog, copied: MaterialGraph, by: [number, number]): { graph: MaterialGraph; ids: Set<number> } | null {
    if (!copied.nodes.length || (catalog.max_nodes !== null && graph.nodes.length + copied.nodes.length > catalog.max_nodes)) return null;
    const free = freeIds(graph.nodes);
    const renamed = new Map<number, number>();
    for (const node of copied.nodes) {
        const id = free.next().value;
        if (id === undefined || renamed.has(node.id)) return null;
        renamed.set(node.id, id);
    }
    const nodes = copied.nodes.map(n => ({ ...structuredClone(n), id: renamed.get(n.id)!, at: round([n.at[0] + by[0], n.at[1] + by[1]]) }));
    const links = copied.links.map(l => ({ ...l, from: renamed.get(l.from)!, to: renamed.get(l.to)! }));
    return { graph: { nodes: [...graph.nodes, ...nodes], links: [...graph.links, ...links] }, ids: new Set(nodes.map(n => n.id)) };
}

/** Bends of a link between two sockets, as control points. */
export function curve(from: [number, number], to: [number, number]): [number, number][] {
    const reach = Math.max(30, Math.min(160, Math.abs(to[0] - from[0]) * 0.5 + (to[0] < from[0] ? 60 : 0)));
    return [from, [from[0] + reach, from[1]], [to[0] - reach, to[1]], to];
}
export const curvePath = (from: [number, number], to: [number, number]): string => {
    const [a, b, c, d] = curve(from, to);
    return `M${a} C${b} ${c} ${d}`;
};

/** Whether a straight cut crosses a link. */
export function cuts(cut: [[number, number], [number, number]], from: [number, number], to: [number, number]): boolean {
    const [a, b, c, d] = curve(from, to);
    const at = (t: number, i: 0 | 1) => (1 - t) ** 3 * a[i] + 3 * (1 - t) ** 2 * t * b[i] + 3 * (1 - t) * t * t * c[i] + t ** 3 * d[i];
    const side = (p: number[], q: number[], r: number[]) => (q[0] - p[0]) * (r[1] - p[1]) - (q[1] - p[1]) * (r[0] - p[0]);
    let before = [at(0, 0), at(0, 1)];
    for (let step = 1; step <= 24; step++) {
        const next = [at(step / 24, 0), at(step / 24, 1)];
        if (side(cut[0], cut[1], before) * side(cut[0], cut[1], next) <= 0 && side(before, next, cut[0]) * side(before, next, cut[1]) < 0) return true;
        before = next;
    }
    return false;
}

// Mask stacks. The last mask of a stack is applied last and shown on top.

export function addMask(stack: MaskStack, catalog: MaterialCatalog, kind: string, graph?: MaterialGraph): { stack: MaskStack; id: number } | null {
    if (!maskInfo(catalog, kind) || (catalog.max_masks !== null && stack.length >= catalog.max_masks)) return null;
    const id = freeIds(stack).next().value;
    if (id === undefined) return null;
    return { stack: [...stack, { id, kind, ...(graph ? { graph } : {}) }], id };
}
export function changeMask(stack: MaskStack, id: number, change: Partial<MaskLayer>): MaskStack {
    return stack.map(m => m.id === id ? { ...m, ...change } : m);
}
export function moveMask(stack: MaskStack, id: number, to: number): MaskStack {
    const mask = stack.find(m => m.id === id);
    if (!mask) return stack;
    const next = stack.filter(m => m.id !== id);
    next.splice(Math.max(0, Math.min(next.length, to)), 0, mask);
    return next;
}
