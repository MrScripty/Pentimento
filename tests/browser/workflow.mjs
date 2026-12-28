// Run against the actual static web distribution. No IPC or WebGPU mocks.
import { exerciseStorage } from './storage.mjs';
import { exerciseCamera } from './camera.mjs';
import { chromium, _electron } from 'playwright-core';
import { createServer } from 'node:http';
import { copyFile, mkdtemp, readFile, rm } from 'node:fs/promises';
import { resolve, sep, extname } from 'node:path';
import { tmpdir } from 'node:os';
import { once } from 'node:events';
import assert from 'node:assert/strict';

const root = resolve(process.argv[2] ?? 'dist/web');
const types = {'.html':'text/html', '.js':'text/javascript', '.css':'text/css', '.wasm':'application/wasm'};
const server = createServer(async (req, res) => {
    try {
        const name = new URL(req.url, 'http://localhost').pathname;
        if (name === '/favicon.ico') return res.writeHead(204).end();
        const path = resolve(root, name === '/' ? 'index.html' : '.' + name);
        if (!path.startsWith(root + sep)) throw Error();
        const bytes = await readFile(path);
        res.writeHead(200, { 'Content-Type': types[extname(path)] || 'application/octet-stream' });
        res.end(bytes);
    } catch {
        res.writeHead(404).end();
    }
});
server.listen(0, '127.0.0.1');
await once(server, 'listening');
const electron = process.env.PENTIMENTO_ELECTRON_BIN;
const parity = process.env.PENTIMENTO_PARITY_DIR;
const deviceScaleFactor = Number(process.env.PENTIMENTO_TEST_SCALE || 1);
const home = electron ? await mkdtemp(resolve(tmpdir(), 'pentimento-electron-')) : null;
let browser;
let ordinal = 0;
try {
    let page;
    if (electron) {
        const env = { ...process.env, HOME:home, XDG_STATE_HOME:home, XDG_CACHE_HOME:home, XDG_CONFIG_HOME:home };
        delete env.ELECTRON_RUN_AS_NODE;
        delete env.VITE_DEV_SERVER_URL;
        browser = await _electron.launch({
            executablePath: electron, env, chromiumSandbox: true,
            args:['--use-gl=angle', '--use-angle=swiftshader', '--ozone-platform=x11',
                  ...(parity ? ['--force-device-scale-factor=' + deviceScaleFactor] : []),
                  '--user-data-dir=' + home, resolve('src-electron')],
        });
        page = await browser.firstWindow();
        if (parity) await browser.evaluate(({BrowserWindow}) => BrowserWindow.getAllWindows()[0].setContentSize(1920,1080));
        await browser.evaluate(({session}, directory) => {
            globalThis.completedFiles = [];
            session.defaultSession.on('will-download', (_, item) => {
                const name = item.getFilename();
                const path = directory + '/output-' + globalThis.completedFiles.length;
                item.setSavePath(path);
                item.on('done', (_, state) => globalThis.completedFiles.push({name,path,state}));
            });
        }, home);
        await page.waitForLoadState('domcontentloaded');
        assert.ok(page.url().startsWith('file:'));
        assert.equal(await page.evaluate(() => window.__ELECTRON__),true);
        assert.ok(await browser.evaluate(({BrowserWindow})=>{
            const prefs=BrowserWindow.getAllWindows()[0].webContents.getLastWebPreferences();
            return prefs.sandbox && prefs.contextIsolation && !prefs.nodeIntegration;
        }));
    } else {
        browser = await chromium.launch({
        executablePath: process.env.CHROMIUM_PATH,
        chromiumSandbox: true,
        headless: !process.env.HEADED,
        args: ['--use-gl=angle', '--use-angle=swiftshader'],
    });
        page = await browser.newPage({
            deviceScaleFactor,
            viewport: parity ? {width:1920, height:1080} : {width:1024, height:720},
        });
    }
    page.setDefaultTimeout(120_000);
    const faults = [];
    page.on('pageerror', error => { faults.push(String(error)); console.error(error); });
    page.on('console', message => {
        const rendering = /DeviceLost|Caught rendering error|Shader failure|failed to create shader module|Shader validation error/i.test(message.text());
        if (rendering) faults.push(message.text());
        if (rendering || message.type() === 'error' || process.env.VERBOSE) console.log(message.text().slice(0, rendering ? 12000 : 900));
    });
    page.on('dialog', dialog => dialog.accept());
    const failure = new Promise((_, reject) => page.on('pageerror', reject));
    try {
        await Promise.race([failure, exerciseFiles(page, faults)]);
    } catch (error) {
        console.error(await page.locator('body').innerText({timeout: 2500}).catch(() => 'Page unresponsive'));
        if (process.env.SCREENSHOT) await page.screenshot({path:process.env.SCREENSHOT + '.failed.png',timeout:5000}).catch(() => {});
        throw error;
    }

} finally {
    await browser?.close();
    if (home) await rm(home, {recursive:true,force:true,maxRetries:3});
    server.close();
}

async function receiveFile(page) {
    if (!electron) return page.waitForEvent('download', {timeout:60000});
    const index = ordinal++;
    const file = await browser.evaluate(async (_,index) => {
        for (let retry=0; retry<600; retry++) {
            if (globalThis.completedFiles[index]) return globalThis.completedFiles[index];
            await new Promise(resolve => setTimeout(resolve,100));
        }
        throw Error('The Electron download did not complete');
    }, index);
    assert.equal(file.state,'completed');
    return { path: async () => file.path, suggestedFilename: () => file.name,
             saveAs: name => copyFile(file.path, name) };
}

async function exerciseFiles(page, faults) {
    if (!electron) await page.goto('http://127.0.0.1:' + server.address().port);
    await page.waitForFunction(() => document.querySelector('[role=alert], .toolbar'), null, {timeout:150000});
    if (!await page.locator('.toolbar').count()) throw Error(await page.locator('[role=alert]').innerText());
    const file = page.getByRole('button', {name:'File', exact:true});
    const save = page.getByRole('menuitem', {name:/^Save\b/}).first();
    await file.click();
    await page.waitForFunction(() => document.querySelector('[role=menuitem]')?.disabled === false);
    async function saveProject() {
        const saved = receiveFile(page);
        await save.click();
        const download = await Promise.race([saved, page.locator('[role=alert]').waitFor().then(async () => {
            throw Error(await page.locator('[role=alert]').innerText());
        })]);
        const bytes = await readFile(await download.path());
        assert.equal(bytes.subarray(1,5).toString(), 'PNTM');
        return download;
    }
    const download = await saveProject();
    if (process.env.TEST_VIEWPORT) {
        await exerciseViewport(page);
        assert.deepEqual(faults, []);
        return;
    }
    if (process.env.TEST_STORAGE) {
        await exerciseStorage(page, file, save, receiveFile, download, saveProject);
        assert.deepEqual(faults, []);
        return;
    }
    if (process.env.TEST_BOUNCE || process.env.TEST_PATTERNS || process.env.TEST_SUNS) {
        await exerciseCamera(page, true);
        assert.deepEqual(faults, []);
        return;
    }
    if (parity) await captureStage(page, 'start');
    if ((!process.env.INPUT_PROJECT && !process.env.OUTPUT_PROJECT) || parity || process.env.TEST_DEPTH) await exerciseDepth(page);
    if (process.env.TEST_EFFECTS) {
        await exerciseViewport(page);
        await exerciseCamera(page);
    }
    await page.evaluate(() => window.addEventListener('pentimento:bevy-to-ui', event => {
        const message = JSON.parse(event.detail);
        if (message.type === 'SculptMeshChanged') window.__mesh = message.data.mesh;
        if (message.type === 'PaintBrushStateChanged') window.__paint = message.data;
        if (message.type === 'TimelineChanged') window.__animation = message.data;
        if (message.type === 'Error') console.error(JSON.stringify(message.data));
        if (message.type === 'ProjectStateChanged' && message.data.generation !== '0') window.__opened = true;
    }));
    await file.click();
    const choose = page.waitForEvent('filechooser');
    await page.getByRole('menuitem', {name:/^Open/}).click();
    await (await choose).setFiles(process.env.INPUT_PROJECT || await download.path());
    await page.waitForFunction(() => document.body.innerText.includes('Project opened') ||
        document.querySelector('[role=alert]') || window.__opened);
    const error = await page.locator('[role=alert]').allTextContents();
    assert.deepEqual(error, []);
    if (parity) {
        await captureStage(page, 'scene');
        await page.mouse.move(870,451);
        await page.evaluate(() => window.addEventListener('wheel', e => {
            window.__wheel = [e.deltaY, e.deltaMode];
        }, {capture: true, once: true}));
        // Chromium sends a wheel notch as a pixel delta to the engine.
        await page.mouse.wheel(0, -100);
        await page.waitForFunction(() => window.__wheel, null, {timeout:10000});
        console.log('Desktop wheel', await page.evaluate(() => window.__wheel));
        await captureStage(page, 'zoom');
    }
    if (process.env.OUTPUT_VIEWPORT) {
        await page.getByRole('button',{name:'Present',exact:true}).click();
        await page.getByRole('button',{name:'Save picture…',exact:true}).click();
        const pending = receiveFile(page);
        const dialog = page.getByRole('dialog');
        await dialog.getByRole('button',{name:'Save',exact:true}).click();
        const result = await Promise.race([pending, dialog.getByRole('alert').waitFor().then(async () => {
            throw Error(await dialog.getByRole('alert').innerText());
        })]);
        await result.saveAs(process.env.OUTPUT_VIEWPORT);
        await dialog.waitFor({state:'hidden'});
    }
    if (process.env.OUTPUT_RENDER) await exerciseRender(page);
    if (process.env.CREATIVE_PROJECT) await exerciseTools(page);
    if (process.env.PAINT_IMAGES) await exerciseImages(page, file);
    if (process.env.COMPANIONS) {
        await file.click();
        const picker = page.waitForEvent('filechooser');
        await page.getByRole('menuitem', {name: /^Import model/}).click();
        const selection = await picker;
        assert.ok(selection.isMultiple());
        const result = page.waitForEvent('dialog');
        await selection.setFiles(JSON.parse(process.env.COMPANIONS));
        assert.equal((await result).message(), 'Imported tile: 1 object, 2 triangles.');
        await file.click();
        const model = receiveFile(page);
        await page.getByRole('menuitem', {name: /^Export model/}).click();
        await (await model).saveAs(process.env.OUTPUT_MODEL);
        await file.click();
        const exact = page.waitForEvent('filechooser');
        await page.getByRole('menuitem', {name: /^Import at file coordinates/}).click();
        const receipt = page.waitForEvent('dialog');
        await (await exact).setFiles({name:'pin.obj',mimeType:'text/plain',
            buffer: Buffer.from('o Pin\nv 20 3 2\nv 21 3 2\nv 20 4 2\nf 1 2 3\n')});
        assert.equal((await receipt).message(), 'Imported pin: 1 object, 1 triangle.');
    }
    if (process.env.ANIMATION_PROJECT) {
        await selectSubject(page);
        const section = page.getByRole('region', {name:'Animation', exact:true});
        await section.getByRole('button', {name:'Animation', exact:true}).click({timeout:20_000});
        const button = name => section.getByRole('button', {name, exact:true});
        assert.equal(await page.evaluate(() => window.__animation.clip), 'Lift');
        await button('Next key').click();
        await page.waitForFunction(() => window.__animation?.seconds === 1);
        await button('Play').click();
        await page.waitForFunction(() => window.__animation?.playing);
        await page.waitForFunction(() => !window.__animation?.playing && window.__animation?.seconds === 1);
        await button('Previous key').click();
        await page.waitForFunction(() => window.__animation?.seconds === 0.25);
        if (process.env.SCREENSHOT) await page.screenshot({ path: process.env.SCREENSHOT + '.timeline.png' });
    }
    await file.click();
    const returned = await saveProject();
    if (process.env.OUTPUT_PROJECT) await returned.saveAs(process.env.OUTPUT_PROJECT);
    assert.deepEqual(faults, []);
    assert.equal(await page.locator('[role=alert]').count(),0);
    if (process.env.SCREENSHOT) await page.screenshot({ path:process.env.SCREENSHOT });
    console.log('Browser saved and reopened a project', (await readFile(await returned.path())).length);
}

async function exerciseDepth(page) {
    const toggle = page.getByRole('button', {name: 'Toggle depth view'});
    const {width, height} = await page.evaluate(() => ({width: innerWidth, height: innerHeight}));
    const clip = {x: Math.floor(width/2 - height/6), y: Math.floor(height/3),
                  width: Math.floor(height/3), height: Math.floor(height/3)};
    async function verifyFrame(depth) {
        let stats;
        for (let attempt=0; attempt<12; ++attempt) {
            const bytes = await page.screenshot({clip});
            stats = await page.evaluate(async encoded => {
                const image = new Image();
                image.src = 'data:image/png;base64,' + encoded;
                await image.decode();
                const canvas = document.createElement('canvas');
                canvas.width = image.width;
                canvas.height = image.height;
                const ctx = canvas.getContext('2d');
                ctx.drawImage(image, 0, 0);
                const pixels = ctx.getImageData(0, 0, image.width, image.height).data;
                let colored = 0;
                const shades = new Set();
                for (let i=0; i<pixels.length; i+=4) {
                    const r=pixels[i], g=pixels[i+1], b=pixels[i+2];
                    if (Math.max(r,g,b) - Math.min(r,g,b) > 3) ++colored;
                    else shades.add(r);
                }
                return {color: 4*colored/pixels.length, grays: shades.size};
            }, bytes.toString('base64'));
            if (depth ? stats.color < 0.001 && stats.grays >= 12 : stats.color > 0.08) return stats;
            await page.waitForTimeout(200);
        }
        throw Error('Unexpected ' + (depth ? 'depth' : 'lit') + ' image ' + JSON.stringify(stats));
    }
    await verifyFrame(false);
    for (const state of [true, false]) {
        await toggle.click({timeout:20000});
        await page.waitForFunction(pressed => document.querySelector('[aria-label="Toggle depth view"]')
            .getAttribute('aria-pressed') === pressed, String(state), {timeout:10000});
        console.log(state ? 'Depth' : 'Restored light', await verifyFrame(state));
        if (parity) await captureStage(page, state ? 'depth' : 'restored');
    }
}

async function captureStage(page, name) {
    await page.evaluate(async () => {
        await document.fonts.ready;
        for (let i = 0; i < 5; ++i) await new Promise(requestAnimationFrame);
    });
    assert.deepEqual(await page.evaluate(() => [innerWidth, innerHeight]), [1920,1080]);
    assert.equal(await page.evaluate(() => devicePixelRatio), deviceScaleFactor);
    await page.screenshot({ path:resolve(parity, name + '.png'), scale:'css' });
}

// Both fixtures put their subject on the camera axis. Chromium and Electron
// exercise different content sizes, including the desktop default.
async function selectSubject(page) {
    const [x, y] = await page.evaluate(() => [innerWidth / 2, innerHeight / 2]);
    await page.mouse.click(x, y, {delay: 250});
}

async function exerciseImages(page, file) {
    const mode = name => page.getByRole('group', {name:'Editing mode'}).getByRole('button', {name, exact:true}).click();
    page.setDefaultTimeout(30_000);
    await selectSubject(page);
    await mode('Paint');
    const canvas = process.env.PAINT_IMAGES.endsWith('.png');
    await page.getByRole('button', {name:'Texture', exact:true}).waitFor();
    if (process.env.SCREENSHOT) await page.screenshot({path:process.env.SCREENSHOT + '.images.png'});
    if (canvas) await file.click();
    else {
        const button = name => page.getByRole('button', {name, exact:true});
        const width = value => page.waitForFunction(w => window.__paint?.target?.uv_layers?.size[0] === w,
            value, {timeout:20_000});
        await width(64);
        await button('Texture').click();
        await page.getByRole('menuitem', {name:'Custom size...',exact:true}).click();
        const input = page.getByLabel('Longest side',{exact:true});
        await input.fill('137');
        await input.press('Enter');
        await width(137);
        for (const [command, expected] of [['Undo',64],['Redo',137],['Undo',64]]) {
            await button(command).click();
            await width(expected);
        }
        // Export the restored original. The archive is compared channel by
        // channel to the native reference made before the first resize.
        await button('Texture').click();
    }
    const result = receiveFile(page);
    await page.getByRole('menuitem', {name:'Export images...', exact:true}).click();
    const download = await Promise.race([result, page.locator('[role=alert]').waitFor().then(async () => {
        throw Error(await page.locator('[role=alert]').innerText());
    })]);
    assert.equal(download.suggestedFilename(), canvas ? 'paint.png' : 'textures.zip');
    await download.saveAs(process.env.PAINT_IMAGES);
    await mode('Object');
}

async function exerciseTools(page) {
    const button = name => page.getByRole('button', {name, exact:true});
    const mode = name => page.getByRole('group', {name:'Editing mode'}).getByRole('button', {name, exact:true}).click();
    const stage = async name => {
        console.log('Browser reached', name);
        if (process.env.SCREENSHOT) await page.screenshot({path:process.env.SCREENSHOT + '.' + name + '.png'});
    };
    const wait = predicate => page.waitForFunction(predicate, null, {timeout:30_000});
    page.setDefaultTimeout(30_000);
    await selectSubject(page);
    await mode('Sculpt');
    await wait(() => window.__mesh?.faces > 0);
    await stage('sculpt');
    await button('Mask all').click();
    await wait(() => window.__mesh?.masked);
    await button('Clear').click();
    await wait(() => !window.__mesh?.masked);
    const quads = page.getByRole('spinbutton', {name:'Quads value',exact:true});
    await quads.fill('400');
    await quads.press('Enter');
    await page.getByRole('region', {name:'Quad remesh'}).getByRole('checkbox', {name:'Live preview'}).click();
    await wait(() => window.__mesh?.preview?.stage === 'Ready');
    assert.match(await page.evaluate(() => window.__mesh.preview.text), /quads/);
    await stage('preview');
    await button('Apply this result').click();
    await wait(() => window.__mesh?.quads > 0 && !window.__mesh?.preview);
    await stage('applied');
    await mode('Paint');
    await button('Use #d9a441').click();
    await wait(() => document.querySelector('[aria-label="Hex color"]')?.value === '#d9a441');
    await button('Fill layer').click();
    await page.getByRole('menuitem', {name:'With the color',exact:true}).click();
    await button('Undo').click();
    await button('Redo').click();
    await stage('paint');
    await mode('Object');
}


async function exerciseRender(page) {
    await page.getByRole('button', { name: 'Present', exact: true }).click({timeout:20000});
    const button = page.getByRole('button', { name: 'Save picture…', exact: true });
    await button.click({timeout:20000});
    const dialog = page.getByRole('dialog');
    const width = dialog.getByRole('spinbutton', {name:'Width'});
    const height = dialog.getByRole('spinbutton', {name:'Height'});
    const save = dialog.getByRole('button', {name:'Save',exact:true});
    assert.equal(await width.inputValue(),'160');
    assert.equal(await height.inputValue(),'112');
    await width.fill('1024');
    await height.fill('768');
    await save.click();
    await dialog.getByText(/Rendering on this device/).waitFor({timeout:20000});
    await dialog.getByRole('button',{name:'Cancel'}).click();
    await dialog.getByText('Rendering cancelled').waitFor({timeout:20000});
    await width.fill('160');
    await height.fill('112');
    const pending = receiveFile(page);
    await save.click();
    const picture = await pending;
    await picture.saveAs(process.env.OUTPUT_RENDER);
    assert.equal(picture.suggestedFilename(),'picture.png');
    const bytes = await readFile(await picture.path());
    assert.equal(bytes.readUInt32BE(16),160);
    assert.equal(bytes.readUInt32BE(20),112);
    await dialog.waitFor({state:'hidden'});
    console.log('Browser cancelled a render and saved a new picture',bytes.length);
}

// Use an odd width to exercise readback padding. No compositor screenshot
// can provide a clear background, linear half floats or independent size.
async function exerciseViewport(page) {
    const present = page.getByRole('button', {name:'Present',exact:true});
    await present.click();
    const choice = page.getByRole('group', {name:'Renderer'}).getByRole('button',{name:'Viewport',exact:true});
    assert.ok(await choice.isEnabled());
    assert.equal(await choice.getAttribute('aria-pressed'),'true');
    const open = page.getByRole('button', {name:'Save picture…',exact:true});
    const dialog = page.getByRole('dialog');
    const width = dialog.getByRole('spinbutton', {name:'Width'});
    const height = dialog.getByRole('spinbutton', {name:'Height'});
    const save = dialog.getByRole('button',{name:'Save',exact:true});
    const alpha = dialog.getByRole('checkbox',{name:/Transparent background/});
    await open.click();
    await width.fill('355');
    await height.fill('221');
    await alpha.check();
    await save.click();
    await dialog.getByText(/Rendering on this device [1-9]/).waitFor({timeout:30000});
    await dialog.getByRole('button',{name:'Cancel'}).click();
    await dialog.getByText('Rendering cancelled').waitFor({timeout:20000});
    for (const [name,transparent] of [['cutout.png',true],['studio.png',false],['studio.exr',false]]) {
        if (!transparent) await open.click();
        await dialog.getByRole('textbox').fill(name);
        await width.fill('341');
        await height.fill('195');
        await alpha.setChecked(transparent);
        const pending = receiveFile(page);
        await save.click();
        const picture = await Promise.race([pending,dialog.getByRole('alert').waitFor().then(async () => {
            throw Error(await dialog.getByRole('alert').innerText());
        })]);
        assert.equal(picture.suggestedFilename(),name);
        if (process.env.SCREENSHOT) await picture.saveAs(process.env.SCREENSHOT + '.' + name);
        const bytes = await readFile(await picture.path());
        await dialog.waitFor({state:'hidden'});
        if (name.endsWith('.exr')) {
            assert.equal(bytes.readUInt32LE(0),20000630);
            assert.ok(bytes.length > 4000);
            console.log('Linear viewport picture',bytes.length);
            continue;
        }
        assert.equal(bytes.readUInt32BE(16),341);
        assert.equal(bytes.readUInt32BE(20),195);
        const stats = await page.evaluate(async data => {
            const image = new Image();
            image.src = 'data:image/png;base64,' + data;
            await image.decode();
            const c = document.createElement('canvas');
            c.width = image.width; c.height = image.height;
            const ctx = c.getContext('2d');
            ctx.drawImage(image,0,0);
            const rgba = ctx.getImageData(0,0,c.width,c.height).data;
            let clear = 0, solid = 0, edges = 0;
            const colors = new Set();
            for (let i=0; i<rgba.length; i+=4) {
                if (rgba[i+3] === 255) {
                    solid++;
                    colors.add(rgba[i] * 65536 + rgba[i+1]*256 + rgba[i+2]);
                } else if (rgba[i+3] === 0) clear++;
                else edges++;
            }
            return {clear,solid,edges,colors:colors.size};
        },bytes.toString('base64'));
        console.log('Saved viewport',name,stats);
        assert.ok(stats.solid>250 && stats.colors>100);
        if (transparent) assert.ok(stats.clear>500 && stats.edges>30);
        else assert.equal(stats.solid,341*195);
    }
    await present.click();
}
