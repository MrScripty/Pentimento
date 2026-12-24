// The rendered modeling workspace and the commands it sends. What the tools do to a
// mesh is tested in Rust; nothing here imitates the renderer.
import assert from 'node:assert/strict';
import { catalog, openWorkspace } from './workspace-fixture.mjs';
const { browser, page, errors, receive, last, enter } = await openWorkspace();
try {
    const button = (name, scope = page) => scope.getByRole('button', { name, exact: true });
    const model = () => last('Modeling');
    const pick = () => last('MeshEditCommand');
    const type = async (label, value) => { const input = page.getByRole('spinbutton', { name: `${label} value`, exact: true }); await input.fill(String(value)); await input.press('Enter'); };
    const mode = (tool = 'Select', selection_mode = 'Vertex', active = true) => receive('MeshEditModeChanged', { active, selection_mode, tool });
    const selected = (vertex_count, edge_count, face_count) => receive('MeshEditSelectionChanged', { vertex_count, edge_count, face_count });
    const state = (change = {}) => receive('ModelingStateChanged', { totals: [8, 12, 6], can_undo: false, can_redo: false, see_through: false, soft_radius: 0, running: null, last: null, menu: null, ...change });

    await enter('MeshEdit'); await page.getByText('Waiting for the renderer.').waitFor();
    await mode(); await selected(0, 0, 0); await state();

    const strip = page.getByRole('toolbar', { name: 'Modeling tools', exact: true });
    assert.equal(await strip.getByRole('button').count(), 9);
    for (const { label, tool } of catalog.model_tools) {
        await button(label, strip).click();
        assert.deepEqual(await pick(), { SetTool: tool });
    }

    // Without a selection only selecting is possible.
    const dock = page.getByRole('complementary', { name: 'Modeling controls' });
    for (const name of ['None', 'Grow', 'Subdivide', 'Fill', 'Delete faces', 'Smooth shading', 'At center'])
        assert.equal(await button(name, dock).isDisabled(), true, name);
    await dock.getByText('0 of 12').waitFor();
    await button('All', dock).click(); assert.equal(await pick(), 'SelectAll');
    await button('Invert', dock).click(); assert.equal(await pick(), 'InvertSelection');
    await button('Faces').click(); assert.deepEqual(await pick(), { SetSelectionMode: 'Face' });
    await page.getByRole('checkbox', { name: 'See through' }).click(); assert.deepEqual(await model(), { SetSeeThrough: true });
    await type('Soft radius', 0.5); assert.deepEqual(await model(), { SetSoftRadius: 0.5 });

    await mode('Extrude', 'Face'); await selected(4, 4, 1);
    for (const [name, expected] of [
        ['Grow', 'SelectMore'], ['Shrink', 'SelectLess'], ['Linked', 'SelectLinked'], ['Loop', 'SelectLoop'],
        ['Subdivide', { Run: { Subdivide: { cuts: 1 } } }], ['Fill', { Act: 'Fill' }], ['Connect', { Act: 'Connect' }],
        ['Bridge', { Run: { Bridge: { segments: 1, twist: 0 } } }], ['At last', { Act: 'MergeAtLast' }],
        ['By distance', { Run: { MergeByDistance: { distance: 0.01 } } }], ['Delete faces', { Act: 'DeleteFaces' }],
        ['Dissolve edges', { Act: 'DissolveEdges' }], ['Smooth shading', { Act: 'ShadeSmooth' }], ['Turn faces over', { Act: 'FlipNormals' }],
    ]) { await button(name, dock).click(); assert.deepEqual(await model(), expected); }

    // The numbers of the last operation, whole operation in each message.
    await state({ can_undo: true, last: { Extrude: { distance: 0.5, along: 'Together' } } });
    await type('Distance', 0.75); assert.deepEqual(await model(), { Adjust: { Extrude: { distance: 0.75, along: 'Together' } } });
    await page.getByRole('button', { name: /^Direction: / }).click(); await page.getByRole('option', { name: 'Each face alone', exact: true }).click();
    assert.deepEqual(await model(), { Adjust: { Extrude: { distance: 0.5, along: 'Each' } } });
    await state({ can_undo: true, last: { Move: { offset: [0, 1, 0], soft: 0 } } });
    await type('Z', 2); assert.deepEqual(await model(), { Adjust: { Move: { offset: [0, 1, 2], soft: 0 } } });
    await state({ can_undo: true, last: { Inset: { width: 0.1, depth: 0, each: false } } });
    await page.getByRole('checkbox', { name: 'Each face alone' }).click(); assert.deepEqual(await model(), { Adjust: { Inset: { width: 0.1, depth: 0, each: true } } });

    // A menu that a key opened leaves the keyboard to the renderer.
    await page.mouse.move(600, 400); await state({ menu: 'Delete' });
    const menu = page.getByRole('menu', { name: 'Delete', exact: true }); await menu.waitFor();
    assert.equal(await menu.evaluate(node => node.contains(document.activeElement)), false);
    const box = await menu.boundingBox();
    assert.ok(Math.abs(box.x - 600) < 60 && Math.abs(box.y - 400) < 60, `the menu opens at the pointer: ${JSON.stringify(box)}`);
    await menu.getByRole('menuitem', { name: 'Dissolve faces' }).click(); assert.deepEqual(await model(), { Act: 'DissolveFaces' });
    await state({ menu: 'Merge' }); await page.getByRole('menuitem', { name: 'Cancel' }).click(); assert.deepEqual(await model(), { SetMenu: null });
    await state(); assert.equal(await page.getByRole('menu').count(), 0);

    // Running tools say what they do.
    await state({ running: 'Move 2.5 along Z', can_undo: true, can_redo: true });
    await page.getByRole('status').filter({ hasText: 'Move 2.5 along Z' }).waitFor();
    const options = page.getByRole('toolbar', { name: 'Tool options', exact: true });
    await button('Undo', options).click(); assert.equal(await model(), 'Undo');
    await button('Redo', options).click(); assert.equal(await model(), 'Redo');

    await mode('Select', 'Face', false); await enter('None');
    assert.equal(await strip.count(), 0);
    assert.deepEqual(errors, []);
    console.log('Modeling workspace passed.');
} finally { await browser.close(); }
