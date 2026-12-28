// The rendered sculpting workspace and the commands it sends. What the tools do to
// a mesh is tested in Rust; nothing here imitates the renderer.
import assert from 'node:assert/strict';
import { catalog, openWorkspace, sculptSettings } from './workspace-fixture.mjs';
const { browser, page, errors, receive, last, reportSculpt, enter } = await openWorkspace();
try {
    const button = (name, scope = page) => scope.getByRole('button', { name, exact: true });
    const sent = () => last('SculptCommand');
    const type = async (label, value) => { const input = page.getByRole('spinbutton', { name: `${label} value`, exact: true }); await input.fill(String(value)); await input.press('Enter'); };
    const choose = async (menu, option) => { await page.getByRole('button', { name: new RegExp(`^${menu}: `) }).click(); await page.getByRole('option', { name: option, exact: true }).click(); };
    const history = (undo, redo, active = false) => receive('SculptHistoryChanged', { undo_strokes: undo, redo_strokes: redo, active, notice: null });
    const mesh = (change = {}) => receive('SculptMeshChanged', { mesh: { name: 'Bust', faces: 5012480, vertices: 2506242, masked: false, busy: null, levels: levels(1, 1), quads: 0, guides: { count: 0, drawing: false }, outcome: null, preview: null, ...change } });
    const levels = (current, total, next_faces = 20049920) => ({ current, total, next_faces, max_faces: 24000000 });

    await receive('SculptBrushStateChanged', { settings: null }); await enter('Sculpt');
    await page.getByText('This build has no sculpting engine.').waitFor();
    await reportSculpt(); await history(1, 0); await mesh();

    const frames = () => page.evaluate(() => window.commands.filter(
        m => m.type === 'CameraCommand' && m.data && 'Frame' in m.data).length);
    await page.keyboard.press('.');
    assert.equal(await frames(), 1);
    const radius = page.getByRole('spinbutton', {name: 'Radius value', exact: true});
    await radius.fill('0');
    await radius.pressSequentially('.8');
    await radius.press('Enter');
    assert.deepEqual(await sent(), { SetRadius: { radius: 0.8 } });
    assert.equal(await frames(), 1, 'typing a decimal must keep the camera still');
    const strip = page.getByRole('toolbar', { name: 'Sculpt tools', exact: true });
    assert.equal(await strip.getByRole('button').count(), 20);
    for (const { label, tool } of catalog.sculpt_tools) {
        await button(label, strip).click();
        assert.deepEqual(await sent(), { SetTool: { tool } });
    }
    for (const [label, value, expected] of [
        ['Radius', '1.25', { SetRadius: { radius: 1.25 } }], ['Strength', '42', { SetStrength: { strength: 0.42 } }],
        ['Smoothing', '-10', { SetAutoSmooth: { amount: 0 } }], ['Hardness', '25', { SetHardness: { hardness: 0.25 } }],
        ['Spacing', '30', { SetSpacing: { spacing: 0.3 } }], ['Steady', '60', { SetStabilizer: { amount: 0.6 } }],
        ['Triangle size', '3', { SetDetail: { detail: { Screen: { pixels: 3 } } } }],
    ]) { await type(label, value); assert.deepEqual(await sent(), expected); }
    await button('Carve').click(); assert.deepEqual(await sent(), { SetSubtract: { subtract: true } });
    await button('Mirror across the object’s Y axis').click(); assert.deepEqual(await sent(), { SetSymmetry: { axes: [false, true, false] } });
    await button('Sharp falloff').click(); assert.deepEqual(await sent(), { SetFalloff: { falloff: 'Sharp' } });
    await choose('Relief', 'Pores relief'); assert.deepEqual(await sent(), { SetAlpha: { alpha: 'Pores' } });
    await page.getByRole('checkbox', { name: 'Pen pressure changes size' }).click(); assert.deepEqual(await sent(), { SetPressure: { size: true, strength: true } });
    await button('Reset this tool').click(); assert.equal(await sent(), 'ResetTool');

    // Mesh, mask, filters and display.
    await page.getByText('5,012,480 faces').waitFor();
    await button('None').click(); assert.deepEqual(await sent(), { SetDetail: { detail: 'Fixed' } });
    const operation = async () => (await sent()).Operation.operation;
    await type('Faces', 200000); await button('Remesh').click(); assert.deepEqual(await operation(), { Remesh: { faces: 200000 } });
    await type('Keep', 25); await button('Reduce').click(); assert.deepEqual(await operation(), { Decimate: { ratio: 0.25, quads: false, deviation: null } });
    await choose('Side to copy', 'Copy Z− side over'); await button('Mirror').click(); assert.deepEqual(await operation(), { Symmetrize: { axis: 'Z', positive: false } });
    assert.equal(await button('Clear').isDisabled(), true, 'nothing is masked yet');
    await button('Mask all').click(); assert.equal(await operation(), 'FillMask');
    await mesh({ masked: true }); await button('Grow').click(); assert.equal(await operation(), 'GrowMask');
    await choose('Filter', 'Roughen'); await type('Amount', 10); await button('Apply').click(); assert.deepEqual(await operation(), { Filter: { filter: 'Noise', amount: 0.1 } });
    await choose('Shading', 'Red wax'); assert.deepEqual(await sent(), { SetShading: { shading: 'Wax' } });
    await page.getByRole('checkbox', { name: 'Show edges' }).click(); assert.deepEqual(await sent(), { SetWireframe: { visible: true } });

    // Four-sided faces and the guides for them.
    const flow = async () => (await sent()).Flow.command;
    await type('Quads', 4000); await type('Follow curvature', 80); await page.getByRole('checkbox', { name: 'Keep sharp edges' }).click();
    await button('Remesh to quads').click();
    assert.deepEqual(await flow(), { Remesh: { settings: { faces: 4000, deviation: null, curvature: 0.8, adapt: 0.5, largest: 8, sharp_edges: false, finer_at_edges: false, finer_in_mask: false, reach: 6 } } });
    assert.equal(await button('Remove all guides').count(), 0);
    await page.getByRole('checkbox', { name: 'Draw guides' }).click(); assert.deepEqual(await flow(), { SetDrawing: { enabled: true } });
    await mesh({ masked: true, faces: 8010, quads: 4001, guides: { count: 2, drawing: true } });
    await page.getByText('8,010 faces, 4,001 quads').waitFor(); await page.getByText('2 guides').waitFor();
    assert.equal(await page.getByRole('checkbox', { name: 'Draw guides' }).getAttribute('aria-checked'), 'true');
    await type('Guide reach', 9); await type('Smaller on bends', 30); await page.getByRole('checkbox', { name: 'Smaller on the mask' }).click(); await button('Remesh to quads').click();
    assert.deepEqual(await flow(), { Remesh: { settings: { faces: 4000, deviation: null, curvature: 0.8, adapt: 0.3, largest: 8, sharp_edges: false, finer_at_edges: false, finer_in_mask: true, reach: 9 } } });
    // A distance may decide instead. What was reached is told, and quads stay quads.
    await type('Flat faces up to', 12); await page.getByRole('checkbox', { name: 'Keep sharp edges' }).click(); await page.getByRole('checkbox', { name: 'Smaller at sharp edges' }).click();
    await button('Largest distance').click(); await type('Distance', 0.25);
    assert.equal(await page.getByRole('slider', { name: 'Smaller on bends' }).count(), 0);
    await button('Remesh to quads').click();
    assert.deepEqual(await flow(), { Remesh: { settings: { faces: 4000, deviation: 0.0025, curvature: 0.8, adapt: 0.3, largest: 12, sharp_edges: true, finer_at_edges: true, finer_in_mask: true, reach: 9 } } });
    await button('Reduce').click(); assert.deepEqual(await operation(), { Decimate: { ratio: 0.25, quads: true, deviation: null } });
    await button('Distance limit').click(); await type('Stay within', 1); await button('Triangles').click();
    await button('Reduce').click(); assert.deepEqual(await operation(), { Decimate: { ratio: 0.25, quads: false, deviation: 0.01 } });
    await mesh({ masked: true, guides: { count: 2, drawing: true }, outcome: '4,001 quads, at most 0.12% of the object\'s size from the original.' });
    await page.getByText('4,001 quads, at most 0.12%').waitFor();
    await button('Remove last guide').click(); assert.equal(await flow(), 'RemoveLast');
    await button('Remove all guides').click(); assert.equal(await flow(), 'ClearGuides');

    // A preview follows the settings of its own section and ends with one of two buttons.
    const preview = async () => (await sent()).Preview.command;
    const shown = (change = {}) => mesh({ quads: 4001, preview: { reduces: true, stage: 'Preparing', text: null, again: false, ...change } });
    const live = page.getByRole('checkbox', { name: 'Live preview' });
    await mesh({ quads: 4001 }); await live.first().click();
    assert.deepEqual(await preview(), { Show: { rebuild: { Reduce: { ratio: 0.25, quads: false, deviation: 0.01 } } } });
    await shown(); await page.getByText('Preparing the object…').waitFor();
    assert.equal(await button('Reduce').count(), 0); assert.equal(await button('Remesh to quads').count(), 1);
    await type('Stay within', 2); assert.deepEqual(await preview(), { Show: { rebuild: { Reduce: { ratio: 0.25, quads: false, deviation: 0.02 } } } });
    await shown({ stage: 'Ready', text: '900 faces, at most 2.0% of the object\'s size from the original.', again: true });
    await page.getByText('900 faces, at most 2.0%').waitFor(); await page.getByText('Made from the shape before the last rebuild').waitFor();
    const commands = () => page.evaluate(() => window.commands.filter(message => message.type === 'SculptCommand').length);
    const before = await commands();
    await type('Distance', 0.5); assert.equal(await commands(), before, 'the other section is not previewed');
    await button('Apply this result').click(); assert.equal(await preview(), 'Apply');
    await shown({ stage: 'Ready' }); await button('Back to the original').click(); assert.equal(await preview(), 'Cancel');
    await mesh({ quads: 4001 }); await live.nth(1).click(); assert.equal((await preview()).Show.rebuild.Flow.settings.deviation, 0.005);

    // Detail levels: only what applies is offered, and what cannot be done says why.
    const section = page.getByRole('region', { name: 'Levels', exact: true });
    assert.equal(await button('Lower level').count(), 0);
    await button('Add a level with 20,049,920 faces').click(); assert.deepEqual(await sent(), { Level: { change: 'Add' } });
    await mesh({ faces: 320000, levels: levels(3, 5) });
    await section.getByText('3 of 5').waitFor(); await section.getByText('320,000 faces').waitFor();
    await button('Lower level').click(); assert.deepEqual(await sent(), { Level: { change: { Show: { level: 2 } } } });
    await button('Higher level').click(); assert.deepEqual(await sent(), { Level: { change: { Show: { level: 4 } } } });
    await button('Add level 6 with 20,049,920 faces').click(); assert.deepEqual(await sent(), { Level: { change: 'Add' } });
    await button('Delete lower').click(); assert.deepEqual(await sent(), { Level: { change: 'DeleteLower' } });
    await button('Delete higher').click(); assert.deepEqual(await sent(), { Level: { change: 'DeleteHigher' } });
    assert.equal(await button('By view').isDisabled(), true, 'strokes add no triangles to levels');
    assert.equal(await page.getByRole('button', { name: /^Subdivide/ }).count(), 0);
    await page.getByText('Undo brings them back.').waitFor();
    await mesh({ levels: levels(5, 5, 80000000) });
    assert.equal(await button('Higher level').isDisabled(), true); assert.equal(await button('Delete higher').count(), 0);
    assert.equal(await button('Add level 6 with 80,000,000 faces').isDisabled(), true);
    await section.getByText('at most').waitFor();
    await mesh({ levels: levels(1, 5) });
    assert.equal(await button('Lower level').isDisabled(), true); assert.equal(await button('Delete lower').count(), 0);
    await receive('SculptHistoryChanged', { undo_strokes: 1, redo_strokes: 0, active: false, notice: 'The levels of this object were removed. Undo brings them back.' });
    await page.getByRole('status').filter({ hasText: 'were removed' }).waitFor();
    await history(1, 0); await mesh({ masked: true });

    // Tools that only move the surface have neither a direction nor smoothing.
    await reportSculpt({ ...sculptSettings, tool: 'Grab', autosmooth: 0 });
    assert.equal(await page.getByRole('group', { name: 'Direction' }).count(), 0);
    assert.equal(await page.getByRole('spinbutton', { name: 'Smoothing value' }).count(), 0);
    await reportSculpt({ ...sculptSettings, autosmooth: 0.17 });

    // The refused edit of a stale control rolls back; strokes and long work hold all of them.
    const smoothing = page.getByRole('spinbutton', { name: 'Smoothing value', exact: true });
    await smoothing.fill('80'); await smoothing.press('Enter'); await history(1, 0, true);
    assert.equal(await smoothing.inputValue(), '17'); assert.equal(await smoothing.isDisabled(), true);
    await history(1, 1); await mesh({ busy: 'Remeshing' });
    await page.getByRole('status').filter({ hasText: 'Remeshing' }).waitFor();
    assert.equal(await button('Remesh').isDisabled(), true); assert.equal(await button('Undo').isDisabled(), true);
    await mesh();
    await button('Undo').click(); assert.equal(await sent(), 'Undo');
    await button('Redo').click(); assert.equal(await sent(), 'Redo');
    assert.deepEqual(errors, []);
    console.log('Sculpting workspace passed.');
} finally { await browser.close(); }
