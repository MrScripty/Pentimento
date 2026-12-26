// Messages and menus around the workspaces, in the rendered interface.
import assert from 'node:assert/strict';
import { mkdir } from 'node:fs/promises';
import { openWorkspace, target } from './workspace-fixture.mjs';
const { browser, page, errors, receive, last, reportPaint, enter } = await openWorkspace({ width: 1280, height: 900 });
try {
    const alert = page.getByRole('alert');
    // A mesh that cannot be sculpted never enters the mode, so its error must show without it.
    for (const mode of ['None', 'MeshEdit']) {
        await enter(mode);
        await receive('Error', { code: 'sculpt_target_unavailable', message: 'Cannot sculpt this mesh: invalid topology' });
        assert.match(await alert.textContent(), /Cannot sculpt this mesh/);
        await page.waitForTimeout(80);
        assert.ok((await last('LayoutUpdate')).regions.some(region => region.id === 'global-error'));
        await page.getByRole('button', { name: 'Dismiss error' }).click();
        assert.equal(await alert.count(), 0);
    }
    // The materials of an opened project fill in while one goes on working.
    const progress = page.getByRole('progressbar', { name: 'Working out materials' });
    await receive('MaterialProgress', { done: 3, total: 29 });
    assert.equal((await progress.textContent()).trim(), 'Working out materials: 3 of 29');
    await receive('MaterialProgress', { done: 0, total: 0 });
    assert.equal(await progress.count(), 0);
    // Entering another mode leaves an earlier refusal behind.
    await receive('Error', { code: 'sculpt_target_unavailable', message: 'Stale refusal' });
    await enter('None');
    assert.equal(await alert.count(), 0);
    // A painting refusal lasts as long as the renderer reports it.
    const notice = 'This surface cannot be painted.';
    await enter('Paint'); await receive('Error', { code: 'paint_target_rejected', message: notice });
    await reportPaint(undefined, { target: target({ notice }) });
    assert.equal(await alert.count(), 1);
    await reportPaint();
    assert.equal(await alert.count(), 0);
    await enter('None');

    // Every action of the Add Object menu stays reachable beside any window edge.
    const output = process.env.PENTIMENTO_EVIDENCE_DIR ?? '/tmp/pentimento-brush-evidence';
    await mkdir(output, { recursive: true });
    for (const [w, h, x, y] of [[1280, 900, 35, 865], [1280, 900, 1279, 899], [180, 180, 172, 172]]) {
        await page.setViewportSize({ width: w, height: h });
        await page.mouse.move(x, y);
        await page.keyboard.press('Shift+A');
        const menu = page.getByRole('dialog', { name: 'Add Object', exact: true });
        await menu.waitFor();
        await page.waitForFunction(() => {
            const rect = document.querySelector('.add-menu')?.getBoundingClientRect();
            return rect && rect.x >= 0 && rect.y >= 0 && rect.right <= innerWidth && rect.bottom <= innerHeight;
        });
        if (h === 180) assert.equal(await menu.evaluate(element => element.scrollHeight > element.clientHeight), true);
        const addPaint = menu.getByRole('button', { name: 'Paint', exact: true });
        await addPaint.scrollIntoViewIfNeeded();
        const paintBounds = await addPaint.boundingBox();
        assert.ok(paintBounds.x >= 0 && paintBounds.y >= 0 && paintBounds.x + paintBounds.width <= w && paintBounds.y + paintBounds.height <= h);
        const menuScreenshot = `add-menu-${w}x${h}-${x}-${y}.jpg`;
        await page.screenshot({ path: `${output}/${menuScreenshot}`, type: 'jpeg', quality: 85 });
        const beforeCommands = await page.evaluate(() => window.commands.length);
        await addPaint.click();
        await menu.waitFor({ state: 'hidden' });
        const emitted = await page.evaluate(offset => window.commands.slice(offset), beforeCommands);
        assert.equal(emitted.filter(message => message.type === 'AddPaintCanvas').length, 1);
        assert.equal(emitted.filter(message => message.type === 'AddObject').length, 0);
        console.log(JSON.stringify({ type: 'pentimento.ui.menu', status: 'passed', viewport: { width: w, height: h }, anchor: { x, y }, paint_bounds: paintBounds, screenshot: menuScreenshot }));
    }
    // Resizing an already-open menu remeasures its overflow-constrained dimensions.
    await page.setViewportSize({ width: 1280, height: 900 });
    await page.mouse.move(1279, 899); await page.keyboard.press('Shift+A');
    await page.getByRole('dialog', { name: 'Add Object', exact: true }).waitFor();
    await page.setViewportSize({ width: 240, height: 180 });
    await page.waitForFunction(() => {
        const rect = document.querySelector('.add-menu')?.getBoundingClientRect();
        return rect && rect.x >= 0 && rect.y >= 0 && rect.right <= innerWidth && rect.bottom <= innerHeight;
    });
    await page.keyboard.press('Escape');
    await page.getByRole('dialog', { name: 'Add Object', exact: true }).waitFor({ state: 'hidden' });
    assert.deepEqual(errors, []);
    console.log('Messages and menus passed.');
} finally { await browser.close(); }
