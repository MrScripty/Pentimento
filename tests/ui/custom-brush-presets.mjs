// Saved brushes in the rendered shelf. Storing them and what they restore are tested
// in Rust.
import assert from 'node:assert/strict';
import { openWorkspace, paintSettings, sculptSettings } from './workspace-fixture.mjs';
const { browser, page, errors, receive, last, reportPaint, reportSculpt, enter } = await openWorkspace();
try {
    const button = (name, scope = page) => scope.getByRole('button', { name, exact: true });
    let catalog = { paint: [], sculpt: [], selected_paint: null, selected_sculpt: null, active: false, available: true, notice: null };
    const report = change => receive('SavedBrushPresetsChanged', catalog = { ...catalog, ...change });
    const yours = page.getByRole('group', { name: 'Your brushes', exact: true });
    const save = async name => { await button('Save this brush').click(); await page.getByLabel('Brush name', { exact: true }).fill(name); await page.keyboard.press('Enter'); };

    await report(); await reportPaint(); await enter('Paint');
    await receive('BrushPreviews', { width: 2, height: 1, built_in: [{ id: 0, coverage: '00ff' }], saved: [{ id: 1, coverage: 'ff00' }] });
    await button('Save this brush').click();
    assert.equal(await button('Save').isDisabled(), true, 'a brush needs a name');
    await button('Cancel').click();
    await save(' My paint '); assert.deepEqual(await last('PaintCommand'), { SaveBrushPreset: { name: 'My paint' } });

    // The sample strokes are the pixels the engine sent.
    await report({ paint: [{ id: 1, name: 'My paint' }, { id: 2, name: 'Same settings' }], selected_paint: 1 });
    const alpha = await yours.locator('canvas').first().evaluate(canvas => [...canvas.getContext('2d').getImageData(0, 0, 2, 1).data].filter((_, i) => i % 4 === 3));
    assert.deepEqual(alpha, [255, 0]);

    // The renderer decides which brush is current.
    await button('Same settings', yours).click();
    assert.deepEqual(await last('PaintCommand'), { SelectSavedBrushPreset: { preset_id: 2 } });
    assert.equal(await button('My paint', yours).getAttribute('aria-pressed'), 'true');
    await report({ selected_paint: 2 });
    assert.equal(await button('Same settings', yours).getAttribute('aria-pressed'), 'true');
    const builtIn = page.getByRole('group', { name: 'Brushes', exact: true });
    await report({ selected_paint: null }); await reportPaint({ ...paintSettings, customized: false, preset_id: 4 });
    assert.equal(await button('Ink', builtIn).getAttribute('aria-pressed'), 'true');
    await report({ active: true });
    for (const control of [button('Ink', builtIn), button('My paint', yours), button('Save this brush')]) assert.equal(await control.isDisabled(), true);

    // Sculpt brushes are a list of their own.
    await report({ active: false }); await reportSculpt(sculptSettings); await enter('Sculpt');
    assert.equal(await yours.count(), 0);
    await save('Gentle crease'); assert.deepEqual(await last('SculptCommand'), { SaveBrushPreset: { name: 'Gentle crease' } });
    await report({ sculpt: [{ id: 1, name: 'Gentle crease' }] }); await button('Gentle crease', yours).click();
    assert.deepEqual(await last('SculptCommand'), { SelectSavedBrushPreset: { preset_id: 1 } });
    await report({ available: false, notice: 'Saved brushes changed outside this editor. Restart to load them.' });
    await page.getByRole('status').filter({ hasText: 'changed outside' }).waitFor();
    assert.equal(await button('Save this brush').isDisabled(), true);
    assert.deepEqual(errors, []);
    console.log('Saved brushes passed.');
} finally { await browser.close(); }
