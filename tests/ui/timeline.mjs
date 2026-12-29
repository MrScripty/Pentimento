// Drive the same labelled controls as the egui integration test.
import assert from 'node:assert/strict';
import { openWorkspace } from './workspace-fixture.mjs';

const { browser, page, errors, receive, last } = await openWorkspace();
const initial = { object: 'box', unavailable: null, bones: [], shapes: [], clips: [],
    clip: null, seconds: 0, playing: false, center: [1, 0, 0], extent: [1, 1, 1] };
const region = page.getByRole('region', { name: 'Animation', exact: true });
const button = name => region.getByRole('button', { name, exact: true });
const send = change => receive('TimelineChanged', { ...initial, ...change });
const command = () => last('Timeline');
try {
    await send({});
    await button('Animation').click();
    await button('Add root joint').click();
    assert.deepEqual(await command(), { object: 'box', action: { op: 'edit', edit: {
        op: 'joint', name: 'Joint 1', parent: null, position: [1, 0, 0], radius: 1
    } } });
    const bones = [{ name: 'Root', parent: null, translation: [1, 0, 0], rotation: [0, 0, 0, 1], scale: [1, 1, 1] }];
    await send({ bones });
    await button('Set key').click();
    assert.deepEqual((await command()).action.edit, { op: 'key', clip: 'Clip 1', seconds: 0, target: { property: 'translation', bone: 0 }, values: [1, 0, 0], interpolation: null });
    const clip = 'Lift';
    const clips = [{ name: clip, keys: [0, 1] }];
    await send({ bones, clip, clips });
    await button('Next key').click();
    assert.deepEqual((await command()).action, { op: 'seek', clip, seconds: 1 });
    await send({ bones, clip, clips, seconds: 1 });
    await region.getByRole('spinbutton', { name: 'Y', exact: true }).fill('2');
    await button('Set key').click();
    assert.deepEqual((await command()).action.edit.values, [1, 2, 0]);
    await button('Play').click();
    assert.deepEqual((await command()).action, { op: 'play', clip });
    await send({ bones, clip, clips, playing: true });
    await button('Pause').click();
    assert.deepEqual((await command()).action, { op: 'pause' });
    await receive('TimelineChanged', null);
    await region.waitFor({ state: 'hidden' });
    assert.deepEqual(errors, []);
    console.log('Animation controls passed');
} finally { await browser.close(); }
