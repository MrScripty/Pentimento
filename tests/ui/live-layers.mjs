// Layers that fill themselves in the rendered workspace: the commands they send, and
// how the interface keeps up with reports. What they look like is tested in Rust.
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { mkdir } from 'node:fs/promises';
import { layer, objectLayers, openWorkspace, paintSettings, target } from './workspace-fixture.mjs';
const { catalog, materials } = JSON.parse(readFileSync(new URL('./fixtures/material-catalog.json', import.meta.url), 'utf8'));
const { browser, page, errors, receive, reportPaint, enter } = await openWorkspace();
const dot = 'data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8Dwn4EIAACBoQMBZ4VbXgAAAABJRU5ErkJggg==';
try {
    const button = (name, scope = page) => scope.getByRole('button', { name, exact: true });
    const live = () => page.evaluate(() => window.commands.flatMap(m => m.type === 'PaintCommand' && m.data.UvLayers?.command?.Live ? [m.data.UvLayers.command.Live.command] : []).at(-1));
    const wait = () => page.waitForTimeout(40);
    const layers = (...all) => reportPaint(paintSettings, { target: target({ mode: 'DirectUv', target_name: 'Sphere', uv_layers: objectLayers(all) }) });
    const report = (change = {}) => receive('LiveLayerChanged', { layer: { mesh_id: 12, layer_id: 2, graph: null, masks: [], edit: 0, working: false, ...change } });

    await enter('Paint');
    await receive('SavedBrushPresetsChanged', { paint: [], sculpt: [], selected_paint: null, selected_sculpt: null, active: false, available: true, notice: null });
    await receive('MaterialCatalog', { catalog, materials: materials.map(([key, label, hint]) => ({ key, label, hint })) });
    await layers(layer(1, 'Layer 1', { is_active: true }));

    // The gallery asks for its pictures and adds a layer.
    await button('New material layer').click();
    assert.equal(await live(), 'ShowMaterials');
    const gallery = page.getByRole('dialog', { name: 'New material layer' });
    assert.equal(await gallery.getByRole('listitem').count(), materials.length);
    assert.equal(await gallery.locator('img').count(), 0);
    await receive('MaterialPictures', { pictures: materials.map(([key]) => ({ key, image: dot })) });
    await gallery.locator('img').first().waitFor();
    assert.equal(await gallery.locator('img').count(), materials.length);
    if (process.env.SCREENSHOT_DIR) { await mkdir(process.env.SCREENSHOT_DIR, { recursive: true }); await page.screenshot({ path: `${process.env.SCREENSHOT_DIR}/gallery.png` }); }
    await button('Wood', gallery).click();
    assert.deepEqual(await live(), { CreateMaterial: { material: 'wood' } });
    await gallery.waitFor({ state: 'detached' });

    // The new layer unfolds what fills it.
    const graph = materials.find(([key]) => key === 'wood')[3];
    const wood = change => layer(2, 'Wood', { is_active: true, live: { filled: true, masks: 0 }, ...change });
    await layers(wood(), layer(1, 'Layer 1'));
    await report({ graph, working: true });
    const panel = page.getByRole('region', { name: 'Layer material' });
    await button('Edit material', panel).waitFor();
    assert.equal(await button('Bake to paint', panel).isDisabled(), true, 'only what is finished can be baked');
    await report({ graph });
    await button('Paint where it shows', panel).click();
    assert.deepEqual(await page.evaluate(() => window.commands.at(-1).data), { UvLayers: { command: { AddMask: { layer_id: 2 } } } });

    // The graph opens below the object, and shows the pictures meant for it alone.
    await button('Edit material', panel).click();
    assert.deepEqual(await live(), { ShowGraph: { layer_id: 2, mask: null } });
    const pane = page.getByRole('region', { name: 'Material of Wood' });
    await pane.waitFor();
    const first = graph.nodes[0].id;
    await receive('NodePictures', { layer_id: 3, mask: null, pictures: [{ node: first, image: dot }] });
    await receive('NodePictures', { layer_id: 2, mask: 7, pictures: [{ node: first, image: dot }] });
    await wait();
    assert.equal(await pane.locator('img').count(), 0);
    await receive('NodePictures', { layer_id: 2, mask: null, pictures: graph.nodes.map(n => ({ node: n.id, image: dot })) });
    await pane.locator('img').first().waitFor();
    const covered = await page.evaluate(() => {
        const [pane, dock] = ['graph', 'dock'].map(id => document.querySelector(`[data-ui-region="${id}"]`).getBoundingClientRect());
        return pane.right > dock.left + 1;
    });
    assert.equal(covered, false, 'the dock stays usable');
    const before = (await pane.boundingBox()).height;
    await page.getByRole('separator', { name: 'Height of the graph' }).focus();
    await page.keyboard.press('ArrowUp');
    assert.equal((await pane.boundingBox()).height, before + 24);
    if (process.env.SCREENSHOT_DIR) await page.screenshot({ path: `${process.env.SCREENSHOT_DIR}/live-layer.png` });

    // An edit shows at once. A report from before it is not taken for an answer.
    const addMask = async name => { await button('Add mask: Actions', panel).or(panel.getByRole('button', { name: /^Add mask/ })).first().click(); await page.getByRole('menuitem', { name, exact: true }).click(); };
    const masks = panel.getByRole('list', { name: 'Masks' });
    const [one, two] = catalog.masks.filter(m => m.kind !== 'Graph').map(m => m.label);
    await addMask(one);
    const sent = (await live()).SetMasks;
    assert.deepEqual([sent.layer_id, sent.masks.length, sent.run], [2, 1, 0]);
    assert.ok(sent.edit > 0);
    await report({ graph });
    await wait();
    assert.equal(await masks.getByRole('listitem').count(), 1);
    await report({ graph, masks: sent.masks, edit: sent.edit });
    await addMask(two);
    const refused = (await live()).SetMasks;
    assert.equal(refused.masks.length, 2);
    await report({ graph, masks: sent.masks, edit: refused.edit });
    await wait();
    assert.equal(await masks.getByRole('listitem').count(), 1, 'the answer to the edit is the last word');

    // Steps of one drag share a number, the next drag has another.
    await masks.getByRole('button', { name: new RegExp(`^${one}`) }).click();
    const strength = panel.getByRole('slider').last();
    const runs = [];
    await strength.focus();
    for (const pause of [0, 0, 1000]) {
        await page.waitForTimeout(pause);
        await page.keyboard.press('ArrowLeft');
        runs.push((await live()).SetMasks.run);
    }
    assert.ok(runs[0] > 0 && runs[0] === runs[1] && runs[1] !== runs[2], `${runs}`);
    const last = (await live()).SetMasks;
    await report({ graph, masks: last.masks, edit: last.edit });
    await button('Bake to paint', panel).click();
    assert.deepEqual(await live(), { Bake: { layer_id: 2 } });

    // Another active layer closes the graph. A layer without anything live can get masks.
    await layers(wood({ is_active: false }), layer(1, 'Layer 1', { is_active: true }));
    await receive('LiveLayerChanged', { layer: null });
    await pane.waitFor({ state: 'detached' });
    assert.deepEqual(await live(), { ShowGraph: { layer_id: null, mask: null } });
    const plain = page.getByRole('region', { name: 'Automatic masks' });
    await button('Automatic masks', plain).click();
    await plain.getByRole('button', { name: /^Add mask/ }).click();
    await page.getByRole('menuitem', { name: catalog.masks.find(m => m.kind === 'Graph').label, exact: true }).click();
    assert.deepEqual(await live(), { ShowGraph: { layer_id: 1, mask: 1 } });
    await page.getByRole('region', { name: 'Mask of Layer 1' }).waitFor();
    await button('Close the graph').click();
    assert.deepEqual(await live(), { ShowGraph: { layer_id: null, mask: null } });
    assert.deepEqual(errors, []);
    console.log('live layers ok');
} finally { await browser.close(); }
