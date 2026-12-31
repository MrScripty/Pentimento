// Lights, surroundings, camera, material and undo of object mode.
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { openWorkspace } from './workspace-fixture.mjs';

const nodes = JSON.parse(readFileSync(new URL('./fixtures/material-catalog.json', import.meta.url), 'utf8')).catalog;

const { browser, page, errors, receive, last, enter } = await openWorkspace();
const spot = { kind: 'Spot', enabled: true, color: [1, 1, 1], temperature: null, intensity: 2000000, radius: 0.1, cone: 50, blend: 0.2, size: [1, 1], shadows: true };
const sky = { sun_direction: [-0.5, -0.7, -0.5], sun_color: [1, 1, 1], sun_intensity: 10000, ambient_color: [0.6, 0.7, 1], ambient_intensity: 500, time_of_day: 9.5, cloudiness: 0, use_time_of_day: true, moon_phase: 0.5, azimuth_angle: 0, pollution: 0 };
const material = { color: [1, 0, 0], opacity: 1, metallic: 0, roughness: 0.5, reflectance: 0.5, emissive: [1, 1, 1], emissive_strength: 0, clearcoat: 0, clearcoat_roughness: 0.5, double_sided: false };
const state = {
    lights: [], surroundings: { kind: 'Sky', rotation: 0, brightness: 1, blur: 0, background: true, background_color: [0.2, 0.2, 0.2] },
    panorama: null, ground: true, view: { exposure: 13, tone: 'Aces', field_of_view: 45, bloom: 0, depth_of_field: false, focus: null, aperture: 1.4 },
    bounce: { enabled: false, resolution: 16, rays: 64, strength: 1, seed: 1 }, bounce_status: 'Off',
    sky, ambient_occlusion: { enabled: false, quality_level: 2, constant_object_thickness: 0.25 }, material: null,
    selected: 0, can_undo: false, can_redo: false, picking_focus: false, turntable: null, busy: false, light_patterns: true, medium: null, cameras: [],
};
const report = change => receive('LookStateChanged', { ...state, ...change });
const button = name => page.getByRole('button', { name, exact: true });
const section = name => page.getByRole('region', { name, exact: true });
const slider = name => page.getByRole('slider', { name, exact: true });
const number = name => page.getByRole('spinbutton', { name: `${name} value`, exact: true });
const command = () => last('LookCommand');
async function type(name, value) {
    await number(name).fill(String(value));
    await number(name).press('Enter');
}
try {
    assert.equal(await page.evaluate(() => window.commands.some(m => m.type === 'LookCommand' && m.data === 'GetState')), true);
    assert.equal(await section('Lights').count(), 0, 'nothing is offered before the renderer answers');
    await slider('Sun angle').waitFor();
    await report({});
    await section('Material').getByText('Select an object').waitFor();
    await slider('Time of day 09:30').waitFor();
    await type('Sun angle', 90);
    const lit = await last('UpdateLighting');
    assert.equal(lit.azimuth_angle, 90);
    assert.equal(lit.time_of_day, 9.5, 'the rest stays as reported');
    // Undo belongs to the renderer once a field is left; the browser must not join in.
    await page.keyboard.press('Control+z');
    assert.equal(await page.evaluate(() => document.activeElement === document.body), true);

    await button('Add light').click();
    await page.getByRole('menuitem', { name: 'Spot: a cone' }).click();
    assert.deepEqual(await command(), { AddLight: { kind: 'Spot' } });
    const lights = [{ id: 3, name: 'Spot light', selected: true, light: spot, picture: null }];
    await report({ lights, selected: 1, can_undo: true });
    await type('Cone', 70);
    assert.deepEqual(await command(), { SetLight: { id: 3, light: { ...spot, cone: 70 } } });
    assert.equal(await slider('Width').count(), 0, 'sizes belong to area lights');
    await page.getByRole('checkbox', { name: 'Color by temperature' }).click();
    assert.equal((await command()).SetLight.light.temperature, 5000);
    await button('Switch off Spot light').click();
    assert.equal((await command()).SetLight.light.enabled, false);
    await button('Spot light').dblclick();
    await page.getByLabel('Name of the light').fill('Key');
    await page.keyboard.press('Enter');
    assert.deepEqual(await command(), { RenameLight: { id: 3, name: 'Key' } });
    await button('Color: #ffffff').click();
    await type('Saturation', 1);
    assert.deepEqual((await command()).SetLight.light.color, [1, 0, 0]);

    // Area lights have shadows too, for a limited number at once.
    const area = { ...spot, kind: 'Area' };
    const areas = count => Array.from({ length: count }, (_, i) => ({ id: i + 1, name: `Area ${i + 1}`, selected: i === 0, light: area, picture: null }));
    await report({ lights: areas(16), selected: 1 });
    assert.equal(await page.getByText('area lights have shadows switched on').count(), 0);
    await page.getByRole('checkbox', { name: 'Shadows' }).click();
    assert.equal((await command()).SetLight.light.shadows, false);
    await report({ lights: areas(17), selected: 1 });
    await page.getByText('17 area lights have shadows switched on').waitFor();
    assert.equal(await button('Pattern: Pattern: none').count(), 0, 'area lights have no patterns');

    // A sun shines through a net of light, or through a picture from a file.
    const sun = { ...spot, kind: 'Directional' };
    const shining = (pattern, picture = null) => report({ lights: [{ id: 3, name: 'Sun', selected: true, light: { ...sun, pattern }, picture }], selected: 1 });
    await receive('ProjectStateChanged', { generation: '1', path: null, available: true, active: false, blocked: false, notice: null });
    await shining(undefined);
    await button('Pattern: Pattern: none').click();
    assert.equal(await page.getByRole('option', { name: /picture/ }).isDisabled(), true, 'no picture has been chosen');
    await page.getByRole('option', { name: 'Pattern: light under water' }).click();
    const net = { kind: 'Caustics', size: 3, strength: 1, sharpness: 0.6, turn: 0, drift: 0, repeat: false };
    assert.deepEqual(await command(), { SetLight: { id: 3, light: { ...sun, pattern: net } } });
    await shining(net);
    await type('Pattern size', 4.5);
    assert.equal((await command()).SetLight.light.pattern.size, 4.5);
    await type('Pattern strength', 80);
    assert.equal((await command()).SetLight.light.pattern.strength, 0.8);
    assert.equal(await page.getByRole('checkbox', { name: 'Repeat the picture' }).count(), 0);
    if (process.env.PENTIMENTO_UI_SHOTS) await page.screenshot({ path: `${process.env.PENTIMENTO_UI_SHOTS}/pattern.png` });
    await button('Choose a picture…').click();
    await page.getByLabel('Absolute local file path').fill('/tmp/leaves.png');
    await button('Use').click();
    assert.deepEqual(await command(), { LoadLightPicture: { id: 3, path: '/tmp/leaves.png' } });
    await receive('ProjectOperationFinished', { operation: 'LightPicture', success: true, message: 'The light shines through leaves.png.' });
    await shining({ ...net, kind: 'Picture' }, 'leaves.png');
    assert.equal(await slider('Pattern sharpness').count(), 0, 'pictures are as sharp as they are');
    assert.equal(await slider('Pattern drift').count(), 0, 'a single picture stays in place');
    await page.getByRole('checkbox', { name: 'Repeat the picture' }).click();
    assert.equal((await command()).SetLight.light.pattern.repeat, true);
    await button('Pattern: Pattern: leaves.png').click();
    await page.getByRole('option', { name: 'Pattern: none' }).click();
    assert.equal((await command()).SetLight.light.pattern, null);
    await report({ lights: [{ id: 3, name: 'Sun', selected: true, light: sun, picture: null }], selected: 1, light_patterns: false });
    await page.getByText('need a graphics card that can use many textures').waitFor();
    await report({ lights, selected: 1, can_undo: true });

    await button('Edit').click();
    await page.getByRole('menuitem', { name: 'Undo' }).click();
    assert.deepEqual(await command(), { Object: 'Undo' });
    await button('Edit').click();
    assert.equal(await page.getByRole('menuitem', { name: 'Redo' }).isDisabled(), true);
    await page.getByRole('menuitem', { name: 'Duplicate' }).click();
    assert.deepEqual(await command(), { Object: 'Duplicate' });

    await button('Surroundings: Sky and sun').click();
    assert.equal(await page.getByRole('option', { name: /Panorama/ }).isDisabled(), true, 'no file has been chosen');
    await page.getByRole('option', { name: 'Studio: soft box above' }).click();
    assert.equal((await command()).SetSurroundings.kind, 'SoftBox');
    const soft = { ...state.surroundings, kind: 'SoftBox' };
    await report({ surroundings: soft });
    assert.equal(await slider('Sun angle').count(), 0);
    await type('Rotation', -45);
    assert.deepEqual(await command(), { SetSurroundings: { ...soft, rotation: -45 } });
    await receive('ProjectStateChanged', { generation: '1', path: null, available: true, active: false, blocked: false, notice: null });
    await button('Choose a panorama…').click();
    await page.getByLabel('Absolute local file path').fill('/tmp/room.hdr');
    await button('Use').click();
    assert.deepEqual(await command(), { LoadSurroundings: { path: '/tmp/room.hdr' } });
    await receive('ProjectOperationFinished', { operation: 'Surroundings', success: true, message: 'Lit.' });

    await button('Water and haze: None').click();
    await page.getByRole('option', { name: 'Murky water' }).click();
    assert.deepEqual(await command(), { StartMedium: 'MurkyWater' });
    const medium = { kind: 'MurkyWater', tint: [0.5, 0.8, 0.5], visibility: 8, start: 0, scattering: 1, color: null, glow: 0.3, shafts: 0.6, specks: 0.6, speck_size: 4, drift: 0.3 };
    await report({ medium });
    await type('Visibility', 12);
    assert.deepEqual(await command(), { SetMedium: { ...medium, visibility: 12 } });
    await type('Light shafts', 25);
    assert.equal((await command()).SetMedium.shafts, 0.25);
    await page.getByRole('checkbox', { name: 'Light of the surroundings' }).click();
    assert.deepEqual((await command()).SetMedium.color, medium.tint);
    await report({ medium: { ...medium, color: [0, 0, 1], specks: 0 } });
    assert.equal(await button('Its own color: #0000ff').count(), 1);
    assert.equal(await slider('Particle size').count(), 0);
    if (process.env.PENTIMENTO_UI_PICTURES) await page.screenshot({ path: `${process.env.PENTIMENTO_UI_PICTURES}/medium.png` });
    await button('Water and haze: Murky water').click();
    await page.getByRole('option', { name: 'None' }).click();
    assert.deepEqual(await command(), { SetMedium: null });
    await report({ medium: null });

    const chair = (surface = null) => report({ material: { owner: '412', name: 'Chair', material, surface }, selected: 1 });
    await chair();
    await type('Roughness', 0.1);
    assert.deepEqual(await command(), { SetMaterial: { ...material, roughness: 0.1 } });
    assert.equal(await button('Color: #ff0000').count(), 1);

    // The same material made of nodes, edited below the object.
    assert.deepEqual(await last('PaintCommand'), { UvLayers: { command: { Live: { command: 'ShowMaterials' } } } });
    await receive('MaterialCatalog', { catalog: nodes, materials: [] });
    await button('Make it of nodes').click();
    await page.getByRole('menuitem', { name: 'Skin and wax' }).click();
    const first = (await command()).SetSurface;
    assert.equal(first.owner, '412');
    assert.equal(first.edit, 1);
    assert.deepEqual(first.graph.nodes[1].values, { color: [1, 0, 0], roughness: 0.5 });
    assert.equal(await page.locator('[data-ui-region="graph"]').count(), 0, 'nothing opens before the renderer has it');
    await chair(first);
    assert.deepEqual(await command(), { ShowSurface: { shown: true } });
    const pane = page.getByRole('region', { name: 'Material of Chair' });
    await pane.waitFor();
    assert.equal(await slider('Metallic').count(), 0, 'the nodes decide about it');
    await pane.locator('[data-node="2"] .name').press('Enter');
    await type('Reach', 3);
    const second = (await command()).SetSurface;
    assert.deepEqual([second.edit, second.graph.nodes[1].values.reach], [2, 3]);
    await chair(first);
    assert.equal(await number('Reach').inputValue(), '3', 'a report from before the edit is left out');
    if (process.env.PENTIMENTO_UI_SHOTS) await page.screenshot({ path: `${process.env.PENTIMENTO_UI_SHOTS}/object-surface.png` });
    await chair({ graph: first.graph, edit: 2 });
    assert.equal(await number('Reach').inputValue(), '1', 'the renderer refused it');
    await pane.getByRole('button', { name: 'Undo' }).click();
    assert.deepEqual(await command(), { Object: 'Undo' });
    await enter('Paint');
    assert.deepEqual(await command(), { ShowSurface: { shown: false } });
    await enter('None');
    assert.equal(await pane.count(), 0);
    await button('Edit the nodes').click();
    await pane.waitFor();
    await button('Remove the nodes').click();
    assert.deepEqual(await command(), { SetSurface: { owner: '412', graph: null, edit: 3 } });
    await chair();
    assert.equal(await pane.count(), 0);
    await slider('Metallic').waitFor();
    await type('Focal length', 50);
    assert.ok(Math.abs((await command()).SetView.field_of_view - 26.99) < 0.01);
    await button('Colors: Colors: film (ACES)').click();
    await page.getByRole('option', { name: 'Colors: neutral, for products' }).click();
    assert.equal((await command()).SetView.tone, 'Neutral');
    await report({ view: { ...state.view, depth_of_field: true } });
    await button('Pick focus').click();
    assert.deepEqual(await command(), { PickFocus: { active: true } });
    await report({ view: { ...state.view, depth_of_field: true }, picking_focus: true });
    await button('Click in the scene…').waitFor();

    await button('Present').click();
    await page.getByRole('checkbox', { name: 'Turntable' }).click();
    assert.deepEqual(await command(), { SetTurntable: { lights: false, seconds: 20 } });
    await button('Save picture…').click();
    await page.getByLabel('Absolute local file path').fill('/tmp/chair.png');
    await button('2048 × 2048').click();
    await page.getByLabel('Transparent background, without the ground').check();
    if (process.env.PENTIMENTO_UI_SHOTS) await page.screenshot({ path: `${process.env.PENTIMENTO_UI_SHOTS}/save-picture.png` });
    await page.getByRole('dialog').getByRole('button', { name: 'Save', exact: true }).click();
    assert.deepEqual(await command(), { SavePicture: { path: '/tmp/chair.png', width: 2048, height: 2048, transparent: true, replace: false } });
    await receive('ProjectOperationFinished', { operation: 'Render', success: true, message: 'Saved chair.png.' });
    await report({ lights, selected: 1 });
    if (process.env.PENTIMENTO_UI_SHOTS) await page.screenshot({ path: `${process.env.PENTIMENTO_UI_SHOTS}/look.png` });
    await enter('Paint');
    assert.equal(await section('Lights').isVisible(), false);
    assert.deepEqual(errors, []);
    console.log('look development: passed');
} finally {
    await browser.close();
}
