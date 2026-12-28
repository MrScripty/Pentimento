// Run the actual embedded document with its content policy before loading CEF.
import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { readFile } from 'node:fs/promises';
import { chromium } from 'playwright-core';

const html = await readFile('dist/cef-ui/index.html', 'utf8');
const bridge = await readFile('crates/webview/src/cef_bootstrap.js', 'utf8');
const [, module] = html.match(/<script type="module">([\s\S]+?)<\/script>/) ?? [];
assert.ok(module);
const digest = createHash('sha256').update(module).digest('base64');
assert.ok(html.includes(`script-src 'sha256-${digest}'; connect-src`));
assert.doesNotMatch(html, /__CEF_ENTRY__|<script[^>]+src=|<link[^>]+stylesheet/);

const browser = await chromium.launch({
    executablePath: process.env.CHROMIUM_PATH || 'google-chrome',
    args: ['--disable-dev-shm-usage'],
});
try {
    const page = await browser.newPage();
    const messages = [];
    const errors = [];
    page.on('pageerror', e => errors.push(e.message));
    page.on('console', m => messages.push(m.text()));
    await page.goto('data:text/html;charset=utf-8,' + encodeURIComponent(html));
    await page.locator('.toolbar').waitFor({timeout: 12000});
    assert.ok(messages.includes('__PENTIMENTO_UI_RECEIVER_READY__'));
    await page.evaluate(bridge);
    await page.getByRole('button', {name: 'File', exact: true}).click();
    await page.getByRole('menuitem', {name: /^Open/}).waitFor();
    assert.ok(messages.some(m => m.startsWith('__PENTIMENTO_IPC__:') && m.includes('LayoutUpdate')));
    assert.deepEqual(errors, []);
    const blocked = await page.evaluate(() => {
        const extra = document.createElement('script');
        extra.textContent = 'window.unlistedScriptRan = true';
        document.body.append(extra);
        return !window.unlistedScriptRan;
    });
    assert.ok(blocked, 'The document allowed an unrelated inline script');
    console.log('Embedded CEF document displayed the File menu, sent its layout and blocked an unrelated script');
} finally {
    await browser.close();
}
