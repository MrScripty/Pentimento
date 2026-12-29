import { BrowserSession, loadCopy, storeProject } from './browser-recovery.ts';
import type { StoredEntry } from './browser-recovery.ts';

/** Files selected by the user stay in this browser. Only the byte buffers cross into Rust. */
type Engine = {
    default(): Promise<unknown>;
    render_progress(): number;
    cancel_render(): void;
    browser_file(action: string, name: string, data: Uint8Array, companions?: Map<string, Uint8Array>): Promise<Uint8Array | string | boolean | undefined>;
};
let engine: Engine | undefined;
let busy = false;
const session = new BrowserSession();

export function browserHost(): boolean {
    return import.meta.env?.MODE === 'browser' || '__ELECTRON__' in window ||
        '__TAURI__' in window || '__TAURI_INTERNALS__' in window;
}

export async function startBrowser(): Promise<void> {
    const canvas = document.querySelector<HTMLCanvasElement>('#bevy-canvas')!;
    canvas.style.display = 'block';
    if (!document.createElement('canvas').getContext('webgl2')) {
        throw new Error('Pentimento needs a browser with WebGL 2 enabled.');
    }
    const path = new URL('./wasm/pentimento_wasm.js', document.baseURI).href;
    const module: Engine = await import(/* @vite-ignore */ path);
    await module.default();
    engine = module;
    session.replace("Untitled");
    console.info("Pentimento: WASM loaded!");
}

function download(bytes: Uint8Array, name: string) {
    const link = document.createElement('a');
    const url = URL.createObjectURL(new Blob([bytes.slice()]));
    link.href = url;
    link.download = name;
    link.click();
    setTimeout(() => URL.revokeObjectURL(url), 60_000);
}

function choose(accept: string, multiple = false): Promise<File[]> {
    return new Promise(resolve => {
        const input = document.createElement('input');
        input.type = 'file';
        input.accept = accept;
        input.multiple = multiple;
        input.onchange = () => resolve(Array.from(input.files ?? []));
        input.oncancel = () => resolve([]);
        input.click();
    });
}

export function cancelBrowserRender(): void {
    engine?.cancel_render();
}

export async function browserRender(
    name: string, width: number, height: number, transparent: boolean,
    progress: (value: number) => void,
): Promise<void> {
    if (!engine || busy) throw new Error('Wait for the editor to finish its current operation.');
    if (!/^[^/\\]+\.(png|exr)$/i.test(name)) throw new Error('Choose a download name ending in .png or .exr.');
    busy = true;
    const module = engine;
    let frame: number;
    function update() {
        progress(module.render_progress());
        frame = requestAnimationFrame(update);
    }
    frame = requestAnimationFrame(update);
    try {
        const request = JSON.stringify({ path: name, width, height, transparent, replace: false });
        const data = await module.browser_file('Render', name, new TextEncoder().encode(request));
        if (!(data instanceof Uint8Array)) throw new Error('The renderer did not return a picture.');
        download(data, name);
    } finally {
        cancelAnimationFrame(frame);
        busy = false;
    }
}

export function newBrowserProject() {
    session.replace('Untitled');
}

export async function restoreBrowserProject(entry: StoredEntry) {
    if (!engine || busy) throw new Error('Wait for the editor to finish its current operation.');
    busy = true;
    try {
        const copy = await loadCopy(entry.id);
        if (!copy || copy.created !== entry.created) throw new Error('This copy changed. Refresh the list and try again.');
        await engine.browser_file('Recover', '', copy.bytes);
        session.replace(copy.name ?? 'Recovered project', true);
    } finally {
        busy = false;
    }
}

async function saveBrowserProject(module: Engine, autosave: boolean) {
    const {id, name} = session;
    const bytes = await module.browser_file(autosave ? 'Autosave' : 'Save', '', new Uint8Array());
    if (!(bytes instanceof Uint8Array)) throw new Error('The editor did not return a project.');
    if (autosave) return storeProject(id, 'autosave', name, bytes);

    // A download request does not confirm a disk write. Keep a committed
    // browser copy too. Storage denial must never prevent a download.
    try {
        await storeProject(id, 'save', name, bytes);
        const dirty = await module.browser_file('SaveComplete', '', new Uint8Array());
        if (id === session.id) session.confirm(dirty !== false);
    } catch (error) {
        throw new Error('Download requested. The local save could not be confirmed. Check the downloaded file before closing. ' + error);
    } finally {
        download(bytes, 'project.pentimento');
    }
}

export async function browserAction(action: string, light = 0): Promise<void> {
    if (!engine || busy) throw new Error('Wait for the editor to finish its current operation.');
    busy = true;
    try {
        if (action === 'Surroundings' || action === 'LightPicture') {
            const sky = action === 'Surroundings';
            const [file] = await choose(sky ? '.hdr,.exr' : '.png,.jpg,.jpeg,.webp,.tga,.bmp');
            if (file) {
                const bytes = new Uint8Array(await file.arrayBuffer());
                await engine.browser_file(sky ? action : `LightPicture/${light}`, file.name, bytes);
                session.confirm(true);
            }
        } else if (action === 'Open' || action === 'Import' || action === 'ImportAtSource') {
            const model = action !== 'Open';
            const selected = await choose(model
                ? '.glb,.gltf,.obj,.ply,.stl,.mtl,.bin,.png,.jpg,.jpeg,.webp,.tga,.bmp'
                : '.pentimento', model);
            if (!selected.length) return;
            const roots = model ? selected.filter(file => /\.(glb|gltf|obj|ply|stl)$/i.test(file.name)) : selected;
            if (roots.length !== 1) throw new Error('Select one model together with its materials, textures and buffers.');
            const [file] = roots;
            const companions = new Map<string, Uint8Array>();
            for (const item of selected) {
                if (item === file) continue;
                if (companions.has(item.name)) throw new Error(`Choose one file named ${item.name}.`);
                companions.set(item.name, new Uint8Array(await item.arrayBuffer()));
            }
            const data = new Uint8Array(await file.arrayBuffer());
            if (action === 'Open' && !confirm('Replace this project and discard its unsaved changes and history?')) return;
            const result = await engine.browser_file(action, file.name, data, companions);
            if (model) session.confirm(true);
            else session.replace(file.name);
            if (typeof result === 'string' && result) alert(result);
        } else if (action === 'Save' || action === 'Autosave') {
            await saveBrowserProject(engine, action === 'Autosave');
        } else if (action === 'ExportImages') {
            const data = await engine.browser_file(action, '', new Uint8Array());
            if (!(data instanceof Uint8Array)) throw new Error('The editor did not return any paint images.');
            download(data, data[0] === 0x89 ? 'paint.png' : 'textures.zip');
        } else if (action === 'Export') {
            const data = await engine.browser_file('Export', '', new Uint8Array());
            if (!(data instanceof Uint8Array)) throw new Error('The editor did not return a model.');
            download(data, 'model.glb');
        } else {
            throw new Error(`${action} needs the desktop editor.`);
        }
    } finally {
        busy = false;
    }
}

export function startAutosave(report: (message: string) => void) {
    return session.watch(
        async () => {
            if (!engine || busy) return undefined;
            const result = await engine.browser_file('Changes', '', new Uint8Array());
            return typeof result === 'boolean' ? result : undefined;
        },
        async () => {
            if (busy) return false;
            await browserAction('Autosave');
            return true;
        },
        report,
    );
}
