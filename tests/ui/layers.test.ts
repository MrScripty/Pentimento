import test from 'node:test';
import assert from 'node:assert/strict';
import { addLayer, layerCommand, layerRows, liveCommand } from '../../ui/src/lib/layers.ts';
import { fromTravel, hexToHsv, hsvToHex, parseHex, toTravel } from '../../ui/src/lib/color.ts';

const target = (mode: string, uv_layers?: unknown) => ({ mode, uv_layers }) as never;
const info = (id: number, extra = {}) => ({ id, name: `Layer ${id}`, visible: true, opacity: 1, locked: false, alpha_locked: false, is_active: id === 2, blend_mode: 'Normal', ...extra }) as never;

test('canvas and object layers both read from the top down', () => {
    // A canvas reports its bottom layer first, an object its top layer first.
    const canvas = layerRows(target('Canvas'), [info(1), info(2), info(3)]);
    const object = layerRows(target('DirectUv', { layers: [info(3, { has_mask: true, mask_enabled: true, paint_target: 'Mask' }), info(2), info(1)] }), []);
    assert.deepEqual(canvas.map(row => row.id), [3, 2, 1]);
    assert.deepEqual(object.map(row => row.id), [3, 2, 1]);
    assert.deepEqual(object[0].mask, { enabled: true, painting: true });
    assert.equal(canvas.every(row => row.mask === null && row.live === null), true);
    assert.deepEqual(layerRows(target('DirectUv'), [info(1)]), []);
    const [filled, plain] = layerRows(target('DirectUv', { layers: [info(2, { live: { filled: true, masks: 1 } }), info(1)] }), []);
    assert.deepEqual([filled.live, plain.live], [{ filled: true, masks: 1 }, null]);
});

test('each edit becomes the command of the stack it belongs to', () => {
    assert.deepEqual(addLayer(false), { AddLayer: { name: '' } });
    assert.deepEqual(addLayer(true), { UvLayers: { command: { Create: { name: '' } } } });
    assert.deepEqual(layerCommand(false, 4, { blend: 'Hue' }), { SetLayerBlend: { layer_id: 4, mode: 'Hue' } });
    assert.deepEqual(layerCommand(true, 4, { blend: 'Hue' }), { UvLayers: { command: { BlendMode: { layer_id: 4, mode: 'Hue' } } } });
    assert.deepEqual(layerCommand(false, 4, { moveTo: 0 }), { ReorderLayer: { layer_id: 4, new_index: 0 } });
    assert.deepEqual(layerCommand(true, 4, 'mergeDown'), { UvLayers: { command: { MergeDown: { layer_id: 4 } } } });
    assert.deepEqual(liveCommand({ Bake: { layer_id: 4 } }), { UvLayers: { command: { Live: { command: { Bake: { layer_id: 4 } } } } } });
    assert.equal(layerCommand(false, 4, 'addMask'), null);
    assert.equal(layerCommand(false, 4, { paint: 'Mask' }), null);
});

test('colors survive the trip through hue, saturation and brightness', () => {
    for (const hex of ['#000000', '#ffffff', '#ff0000', '#4080c0', '#a9bf93', '#8e8e8e', '#010203']) assert.equal(hsvToHex(hexToHsv(hex)), hex);
    assert.equal(parseHex('F80'), '#ff8800');
    assert.equal(parseHex(' #4080C0 '), '#4080c0');
    assert.equal(parseHex('#12345'), null);
});

test('a stretched slider gives small values more room and returns the same value', () => {
    assert.ok(toTravel(32, 0, 512, 2.5) > 0.3);
    for (const value of [1, 7.5, 128, 512]) assert.ok(Math.abs(fromTravel(toTravel(value, 1, 512, 2.5), 1, 512, 2.5) - value) < 1e-9);
    assert.equal(fromTravel(2, 0, 10, 1), 10);
});
