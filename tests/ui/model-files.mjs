// Import and export of models, and the file chooser of the desktop.
import assert from 'node:assert/strict';
import { openWorkspace } from './workspace-fixture.mjs';

const { browser, page, errors, receive, last } = await openWorkspace();
const project = { generation: '1', path: null, available: true, active: false, blocked: false, notice: null };
const report = change => receive('ProjectStateChanged', { ...project, ...change });
const finish = (operation, success, message) => receive('ProjectOperationFinished', { operation, success, message });
const item = name => page.getByRole('menuitem', { name, exact: true });
const button = name => page.getByRole('button', { name, exact: true });
const path = page.getByLabel('Absolute local file path');
const dialog = name => page.getByRole('dialog', { name });
const commands = type => page.evaluate(type => window.commands.filter(m => m.type === type).length, type);
async function file(name) {
    await button('File').click();
    await item(name).click();
}
try {
    await button('File').click();
    assert.equal(await item('Import model...').isDisabled(), true, 'needs the native editor');
    await page.keyboard.press('Escape');
    await page.keyboard.press('Shift+A');
    assert.equal(await button('Import model…').count(), 0, 'the browser build offers no files');
    await page.keyboard.press('Escape');
    await report({});

    await file('Import model...');
    await dialog('Import model').waitFor();
    await button('Browse…').click();
    assert.deepEqual(await last('ChooseFile'), { purpose: 'ImportModel', current: '' });
    assert.equal(await button('Choosing…').isDisabled(), true);
    await receive('FileChosen', { purpose: 'OpenProject', path: '/tmp/other', replace: false, available: true });
    assert.equal(await commands('ModelCommand'), 0, 'an answer for something else');
    await receive('FileChosen', { purpose: 'ImportModel', path: null, replace: false, available: true });
    assert.equal(await commands('ModelCommand'), 0, 'closing the chooser imports nothing');
    await button('Browse…').click();
    await receive('FileChosen', { purpose: 'ImportModel', path: '/tmp/chair.glb', replace: false, available: true });
    await button('Working…').waitFor();
    assert.deepEqual(await last('ModelCommand'), { Import: { path: '/tmp/chair.glb' } });
    await report({ active: true, notice: 'Importing the model.' });
    await dialog('Import model').getByRole('status').filter({ hasText: 'Importing the model.' }).waitFor();
    await finish('Import', false, 'This glTF file is damaged or incomplete.');
    await report({});
    await page.getByRole('alert').filter({ hasText: 'damaged' }).waitFor();
    await button('Import').click();
    await finish('Import', true, 'Imported chair: 1 object, 12 triangles.');
    assert.equal(await dialog('Import model').count(), 0);
    await page.getByRole('status').filter({ hasText: 'Imported chair' }).waitFor();

    await file('Import at file coordinates...');
    await dialog('Import at file coordinates').waitFor();
    await button('Browse…').click();
    assert.deepEqual(await last('ChooseFile'), {purpose: 'ImportModelAtSource', current: ''});
    const previous = await commands('ModelCommand');
    await receive('FileChosen', { purpose: 'ImportModel', path: '/tmp/late.glb', replace: false, available: true });
    assert.equal(await commands('ModelCommand'), previous);
    await receive('FileChosen', { purpose: 'ImportModelAtSource', path: '/tmp/leg.glb', replace: false, available: true });
    assert.deepEqual(await last('ModelCommand'), { ImportAtSource: { path: '/tmp/leg.glb' } });
    await finish('ImportAtSource', true, 'Imported leg.');
    await dialog('Import at file coordinates').waitFor({state: 'hidden'});

    await page.keyboard.press('Shift+A');
    await button('Import model…').click();
    await dialog('Import model').waitFor();
    assert.equal(await path.evaluate(el => el === document.activeElement), true, 'the menu does not take the focus back');
    // An answer that arrives after the dialog was closed and opened again starts nothing.
    await button('Browse…').click();
    await page.keyboard.press('Escape');
    await file('Import model...');
    // The click above may still be on its way.
    await page.waitForTimeout(150);
    const before = await commands('ModelCommand');
    await receive('FileChosen', { purpose: 'ImportModel', path: '/tmp/late.glb', replace: false, available: true });
    assert.equal(await commands('ModelCommand'), before);
    await page.keyboard.press('Escape');

    await file('Export model...');
    assert.equal(await last('ModelCommand'), 'GetDisplaced');
    assert.equal(await button('As displayed').count(), 0, 'nothing is displaced');
    await receive('DisplacedObjects', { all: 2, selected: 1 });
    assert.equal(await button('As displayed').getAttribute('aria-pressed'), 'true');
    await button('Own geometry').click();
    await page.getByText('Objects keep the triangles they have.').waitFor();
    await path.fill('/tmp/own.glb');
    await button('Export').click();
    assert.deepEqual(await last('ModelCommand'), { Export: { path: '/tmp/own.glb', selected_only: false, replace: false, own_geometry: true } });
    await finish('Export', true, 'Exported 2 objects to own.glb.');

    await file('Export model...');
    await receive('DisplacedObjects', { all: 2, selected: 0 });
    await button('As displayed').waitFor();
    await page.getByLabel('Only selected objects').check();
    assert.equal(await button('As displayed').count(), 0, 'none of the selected ones');
    await path.fill('/tmp/out.obj');
    await button('Export').click();
    assert.deepEqual(await last('ModelCommand'), { Export: { path: '/tmp/out.obj', selected_only: true, replace: false, own_geometry: false } });
    await finish('Export', false, 'There is a file out.obj already. Choose another name.');
    await page.getByLabel('Replace existing files').check();
    await button('Export').click();
    assert.equal((await last('ModelCommand')).Export.replace, true);
    await finish('Export', true, 'Exported 1 object to out.obj.');

    await page.keyboard.press('Control+Shift+s');
    await button('Browse…').click();
    await receive('FileChosen', { purpose: 'SaveProject', path: '/tmp/a.pentimento', replace: true, available: true });
    await button('Working…').waitFor();
    assert.deepEqual(await last('ProjectCommand'), { SaveOver: { path: '/tmp/a.pentimento' } });
    await finish('Save', false, 'Cannot write.');
    await button('Save').click();
    assert.deepEqual(await last('ProjectCommand'), { Save: { path: '/tmp/a.pentimento' } }, 'a retry must not reuse overwrite consent');
    await finish('Save', false, 'The project changed.');
    await path.fill('/tmp/b.pentimento');
    await button('Save').click();
    assert.deepEqual(await last('ProjectCommand'), { Save: { path: '/tmp/b.pentimento' } }, 'only the chosen file is replaced');
    await finish('Save', true, 'Saved.');

    await page.keyboard.press('Control+o');
    await button('Browse…').click();
    await receive('FileChosen', { purpose: 'OpenProject', path: null, replace: false, available: false });
    await page.getByRole('alert').filter({ hasText: 'Type the path' }).waitFor();
    assert.equal(await button('Browse…').count(), 0);
    if (process.env.PENTIMENTO_UI_SHOTS) {
        await page.keyboard.press('Escape');
        await file('Export model...');
        await receive('DisplacedObjects', { all: 2, selected: 1 });
        await button('As displayed').waitFor();
        await page.screenshot({ path: `${process.env.PENTIMENTO_UI_SHOTS}/export-model.png` });
    }
    assert.deepEqual(errors, []);
    console.log('model files: passed');
} finally {
    await browser.close();
}
