/** Where everything on a node lies, in the units of the canvas. Links are drawn from
 *  this, so they never wait for the page to be measured. */
import { applies, doing, nodeInfo, type GraphLink, type GraphNode, type MaterialCatalog, type MaterialGraph, type OutputSocket, type Setting } from '$lib/material-graph';

export const NODE_WIDTH = 156;
export const HEAD = 26;
export const ROW = 20;
export const PICTURE = 76;
const FOOT = 6;

export interface Box { left: number; top: number; right: number; bottom: number }
export interface NodeShape { node: GraphNode; label: string; doing: string; hint: string; end: boolean; inputs: Setting[]; outputs: OutputSocket[]; picture: boolean; height: number }

export function shapeOf(graph: MaterialGraph, catalog: MaterialCatalog, node: GraphNode, pictures: boolean): NodeShape | null {
    const info = nodeInfo(catalog, node.kind);
    if (!info) return null;
    // A linked input stays in view even while another setting switches it off.
    const inputs = info.inputs.filter(s => s.socket && (applies(s, info.inputs, node.values) || graph.links.some(l => l.to === node.id && l.input === s.key)));
    const rows = inputs.length + info.outputs.length;
    return { node, label: info.label, doing: doing(info, node.values), hint: info.hint, end: info.group === 'Output', inputs, outputs: info.outputs, picture: pictures, height: HEAD + (pictures ? PICTURE : 0) + rows * ROW + FOOT };
}

export const boxOf = ({ node, height }: NodeShape): Box => ({ left: node.at[0], top: node.at[1], right: node.at[0] + NODE_WIDTH, bottom: node.at[1] + height });

export function socketAt(shape: NodeShape, side: 'in' | 'out', key: string): [number, number] {
    const list: { key: string }[] = side === 'out' ? shape.outputs : shape.inputs;
    const row = Math.max(0, list.findIndex(s => s.key === key)) + (side === 'in' ? shape.outputs.length : 0);
    const top = HEAD + (shape.picture ? PICTURE : 0) + (row + .5) * ROW;
    return [shape.node.at[0] + (side === 'out' ? NODE_WIDTH : 0), shape.node.at[1] + top];
}

export function endsOf(link: GraphLink, shapes: Map<number, NodeShape>): [[number, number], [number, number]] | null {
    const [from, to] = [shapes.get(link.from), shapes.get(link.to)];
    return from && to ? [socketAt(from, 'out', link.output), socketAt(to, 'in', link.input)] : null;
}

export function around(boxes: Box[]): Box | null {
    if (!boxes.length) return null;
    return {
        left: Math.min(...boxes.map(b => b.left)), top: Math.min(...boxes.map(b => b.top)),
        right: Math.max(...boxes.map(b => b.right)), bottom: Math.max(...boxes.map(b => b.bottom)),
    };
}
export const touches = (a: Box, b: Box) => a.left < b.right && a.right > b.left && a.top < b.bottom && a.bottom > b.top;

export interface View { x: number; y: number; zoom: number }
export const MIN_ZOOM = .15;
export const MAX_ZOOM = 2;

/** Zoom while the point under the pointer stays where it is. */
export function zoomAt(view: View, by: number, at: [number, number]): View {
    const zoom = Math.max(MIN_ZOOM, Math.min(MAX_ZOOM, view.zoom * by));
    const scale = zoom / view.zoom;
    return { zoom, x: at[0] - (at[0] - view.x) * scale, y: at[1] - (at[1] - view.y) * scale };
}

export function framed(box: Box | null, width: number, height: number): View {
    if (!box || width <= 0 || height <= 0) return { x: width / 2, y: height / 2, zoom: 1 };
    const margin = 40;
    const fit = Math.min((width - margin * 2) / (box.right - box.left), (height - margin * 2) / (box.bottom - box.top));
    const zoom = Math.max(MIN_ZOOM, Math.min(1, fit));
    return { zoom, x: width / 2 - (box.left + box.right) / 2 * zoom, y: height / 2 - (box.top + box.bottom) / 2 * zoom };
}

export const socketColor = { Value: '#b4b4b4', Color: '#d9b44a', Vector: '#7f9fd6', Surface: '#6cc08b' } as const;
