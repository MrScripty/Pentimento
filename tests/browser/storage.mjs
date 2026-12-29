// Exercise IndexedDB in the actual editor. Abort one transaction after
// queueing the write and verify that the previous bytes survive.
import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { readFile } from 'node:fs/promises';

async function saved(page) {
    return page.evaluate(async () => {
        const db = await new Promise((ok, fail) => {
            const open = indexedDB.open('pentimento');
            open.onsuccess = () => ok(open.result);
            open.onerror = () => fail(open.error);
        });
        const store = db.transaction('recovery').objectStore('recovery');
        const copies = await new Promise((ok, fail) => {
            const request = store.getAll();
            request.onsuccess = () => ok(request.result);
            request.onerror = () => fail(request.error);
        });
        db.close();
        return Promise.all(copies.map(async ({id, created, bytes, kind}) => {
            const hash = await crypto.subtle.digest('SHA-256', bytes);
            const digest = Array.from(new Uint8Array(hash), b => b.toString(16).padStart(2, '0')).join('');
            return {id, created, kind, digest};
        }));
    });
}

const guarded = page => page.evaluate(() => !window.dispatchEvent(new Event('beforeunload', {cancelable:true})));
const digest = async download => createHash('sha256').update(await readFile(await download.path())).digest('hex');

export async function exerciseStorage(page, file, save, receiveFile, original, saveProject) {
    page.setDefaultTimeout(30000);
    const button = name => page.getByRole('button', {name, exact:true});
    const menu = name => page.getByRole('menuitem', {name});
    const shade = page.getByRole('checkbox', {name:'Shade corners'});
    const originalCopy = await saved(page);
    assert.equal(originalCopy.length, 1);
    assert.equal(originalCopy[0].digest, await digest(original));
    assert.equal(await guarded(page), false);
    // Issue all requests in one JS task. File actions cannot depend on
    // whether the renderer was fast enough to service a background poll.
    const race = await page.evaluate(async () => {
        const {browser_file} = await import(new URL('./wasm/pentimento_wasm.js', document.baseURI));
        const ask = name => browser_file(name, '', new Uint8Array());
        const [poll, requested, collision] = await Promise.allSettled(
            [ask('Changes'), ask('Save'), ask('Export')]);
        return [poll.status, poll.value, requested.status, requested.value?.length, collision.status];
    });
    assert.deepEqual(race, ['fulfilled', undefined, 'fulfilled',
        (await readFile(await original.path())).length, 'rejected']);
    await shade.click();
    await page.waitForFunction(() => [...document.querySelectorAll('[role=checkbox]')].some(
        c => c.innerText.includes('Shade corners') && c.ariaChecked === 'true'));
    assert.equal(await guarded(page), true);
    await page.evaluate(() => {
        const put = IDBObjectStore.prototype.put;
        IDBObjectStore.prototype.put = function (value, ...rest) {
            const request = put.call(this, value, ...rest);
            if (this.name === 'recovery' && value.kind === 'save') {
                IDBObjectStore.prototype.put = put;
                this.transaction.abort();
            }
            return request;
        };
    });
    await file.click();
    const fallback = receiveFile(page);
    await save.click();
    await page.getByRole('alert').filter({hasText:'local save could not be confirmed'}).waitFor();
    const latest = await digest(await fallback);
    assert.notEqual(latest, originalCopy[0].digest);
    assert.deepEqual(await saved(page), originalCopy);
    assert.ok(await guarded(page));
    await button('Dismiss').click();
    await page.evaluate(() => window.dispatchEvent(new Event('blur')));
    let autosave;
    for (let i=0; i<30 && !autosave; ++i) {
        await page.waitForTimeout(200);
        autosave = (await saved(page)).find(c => c.kind === 'autosave');
    }
    assert.equal(autosave?.digest, latest);
    assert.ok(await guarded(page), 'autosave must not clear unsaved changes');
    const question = page.waitForEvent('dialog', dialog => dialog.type() === 'beforeunload');
    await page.reload({waitUntil:'domcontentloaded'});
    await question;
    await file.click();
    const recover = menu(/^Recover browser copy/);
    await recover.click();
    const dialog = page.getByRole('dialog', {name:'Browser projects'});
    const automatic = dialog.getByRole('listitem').filter({hasText:'Autosaved'});
    await automatic.getByRole('button', {name:'Open'}).click();
    await button('Replace and open').click();
    await dialog.waitFor({state:'hidden'});
    await page.waitForFunction(() => [...document.querySelectorAll('[role=checkbox]')].some(
        c => c.innerText.includes('Shade corners') && c.ariaChecked === 'true'));
    assert.ok(await guarded(page), 'recovery needs an explicit save');
    await file.click();
    const restored = await saveProject();
    assert.equal(await digest(restored), latest);
    assert.equal(await guarded(page), false);
    await file.click();
    await recover.click();
    await automatic.getByRole('button', {name:'Delete'}).click();
    await button('Cancel').click();
    await automatic.getByRole('button', {name:'Delete'}).click();
    await button('Delete copy').click();
    await automatic.waitFor({state:'hidden'});
    await dialog.getByRole('button', {name:'Close'}).click();
    const remaining = await saved(page);
    assert.equal(remaining.length, 2);
    assert.ok(remaining.some(entry => entry.digest === originalCopy[0].digest));
    assert.ok(remaining.some(entry => entry.digest === latest));
    console.log('Browser rollback, close warning, recovery after reload and selective removal passed');
}
