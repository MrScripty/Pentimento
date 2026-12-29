import test from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { addLink, addMask, addNode, applies, copyNodes, cuts, moveMask, moveNodes, nodeInfo, pasteNodes, refusal, removeNodes, setNodeValue, surfaceGraph, surfaces, valueOf, withValue, type MaterialCatalog, type MaterialGraph } from '../../ui/src/lib/material-graph.ts';

const { catalog, materials } = JSON.parse(readFileSync(new URL('./fixtures/material-catalog.json', import.meta.url), 'utf8')) as { catalog: MaterialCatalog; materials: [string, string, string, MaterialGraph][] };
const empty: MaterialGraph = { nodes: [{ id: 1, kind: 'Material', at: [0, 0] }], links: [] };
const setting = (kind: string, key: string) => nodeInfo(catalog, kind)!.inputs.find(s => s.key === key)!;
function grown(...kinds: string[]): MaterialGraph {
    return kinds.reduce((graph, kind) => addNode(graph, catalog, kind, [0, 0])!.graph, empty);
}

test('a new node gets a free number, and a second Material is refused', () => {
    const added = addNode(empty, catalog, 'Noise', [10.4, -3.6])!;
    assert.deepEqual(added.graph.nodes[1], { id: 2, kind: 'Noise', at: [10, -4] });
    assert.equal(empty.nodes.length, 1);
    assert.equal(addNode(empty, catalog, 'Material', [0, 0]), null);
    assert.equal(addNode(empty, catalog, 'Nonsense', [0, 0]), null);
    assert.equal(catalog.max_nodes, null);
    const imported = { nodes: [{...empty.nodes[0], id: 0xffff_ffff}], links: [] };
    const sparse = addNode(imported, catalog, 'Noise', [0, 0])!;
    assert.equal(sparse.id, 1);
    const copied = copyNodes(grown('Noise', 'Math'), catalog, new Set([2, 3]));
    assert.deepEqual(pasteNodes(sparse.graph, catalog, copied, [0, 0])?.ids, new Set([2, 3]));
    assert.equal(addNode(sparse.graph, {...catalog, max_nodes: 2}, 'Noise', [0, 0]), null);
});

test('links replace each other at an input and never lead in a circle', () => {
    let graph = grown('Noise', 'Math', 'Math');
    const [noise, first, second] = [2, 3, 4];
    graph = addLink(graph, catalog, { from: noise, output: 'value', to: first, input: 'a' })!;
    graph = addLink(graph, catalog, { from: first, output: 'value', to: second, input: 'a' })!;
    assert.match(refusal(graph, catalog, { from: second, output: 'value', to: first, input: 'b' })!, /circle/);
    assert.match(refusal(graph, catalog, { from: first, output: 'value', to: first, input: 'b' })!, /circle/);
    assert.ok(refusal(graph, catalog, { from: noise, output: 'value', to: first, input: 'operation' }));
    assert.ok(refusal(graph, catalog, { from: noise, output: 'value', to: 99, input: 'a' }));
    graph = addLink(graph, catalog, { from: noise, output: 'value', to: second, input: 'a' })!;
    assert.deepEqual(graph.links.filter(l => l.to === second), [{ from: noise, output: 'value', to: second, input: 'a' }]);
});

test('a surface joins only an input for a surface', () => {
    const graph = grown('Noise', 'SkinSurface', 'MixSurfaces');
    const [end, noise, skin, mix] = [1, 2, 3, 4];
    const link = (from: number, output: string, to: number, input: string) => refusal(graph, catalog, { from, output, to, input });
    assert.equal(link(skin, 'surface', end, 'surface'), null);
    assert.equal(link(skin, 'surface', mix, 'a'), null);
    assert.equal(link(noise, 'value', skin, 'amount'), null);
    assert.match(link(skin, 'surface', end, 'color')!, /only be linked to an input for a surface/);
    assert.match(link(skin, 'surface', mix, 'factor')!, /only be linked/);
    assert.match(link(noise, 'value', end, 'surface')!, /takes only a surface/);
});

test('an object begins with one surface that has its present looks', () => {
    assert.deepEqual(surfaces(catalog).map(n => n.kind), ['StandardSurface', 'SkinSurface', 'LeafSurface', 'GlassSurface', 'ClearCoatSurface', 'GlowSurface', 'VelvetSurface']);
    const start = valueOf(undefined, setting('SkinSurface', 'roughness'));
    const graph = surfaceGraph(catalog, 'SkinSurface', { color: [1, 0, 0], roughness: start, metallic: 1 })!;
    assert.deepEqual(graph.nodes[1].values, { color: [1, 0, 0] }, 'only what the node has and what differs');
    assert.equal(refusal(graph, catalog, graph.links[0]), null);
    assert.equal(surfaceGraph(catalog, 'MixSurfaces', {}), null);
});

test('only changed settings are kept, and conditions follow them', () => {
    const size = setting('Noise', 'size');
    const start = valueOf(undefined, size) as number;
    const graph = setNodeValue(grown('Noise'), 2, size, start + 1);
    assert.deepEqual(graph.nodes[1].values, { size: start + 1 });
    assert.deepEqual(setNodeValue(graph, 2, size, start).nodes[1].values, {});
    const material = nodeInfo(catalog, 'Material')!.inputs;
    const color = material.find(s => s.key === 'color')!;
    assert.equal(applies(color, material, undefined), true);
    assert.equal(applies(color, material, withValue(undefined, material.find(s => s.key === 'lay_color')!, false)), false);
});

test('deleting keeps the Material, and a copy brings its inner links along', () => {
    const rust = materials.find(m => m[0] === 'worn_paint')![3];
    const all = new Set(rust.nodes.map(n => n.id));
    const bare = removeNodes(rust, catalog, all);
    assert.deepEqual([bare.nodes.length, bare.nodes[0].kind, bare.links.length], [1, 'Material', 0]);
    const copied = copyNodes(rust, catalog, all);
    assert.equal(copied.nodes.length, rust.nodes.length - 1);
    const pasted = pasteNodes(rust, catalog, copied, [10, 10])!;
    assert.equal(new Set(pasted.graph.nodes.map(n => n.id)).size, pasted.graph.nodes.length);
    assert.equal(pasted.graph.links.length, rust.links.length + copied.links.length);
    assert.ok(pasted.graph.links.slice(rust.links.length).every(l => pasted.ids.has(l.from) && pasted.ids.has(l.to)));
});

test('moving, cutting and ordering', () => {
    assert.deepEqual(moveNodes(empty, new Set([1]), [2.6, 0]).nodes[0].at, [3, 0]);
    assert.equal(cuts([[50, -20], [50, 40]], [0, 0], [100, 20]), true);
    assert.equal(cuts([[50, 60], [50, 90]], [0, 0], [100, 20]), false);
    let { stack } = addMask([], catalog, 'Edges')!;
    stack = addMask(stack, catalog, 'Noise')!.stack;
    stack = addMask(stack, catalog, 'Facing')!.stack;
    assert.deepEqual(moveMask(stack, 1, 2).map(m => m.kind), ['Noise', 'Facing', 'Edges']);
    assert.deepEqual(moveMask(stack, 3, -5).map(m => m.kind), ['Facing', 'Edges', 'Noise']);
});
