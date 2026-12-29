import './styles/global.css';
import App from './App.svelte';
import { setupInputLayout } from '$lib/layout';
import { mount, unmount } from 'svelte';
import { bridge, setupAutoMarkDirty } from '$lib/bridge';

import { browserHost, startBrowser, startAutosave } from '$lib/browser-files';
import { files } from '$lib/files.svelte';

async function boot() {
    if (browserHost()) {
        try {
            await startBrowser();
        } catch (error) {
            console.error('Pentimento startup failed', String(error));
            const message = document.createElement('p');
            message.setAttribute('role', 'alert');
            message.style.cssText = 'background:#202124;color:white;padding:20px;position:relative';
            message.textContent = String(error);
            document.body.appendChild(message);
            return;
        }
    }
    const stop = browserHost() ? startAutosave(message => files.notice = message) : undefined;
    const app = mount(App, {
        target: document.getElementById('app')!,
    });

    // Auto-mark UI as dirty when DOM changes
    const teardownAutoMarkDirty = setupAutoMarkDirty();
    const teardownInputLayout = setupInputLayout(document.getElementById('app')!);

    if (import.meta.hot) {
        import.meta.hot.dispose(() => {
            stop?.();
            teardownAutoMarkDirty();
            teardownInputLayout();
            bridge.dispose();
            void unmount(app);
        });
    }

}

void boot();
