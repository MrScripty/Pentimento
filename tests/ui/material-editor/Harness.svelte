<script lang="ts">
    // Owns a graph and a stack of masks like the program does, for the browser test.
    import GraphEditor from '$lib/components/studio/graph/GraphEditor.svelte';
    import MaskList from '$lib/components/studio/graph/MaskList.svelte';
    import type { Change, MaskStack, MaterialCatalog, MaterialGraph } from '$lib/material-graph';
    import fixture from '../fixtures/material-catalog.json';
    const catalog = fixture.catalog as unknown as MaterialCatalog;
    const materials = fixture.materials as unknown as [string, string, string, MaterialGraph][];
    let graph = $state.raw<MaterialGraph>({ nodes: [{ id: 1, kind: 'Material', at: [0, 0] }], links: [] });
    let stack = $state.raw<MaskStack>([]);
    let subject = $state(0);
    let pictures = $state.raw<Record<number, string> | undefined>();
    let past: { graph: MaterialGraph; run?: string }[] = [];
    let ahead: MaterialGraph[] = [];
    const page = window as unknown as Record<string, unknown>;
    $effect(() => { page.graph = graph; page.stack = stack; });
    page.changes = [];
    page.edited = [];
    page.show = (key: string) => { graph = materials.find(m => m[0] === key)![3]; past = []; subject += 1; };
    page.showPictures = (next: Record<number, string>) => { pictures = next; };
    function change(next: MaterialGraph, { what, run }: Change) {
        (page.changes as string[]).push(what);
        if (!run || past.at(-1)?.run !== run) past.push({ graph, run });
        ahead = [];
        graph = next;
    }
    function undo() { const last = past.pop(); if (last) { ahead.push(graph); graph = last.graph; } }
    function redo() { const next = ahead.pop(); if (next) { past.push({ graph }); graph = next; } }
</script>
<div class="studio">
    <main><GraphEditor {catalog} {graph} {pictures} {subject} onchange={change} onundo={undo} onredo={redo} /></main>
    <section aria-label="Mask list"><MaskList {catalog} {stack} onchange={next => stack = next} onedit={id => (page.edited as number[]).push(id)} /></section>
</div>
<style>
    .studio { display: grid; grid-template-columns: 1fr 284px; height: 100vh; background: var(--panel); }
    main { min-width: 0; min-height: 0; }
    section { padding: 10px; overflow-y: auto; border-left: 1px solid var(--line); }
</style>
