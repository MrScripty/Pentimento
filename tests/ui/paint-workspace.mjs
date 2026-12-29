// The rendered painting workspace and the commands it sends. What the commands do
// to pixels is tested in Rust; nothing here imitates the renderer.
import assert from 'node:assert/strict';
import { catalog, dynamics, layer, objectLayers, openWorkspace, paintSettings, presets, target, tools } from './workspace-fixture.mjs';
const { browser, page, errors, receive, last, reportPaint, enter } = await openWorkspace();
try {
    const button = (name, scope = page) => scope.getByRole('button', { name, exact: true });
    const sent = () => last('PaintCommand');
    const type = async (label, value) => { const input = page.getByRole('spinbutton', { name: `${label} value`, exact: true }); await input.fill(String(value)); await input.press('Enter'); };
    const choose = async (menu, option) => { await page.getByRole('button', { name: new RegExp(`^${menu}: `) }).click(); await page.getByRole('option', { name: option, exact: true }).click(); };
    const act = async (menu, item) => { await button(menu).click(); await page.getByRole('menuitem', { name: item }).click(); };
    const withTool = (tool, change = {}) => reportPaint({ ...paintSettings, tools: { ...tools, tool, ...change } });
    const operation = async () => (await sent()).Operation.operation;

    await enter('Paint');
    await page.getByText('Waiting for the renderer.').waitFor();
    await receive('SavedBrushPresetsChanged', { paint: [], sculpt: [], selected_paint: null, selected_sculpt: null, active: false, available: true, notice: null });
    await reportPaint();

    // Every tool of the catalog is on the strip and can be chosen.
    const strip = page.getByRole('toolbar', { name: 'Paint tools', exact: true });
    for (const { label, tool } of catalog.paint_tools) {
        await button(label, strip).click();
        assert.deepEqual(await sent(), { SelectTool: { tool } });
    }
    assert.equal(await button('Brush', strip).getAttribute('aria-pressed'), 'true', 'the renderer decides what is chosen');
    await button('Brush', strip).focus(); await page.keyboard.press('ArrowDown');
    assert.equal(await page.evaluate(() => document.activeElement.getAttribute('aria-label')), 'Eraser');

    // Numbers, keys and the bar of a slider all send the same command.
    for (const [label, value, expected] of [
        ['Size', '17.5', { SetBrushSize: { size: 17.5 } }], ['Opacity', '37', { SetBrushOpacity: { opacity: 0.37 } }],
        ['Opacity', '900', { SetBrushOpacity: { opacity: 1 } }], ['Flow', '20', { SetDynamics: { dynamics: { ...dynamics, flow: 0.2 } } }],
        ['Steady', '40', { SetStabilizer: { amount: 0.4 } }],
    ]) { await type(label, value); assert.deepEqual(await sent(), expected); }
    const size = page.getByRole('slider', { name: 'Size', exact: true });
    const bar = await size.boundingBox();
    await page.mouse.click(bar.x + bar.width * 0.4, bar.y + bar.height / 2);
    assert.ok((await sent()).SetBrushSize.size > 40 && (await sent()).SetBrushSize.size < 65, 'much of the bar goes to small brushes');
    await page.mouse.move(bar.x + 10, bar.y + 10); await page.mouse.down(); await page.mouse.move(bar.x + bar.width - 1, bar.y + 10, { steps: 4 }); await page.mouse.up();
    assert.ok((await sent()).SetBrushSize.size > 480, 'dragging works across the number too');
    await page.mouse.click(bar.x + bar.width - 25, bar.y + 10);
    assert.equal(await page.evaluate(() => document.activeElement.getAttribute('aria-label')), 'Size value');
    await size.focus(); await page.keyboard.press('ArrowRight');
    assert.ok((await sent()).SetBrushSize.size > 1);
    await choose('Brush blending', 'Color dodge');
    assert.deepEqual(await sent(), { SetBrushBlend: { mode: 'ColorDodge' } });
    await button('Mirror left and right').click();
    assert.deepEqual(await sent(), { SetSymmetry: { axes: [true, false, false] } });

    // A refused value leaves the control when the renderer reports again.
    await type('Opacity', '12'); await reportPaint();
    assert.equal(await page.getByRole('spinbutton', { name: 'Opacity value', exact: true }).inputValue(), '100');

    // Color: field, hue, hex, swatches and swapping.
    const hex = page.getByLabel('Hex color', { exact: true });
    await hex.fill('#4080c0'); await hex.press('Enter');
    assert.ok(Math.abs((await sent()).SetBrushColor.color[0] - 0.05126946) < 1e-6);
    await hex.fill('nonsense'); await hex.press('Enter');
    assert.equal(await hex.inputValue(), '#808080', 'back to the accepted color');
    const field = await page.getByRole('slider', { name: 'Saturation and brightness' }).boundingBox();
    await page.mouse.click(field.x + field.width - 1, field.y + 1);
    const vivid = (await sent()).SetBrushColor.color;
    assert.ok(Math.max(...vivid.slice(0, 3)) > 0.97 && Math.min(...vivid.slice(0, 3)) < 0.03);
    await button('Use #d9a441').click();
    const picked = (await sent()).SetBrushColor.color;
    await reportPaint({ ...paintSettings, color: picked });
    assert.equal(await hex.inputValue(), '#d9a441', 'the swatch and hex follow a matching receipt');
    await hex.fill('#4080c0'); await hex.press('Enter');
    await reportPaint({ ...paintSettings, color: (await sent()).SetBrushColor.color });
    assert.equal(await hex.inputValue(), '#4080c0');
    await reportPaint();
    assert.equal(await hex.inputValue(), '#808080');
    await button('Swap colors').click(); assert.equal(await sent(), 'SwapColors');

    // Brushes, their settings and saving.
    const shelf = page.getByRole('group', { name: 'Brushes', exact: true });
    assert.equal(await shelf.getByRole('button').count(), presets.length);
    await button('Charcoal', shelf).click();
    assert.deepEqual(await sent(), { SelectBrushPreset: { preset_id: 9 } });
    await button('Brush settings').click();
    await choose('Tip', 'Bristle tip');
    assert.deepEqual(await sent(), { SetDynamics: { dynamics: { ...dynamics, tip: 'Bristle' } } });
    for (const [label, value, change] of [['Scatter', 150, { scatter: 1.5 }], ['Angle', -45, { angle: -45 }], ['Color jitter', 10, { color_jitter: 0.1 }], ['Grain', 60, { grain: 0.6 }]]) {
        await type(label, value); assert.deepEqual(await sent(), { SetDynamics: { dynamics: { ...dynamics, ...change } } });
    }
    await page.getByRole('checkbox', { name: 'Turn with the stroke' }).click();
    assert.equal((await sent()).SetDynamics.dynamics.follow_path, true);
    assert.equal(await page.getByRole('checkbox', { name: 'Turn with the stroke' }).getAttribute('aria-checked'), 'false');
    await button('Brush settings').click();

    // Each tool shows the options it has.
    await withTool('Fill');
    await page.getByRole('button', { name: /^Fill area: / }).click();
    assert.equal(await page.getByRole('option').count(), 2, 'a canvas has no sides, parts or islands');
    await page.getByRole('option', { name: 'Everything' }).click();
    assert.deepEqual(await sent(), { SetFill: { fill: { ...tools.fill, area: 'Everything' } } });
    assert.equal(await page.getByRole('slider', { name: 'Size', exact: true }).count(), 0);
    await withTool('Gradient'); await button('Round').click();
    assert.equal((await sent()).SetFill.fill.radial, true);
    await withTool('Picker'); await button('Active layer').click();
    assert.deepEqual(await sent(), { SetColorSampleSource: { source: 'ActiveLayer' } });
    await withTool('Clone'); await page.getByText('Ctrl-click where to copy from.').waitFor();
    await reportPaint();

    // Whole-layer work.
    await act('Fill layer', 'With the color'); assert.equal(await operation(), 'FillLayer');
    await act('Adjust', 'Invert'); assert.deepEqual(await operation(), { Filter: { filter: 'Invert' } });
    await act('Adjust', 'Levels...'); await type('White point', 80); await button('Apply').click();
    assert.deepEqual(await operation(), { Filter: { filter: { Levels: { black: 0, white: 0.8, gamma: 1 } } } });
    await act('Texture', 'Export images...');
    assert.equal(await button('Export').isDisabled(), true);
    await page.getByLabel('Folder', { exact: true }).fill('/tmp/pictures'); await button('Export').click();
    assert.deepEqual(await sent(), { ExportImages: { folder: '/tmp/pictures' } });
    await button('File').click(); await page.getByRole('menuitem', { name: 'Export images...' }).click();
    await page.getByRole('dialog', { name: 'Export images' }).waitFor(); await button('Close').click();

    // Projection from a canvas.
    await button('Project onto objects').click(); assert.equal(await sent(), 'ProjectToScene');
    await page.getByRole('checkbox', { name: 'Project while painting' }).click();
    assert.deepEqual(await sent(), { SetLiveProjection: { enabled: true } });
    await page.getByRole('checkbox', { name: 'Show canvas' }).click();
    assert.deepEqual(await sent(), { SetSourceVisible: { visible: false } });
    await receive('LayerStateChanged', { layers: [layer(1, 'Sketch', { is_active: true }), layer(2, 'Ink')] });
    await button('New layer').click(); assert.deepEqual(await sent(), { AddLayer: { name: '' } });

    // Layers of an object, top first.
    const onObject = (layers, change = {}) => reportPaint(paintSettings, { target: target({ mode: 'DirectUv', target_name: 'Sphere', uv_layers: objectLayers(layers), ...change }) });
    await button('3D surface').click(); assert.deepEqual(await sent(), { SetTarget: { target: 'DirectUv' } });
    const stack = [layer(3, 'Wear', { has_mask: true, mask_enabled: true }), layer(2, 'Stripes', { is_active: true }), layer(1, 'Base')];
    await onObject(stack);
    const uv = async () => (await sent()).UvLayers.command;
    const list = page.getByRole('list', { name: 'Layers, top first' });
    assert.deepEqual(await list.getByRole('listitem').allInnerTexts(), ['Wear', 'Stripes', 'Base']);
    await button('Base', list).click(); assert.deepEqual(await uv(), { Select: { layer_id: 1 } });
    await button('Show Wear').click(); assert.deepEqual(await uv(), { Visible: { layer_id: 3, visible: false } });
    await button('Paint mask of Wear').click(); assert.deepEqual(await uv(), { PaintTarget: { layer_id: 3, target: 'Mask' } });
    for (const [name, command] of [['Lock transparency', { AlphaLock: { layer_id: 2, locked: true } }], ['Lock layer', { Lock: { layer_id: 2, locked: true } }], ['Duplicate layer', { Duplicate: { layer_id: 2 } }], ['Merge down', { MergeDown: { layer_id: 2 } }], ['Add mask', { AddMask: { layer_id: 2 } }], ['Delete layer', { Delete: { layer_id: 2 } }]]) {
        await button(name).click(); assert.deepEqual(await uv(), command);
    }
    await choose('Blending', 'Soft light'); assert.deepEqual(await uv(), { BlendMode: { layer_id: 2, mode: 'SoftLight' } });
    await type('Layer opacity', 25); assert.deepEqual(await uv(), { Opacity: { layer_id: 2, opacity: 0.25 } });
    await button('Stripes, active layer', list).dblclick();
    await page.getByLabel('Layer name', { exact: true }).fill('Bands'); await page.keyboard.press('Enter');
    assert.deepEqual(await uv(), { Rename: { layer_id: 2, name: 'Bands' } });
    const from = await button('Wear', list).boundingBox(), to = await button('Base', list).boundingBox();
    await page.mouse.move(from.x + 40, from.y + 15); await page.mouse.down(); await page.mouse.move(to.x + 40, to.y + 5, { steps: 6 }); await page.mouse.up();
    assert.deepEqual(await uv(), { Reorder: { layer_id: 3, new_index: 0 } });
    await choose('Object', 'Cube'); assert.deepEqual(await uv(), { SelectReceiver: { mesh_id: 13 } });
    await act('Texture', 'Custom size...');
    const side = page.getByLabel('Longest side', { exact: true });
    for (const invalid of ['1024', '1.5', '0', '-3', '4294967296']) {
        await side.fill(invalid);
        assert.equal(await button('Resize').isDisabled(), true);
    }
    await side.fill('1537');
    await page.getByText('1537 × 1537 pixels', {exact:true}).waitFor();
    await side.press('Enter');
    assert.deepEqual(await operation(), { Resize: { size: 1537 } });
    await act('Texture', '2048 × 2048 pixels'); assert.deepEqual(await operation(), { Resize: { size: 2048 } });
    await act('Fill layer', 'Dirt in creases...'); await button('Mask the layer').click(); await button('Apply').click();
    assert.deepEqual(await operation(), { MaskSurface: { mask: { kind: 'Cavities', size: 3, amount: 0.5, contrast: 0.5, breakup: 0.4, invert: false } } });
    await button('Close').click();
    await button('Material').click(); await page.getByRole('checkbox', { name: 'Paint metal' }).click();
    assert.deepEqual(await sent(), { SetMaterial: { material: { color: true, roughness: null, metallic: 1, height: null, level: false } } });
    await page.getByRole('checkbox', { name: 'Paint height' }).click();
    assert.equal((await sent()).SetMaterial.material.height, .5);
    await onObject(stack, { active: false }); await act('Adjust', 'Height from color...');
    await type('Height of white', 20); await button('Apply').click();
    assert.deepEqual(await operation(), { Height: { edit: { FromColor: { height: 2 } } } });
    await button('Close').click();
    await page.keyboard.press('Escape');
    await onObject(stack, { uv_layers: objectLayers(stack, { finer_levels: true }) });
    await act('Adjust', 'Height from sculpted detail'); assert.deepEqual(await operation(), { Height: { edit: 'FromSculpt' } });
    await act('Adjust', 'Flatten height'); assert.deepEqual(await operation(), { Height: { edit: 'Clear' } });

    // Painting a mask offers shades instead of colors.
    await onObject([layer(3, 'Wear', { is_active: true, has_mask: true, mask_enabled: true, paint_target: 'Mask' })]);
    assert.equal(await hex.count(), 0);
    await button('Hide').click(); assert.deepEqual(await sent(), { SetBrushColor: { color: [0, 0, 0, 1] } });

    // A stroke under way holds everything the renderer would refuse.
    await onObject(stack, { active: true });
    for (const control of [button('Eraser', strip), button('New layer'), button('Swap colors'), size, button('Undo')]) assert.equal(await control.isDisabled(), true);
    await onObject(stack);
    await button('Undo').click(); assert.equal(await sent(), 'Undo');
    await button('Redo').click(); assert.equal(await sent(), 'Redo');

    // Tooltips and menus are drawn by the page, and everything reaches hit-testing.
    await button('Smudge', strip).hover();
    await page.locator('.studio-tooltip').filter({ hasText: 'Drag wet paint' }).waitFor();
    assert.equal(await page.locator('.studio select, .studio input[type="color"], .studio [title]').count(), 0);
    await page.waitForTimeout(80);
    const regions = (await last('LayoutUpdate')).regions;
    for (const id of ['tool-strip', 'tool-options', 'dock']) assert.ok(regions.some(region => region.id === id), id);
    const typing = page.getByRole('spinbutton', { name: 'Opacity value', exact: true });
    await typing.focus(); await page.waitForTimeout(20);
    assert.equal((await last('SetUiInputCapture')).keyboard, true);
    await typing.press('Enter'); await page.waitForTimeout(20);
    assert.equal((await last('SetUiInputCapture')).keyboard, false);

    // Everything fits a small window.
    await page.setViewportSize({ width: 1100, height: 620 });
    const fits = await page.evaluate(() => { const bar = document.querySelector('.options'); return bar.scrollWidth - bar.clientWidth; });
    assert.ok(fits <= 0, `the options are ${fits} pixels too wide`);
    assert.deepEqual(errors, []);
    console.log('Painting workspace passed.');
} finally { await browser.close(); }
