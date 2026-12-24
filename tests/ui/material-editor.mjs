// The node editor and the mask list in a real browser, with a page of their own.
// Starts and stops its own server.
import assert from 'node:assert/strict';
import { fileURLToPath } from 'node:url';
import path from 'node:path';
import { mkdir } from 'node:fs/promises';
import { createServer } from 'vite';
import { svelte } from '@sveltejs/vite-plugin-svelte';
import tailwindcss from '@tailwindcss/vite';
const repository = fileURLToPath(new URL('../..', import.meta.url));
const server = await createServer({
    configFile: false, logLevel: 'error', root: fileURLToPath(new URL('./material-editor', import.meta.url)),
    cacheDir: path.join(repository, 'dist/.vite-material-editor'),
    plugins: [svelte(), tailwindcss()], resolve: { alias: { $lib: path.join(repository, 'ui/src/lib') } },
    server: { host: '127.0.0.1', port: 0, fs: { strict: false } },
});
await server.listen();
const { chromium } = await import(process.env.PLAYWRIGHT_MODULE ?? 'playwright-core');
const browser = await chromium.launch({ executablePath: process.env.CHROMIUM_PATH ?? '/usr/bin/chromium', headless: true, args: ['--no-sandbox'] });
try {
    const page = await browser.newPage({ viewport: { width: 1440, height: 860 } });
    page.setDefaultTimeout(4000);
    const errors = [];
    page.on('pageerror', error => errors.push(error.message));
    page.on('console', message => { if (message.type() === 'error') errors.push(message.text()); });
    await page.goto(`http://127.0.0.1:${server.httpServer.address().port}/`);
    const canvas = page.getByRole('application', { name: 'Nodes and links' });
    await canvas.waitFor();
    const graph = () => page.evaluate(() => window.graph);
    const changes = () => page.evaluate(() => window.changes);
    const node = id => page.locator(`[data-node="${id}"]`);
    const socket = (id, side, key) => page.locator(`[data-socket="${id}:${side}:${key}"]`);
    const center = async locator => { const b = await locator.boundingBox(); return [b.x + b.width / 2, b.y + b.height / 2]; };
    const drag = async (from, to, options = {}) => {
        await page.mouse.move(...from);
        await page.mouse.down(options);
        await page.mouse.move((from[0] + to[0]) / 2, (from[1] + to[1]) / 2);
        await page.mouse.move(...to, { steps: 4 });
        await page.mouse.up(options);
    };
    const shot = async name => { if (process.env.SCREENSHOT_DIR) { await mkdir(process.env.SCREENSHOT_DIR, { recursive: true }); await page.screenshot({ path: path.join(process.env.SCREENSHOT_DIR, `${name}.png`) }); } };

    // The one node of a new graph is in the middle, and its settings are open.
    assert.equal((await graph()).nodes.length, 1);
    await page.getByRole('group', { name: 'Settings of Material' }).waitFor();

    // Right click asks what to add there; typing finds it.
    const [mx, my] = await center(node(1));
    await page.mouse.click(mx - 330, my - 60, { button: 'right' });
    await page.getByRole('combobox', { name: 'Search nodes' }).fill('noise');
    await page.keyboard.press('Enter');
    assert.equal((await graph()).nodes[1].kind, 'Noise');
    const placed = await node(2).boundingBox();
    assert.ok(Math.abs(placed.x - (mx - 330)) < 3, 'the node lies where it was asked for');

    // Dragging from socket to socket links; what does not fit is refused with a reason.
    await drag(await center(socket(2, 'out', 'value')), await center(socket(1, 'in', 'color')));
    assert.deepEqual((await graph()).links, [{ from: 2, output: 'value', to: 1, input: 'color' }]);
    await drag(await center(socket(1, 'in', 'mask')), await center(socket(1, 'in', 'roughness')));
    assert.match(await page.getByRole('status').textContent(), /Two inputs/);
    assert.equal((await graph()).links.length, 1);

    // A link dropped on nothing offers a node, and joins it.
    const [rx, ry] = await center(socket(1, 'in', 'roughness'));
    await drag([rx, ry], [rx - 130, ry + 130]);
    await page.getByRole('combobox', { name: 'Search nodes' }).fill('level');
    await page.getByRole('option').first().click();
    let now = await graph();
    assert.ok(now.links.some(l => l.from === 3 && l.to === 1 && l.input === 'roughness'));

    // Dragging a linked input takes the link along; dropping it on nothing removes it.
    await drag(await center(socket(1, 'in', 'roughness')), await center(socket(1, 'in', 'mask')));
    now = await graph();
    assert.ok(now.links.some(l => l.from === 3 && l.input === 'mask') && !now.links.some(l => l.input === 'roughness'));
    const [kx, ky] = await center(socket(1, 'in', 'mask'));
    await drag([kx, ky], [kx - 60, ky + 220]);
    assert.ok(!(await graph()).links.some(l => l.from === 3));
    await page.keyboard.press('Control+z');
    assert.ok((await graph()).links.some(l => l.from === 3), 'the owner undoes it');

    // A circle is refused.
    const levelsIn = now.links.length && (await page.locator('[data-socket^="3:in:"]').first().getAttribute('data-socket'));
    await drag(await center(socket(2, 'out', 'value')), await center(page.locator(`[data-socket="${levelsIn}"]`)));
    const inputs = await page.locator('[data-socket^="2:in:"]').count();
    assert.ok(inputs > 0);
    const circle = page.locator('[data-socket^="2:in:"]').last();
    const before = (await graph()).links.length;
    await drag(await center(page.locator('[data-socket^="3:out:"]').first()), await center(circle));
    assert.match(await page.getByRole('status').textContent(), /circle/);
    assert.equal((await graph()).links.length, before);

    // Moving, box select, duplicate, copy and paste, delete.
    const spot = (await graph()).nodes[1].at;
    const [nx, ny] = await center(node(2).locator('.name'));
    await drag([nx, ny], [nx - 40, ny - 30]);
    const moved = (await graph()).nodes[1].at;
    assert.ok(moved[0] < spot[0] - 20 && moved[1] < spot[1] - 15);
    assert.equal((await changes()).at(-1), 'Move node');
    const area = await canvas.boundingBox();
    await drag([area.x + 6, area.y + 6], [area.x + area.width - 6, area.y + area.height - 6]);
    await page.getByText('3 nodes chosen.').waitFor();
    await page.keyboard.press('Control+d');
    now = await graph();
    assert.equal(now.nodes.length, 5);
    assert.equal(now.nodes.filter(n => n.kind === 'Material').length, 1);
    await page.keyboard.press('Control+c');
    await page.keyboard.press('Control+v');
    assert.equal((await graph()).nodes.length, 7);
    await page.keyboard.press('Delete');
    assert.equal((await graph()).nodes.length, 5);
    await page.keyboard.press('Control+z');
    assert.equal((await graph()).nodes.length, 7);
    await page.keyboard.press('Control+Shift+z');
    assert.equal((await graph()).nodes.length, 5);

    // A real material: all of it is in view, and settings change it in one step per drag.
    await page.evaluate(() => window.show('worn_paint'));
    await node(5).waitFor();
    const all = await page.locator('[data-node]').evaluateAll(nodes => nodes.map(n => n.getBoundingClientRect().toJSON()));
    assert.ok(all.every(b => b.left >= area.x - 1 && b.right <= area.x + area.width + 1 && b.top >= area.y - 1 && b.bottom <= area.y + area.height + 1));
    for (const a of all) for (const b of all) assert.ok(a === b || a.right <= b.left || b.right <= a.left || a.bottom <= b.top || b.bottom <= a.top, 'nodes of a built-in material overlap');
    const blank = 'data:image/svg+xml,' + encodeURIComponent('<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 10 10"><circle cx="5" cy="5" r="4.6" fill="#8a5a3a"/></svg>');
    await page.evaluate(({ blank }) => window.showPictures(Object.fromEntries(window.graph.nodes.map(n => [n.id, blank]))), { blank });
    await page.getByRole('button', { name: 'Show everything' }).click();
    await shot('material-graph');
    const noise = (await graph()).nodes.find(n => n.kind === 'Noise').id;
    await node(noise).locator('.name').click();
    const panel = page.getByRole('group', { name: /^Settings of/ });
    const size = panel.getByRole('slider', { name: 'Size' });
    const bar = await size.locator('..').boundingBox();
    const earlier = (await graph()).nodes.find(n => n.id === noise).values.size;
    await drag([bar.x + 40, bar.y + 13], [bar.x + 120, bar.y + 13]);
    assert.notEqual((await graph()).nodes.find(n => n.id === noise).values.size, earlier);
    await canvas.focus();
    await page.keyboard.press('Control+z');
    assert.equal((await graph()).nodes.find(n => n.id === noise).values.size, earlier);

    // The ramp: a click on the bar adds a color, Delete takes it away.
    const ramp = (await graph()).nodes.find(n => n.kind === 'Ramp').id;
    await node(ramp).locator('.name').click();
    const stops = async () => (await graph()).nodes.find(n => n.id === ramp).values.ramp.length;
    const count = await stops();
    const line = await panel.locator('.bar[style*="gradient"]').boundingBox();
    await page.mouse.click(line.x + line.width * .56, line.y + 5);
    assert.equal(await stops(), count + 1);
    await panel.locator('.stop.chosen').focus();
    await page.keyboard.press('Delete');
    assert.equal(await stops(), count);
    await panel.getByRole('button', { name: /^Color \d+:/ }).click();
    await shot('ramp');

    // Wheel zooms about the pointer, middle drag moves the view, Home shows everything.
    const held = await node(ramp).boundingBox();
    await page.mouse.move(held.x, held.y);
    await page.mouse.wheel(0, -400);
    const zoomed = await node(ramp).boundingBox();
    assert.ok(zoomed.width > held.width * 1.3 && Math.abs(zoomed.x - held.x) < 2);
    await drag([area.x + 200, area.y + 200], [area.x + 260, area.y + 180], { button: 'middle' });
    const panned = await node(ramp).boundingBox();
    assert.ok(Math.abs(panned.x - zoomed.x - 60) < 2 && Math.abs(panned.y - zoomed.y + 20) < 2);
    await canvas.focus();
    await page.keyboard.press('Home');
    assert.ok(Math.abs((await node(ramp).boundingBox()).width - held.width) < 1);

    // Ctrl and a drag cuts every link it crosses.
    const end = (await graph()).nodes.find(n => n.kind === 'Material').id;
    const links = (await graph()).links.length;
    const last = await node(end).boundingBox();
    await page.keyboard.down('Control');
    await drag([last.x - 14, last.y - 6], [last.x - 14, last.y + last.height + 160]);
    await page.keyboard.up('Control');
    now = await graph();
    assert.ok(now.links.length <= links - 3 && !now.links.some(l => l.to === end));

    // The keyboard alone can add, link and leave.
    await page.evaluate(() => window.show('marble'));
    const first = (await graph()).nodes.length;
    await canvas.focus();
    await page.keyboard.press('Shift+A');
    await page.keyboard.type('checker');
    await page.keyboard.press('Enter');
    now = await graph();
    assert.equal(now.nodes.length, first + 1);
    const checker = now.nodes.at(-1).id;
    const material = now.nodes.find(n => n.kind === 'Material').id;
    await page.locator(`[data-socket^="${checker}:out:"]`).first().focus();
    await page.keyboard.press('Enter');
    await socket(material, 'in', 'mask').focus();
    await page.keyboard.press('Enter');
    assert.ok((await graph()).links.some(l => l.from === checker && l.to === material && l.input === 'mask'));
    await page.keyboard.press('Escape');

    // Tab adds a node after a click on the canvas, and only then.
    await page.mouse.click(area.x + 5, area.y + area.height - 5);
    await page.keyboard.press('Tab');
    await page.getByRole('dialog', { name: 'Add a node' }).waitFor();
    await shot('add-node');
    await page.keyboard.press('Escape');
    assert.equal(await page.getByRole('dialog').count(), 0);

    // Masks: add, set, combine, order, switch off, delete.
    const stack = () => page.evaluate(() => window.stack);
    const masks = page.getByRole('region', { name: 'Mask list' });
    const add = async label => { await masks.getByRole('button', { name: 'Add mask' }).click(); await page.getByRole('menuitem', { name: label, exact: true }).click(); };
    await add('Edge wear');
    assert.equal(await masks.getByRole('group', { name: 'Combine' }).count(), 0, 'the first mask joins nothing');
    await masks.getByRole('slider', { name: 'Amount' }).press('PageUp');
    await add('Facing a direction');
    await masks.getByRole('group', { name: 'Combine' }).waitFor();
    await shot('masks');
    let list = await stack();
    assert.deepEqual(list.map(m => m.kind), ['Edges', 'Facing']);
    assert.ok(list[0].values.amount > .5);
    await add('Node graph');
    list = await stack();
    assert.equal(list[2].graph.nodes[0].kind, 'Material');
    assert.deepEqual(await page.evaluate(() => window.edited), [list[2].id]);
    await masks.getByRole('button', { name: /^Node graph/ }).click();
    const grip = await center(masks.getByRole('button', { name: /^Move Edge wear/ }));
    const top = await center(masks.getByRole('button', { name: /^Move Node graph/ }));
    await drag(grip, [top[0], top[1] - 12]);
    assert.deepEqual((await stack()).map(m => m.kind), ['Facing', 'Graph', 'Edges']);
    await masks.getByRole('button', { name: /^Move Edge wear/ }).press('ArrowDown');
    assert.deepEqual((await stack()).map(m => m.kind), ['Facing', 'Edges', 'Graph']);
    await masks.getByRole('button', { name: 'Turn off Edge wear' }).click();
    assert.equal((await stack())[1].on, false);
    await masks.getByRole('button', { name: 'Delete Edge wear' }).click();
    assert.equal((await stack()).length, 2);

    assert.deepEqual(errors, []);
    console.log('material editor: ok');
} finally {
    await browser.close();
    await server.close();
}
