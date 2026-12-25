// How painted height is shown and baked, in object, paint and sculpt mode.
import assert from 'node:assert/strict';
import { layer, objectLayers, openWorkspace, sculptSettings, target } from './workspace-fixture.mjs';

const { browser, page, errors, receive, last, reportPaint, reportSculpt, enter } = await openWorkspace();
const settings = { view: 'Relief', amount: 1, finer: true };
const info = { object: 'Bust', settings, painted: true, faces: [20000, 80000, 320000, 1280000], detailed: 2, shown_faces: null, busy: null };
const report = change => receive('PaintedHeightChanged', { object: change && { ...info, ...change } });
const section = page.getByRole('region', { name: 'Painted height', exact: true }).locator('visible=true');
const button = name => section.getByRole('button', { name, exact: true });
const command = () => last('PaintedHeight');
const shot = async name => { if (process.env.PENTIMENTO_UI_SHOTS) await page.screenshot({ path: `${process.env.PENTIMENTO_UI_SHOTS}/${name}.png` }); };
try {
    assert.equal(await command(), 'GetState');
    await report(null);
    assert.equal(await section.count(), 0);
    await report({ painted: false });
    assert.equal(await section.count(), 0, 'nothing is offered without painted height');
    await report({});
    await button('Real shape').click();
    assert.deepEqual(await command(), { Set: { ...settings, view: 'Displaced' } });
    assert.equal(await button('Shading').getAttribute('aria-pressed'), 'true', 'the accepted value shows until another is reported');
    const displaced = { ...settings, view: 'Displaced' };
    await report({ settings: displaced, shown_faces: 1280000 });
    await section.getByText('1,280,000 triangles').waitFor();
    const strength = section.getByRole('spinbutton', { name: 'Strength value' });
    await strength.fill('-0.5');
    await strength.press('Enter');
    assert.deepEqual(await command(), { Set: { ...displaced, amount: -0.5 } });
    await section.getByRole('checkbox', { name: 'More triangles on screen' }).click();
    assert.deepEqual(await command(), { Set: { ...displaced, finer: false } });

    // What the texture can fill is suggested, and any other detail can be chosen.
    await button('Bake into geometry').click();
    assert.deepEqual(await command(), { Bake: { splits: 2, keep_height: false } });
    await section.getByRole('button', { name: /^Detail/ }).click();
    await page.getByRole('option', { name: 'As it is: 20,000 triangles' }).click();
    await section.getByRole('checkbox', { name: 'Keep the painted height' }).click();
    await shot('painted-height');
    await button('Bake into geometry').click();
    assert.deepEqual(await command(), { Bake: { splits: 0, keep_height: true } });
    await report({ busy: 'Baking the painted height' });
    await section.getByRole('status').getByText('Baking the painted height').waitFor();
    assert.equal(await button('Bake into geometry').isDisabled(), true);
    // Height that was kept is hidden, and must not be baked twice by accident.
    await report({ settings: { ...settings, view: 'Hidden' } });
    assert.equal(await button('Bake into geometry').count(), 0);
    await button('Shading').click();
    assert.deepEqual(await command(), { Set: settings });
    // Very fine textures do not suggest more than most objects can use.
    await report({ object: 'Cube', faces: [12, 48, 3145728, 12582912], detailed: 3 });
    await button('Bake into geometry').click();
    assert.equal((await command()).Bake.splits, 1);

    await enter('Paint');
    await reportPaint(undefined, { target: target({ mode: 'DirectUv', target_name: 'Bust', uv_layers: objectLayers([layer(1, 'Paint', { is_active: true })]) }) });
    await report({});
    await button('Real shape').click();
    assert.equal((await command()).Set.view, 'Displaced');
    await shot('painted-height-paint');

    await enter('Sculpt');
    await reportSculpt();
    await receive('SculptMeshChanged', { mesh: { name: 'Bust', vertices: 10002, faces: 20000, quads: 0, masked: false, busy: null, levels: { shown: 1, total: 1, finest: 20000, can_add: true, can_rebuild_lower: true }, guides: null } });
    await report({});
    const shown = page.getByRole('checkbox', { name: 'Show painted height' });
    assert.equal(await shown.getAttribute('aria-checked'), 'true');
    await shown.click();
    assert.deepEqual(await last('SculptCommand'), { SetPaintedHeight: { visible: false } });
    await reportSculpt({ ...sculptSettings, painted_height: false });
    assert.equal(await shown.getAttribute('aria-checked'), 'false');
    await button('Bake into geometry').click();
    assert.equal((await command()).Bake.splits, 2);
    await shot('painted-height-sculpt');
    assert.deepEqual(errors, []);
    console.log('painted height: passed');
} finally {
    await browser.close();
}
