import { defineConfig, type Plugin } from 'vite';
import { createHash } from 'node:crypto';
import { svelte } from '@sveltejs/vite-plugin-svelte';
import tailwindcss from '@tailwindcss/vite';
import path from 'path';

// The native CEF host opens one embedded data URL. Bind its policy to
// exactly the generated module, including the final newline.
function cefDocument(): Plugin {
    return {
        name: 'pentimento-cef-document',
        apply: 'build',
        enforce: 'post',
        generateBundle(_, bundle) {
            const page = bundle['index.html'];
            const script = bundle['assets/index.js'];
            const style = bundle['assets/index.css'];
            if (page?.type !== 'asset' || script?.type !== 'chunk' || style?.type !== 'asset') {
                this.error('CEF requires one entry module, stylesheet and document');
            }
            const html = String(page.source);
            const js = script.code.replace(/\r\n?/g, '\n');
            const css = String(style.source);
            const entry = '<script type="module" crossorigin src="./assets/index.js"></script>';
            const sheet = '<link rel="stylesheet" crossorigin href="./assets/index.css">';
            if (!html.includes(entry) || !html.includes(sheet) || !html.includes('script-src __CEF_ENTRY__;') ||
                /<\/script/i.test(js) || /<\/style/i.test(css) ||
                script.imports.length || script.dynamicImports.length) {
                this.error('Cannot embed the CEF controls into a single local document');
            }
            const digest = createHash('sha256').update(js).digest('base64');
            page.source = html
                .replace('script-src __CEF_ENTRY__;', `script-src 'sha256-${digest}';`)
                .replace(sheet, () => `<style>${css}</style>`)
                .replace(entry, () => `<script type="module">${js}</script>`);
            delete bundle['assets/index.js'];
            delete bundle['assets/index.css'];
        },
    };
}

export default defineConfig(({ mode }) => ({
    plugins: [
        svelte(),
        tailwindcss(),
        mode === 'cef' && cefDocument(),
        {
            name: 'pentimento-browser-dependencies',
            apply: 'build',
            generateBundle(_, bundle) {
                if (mode !== 'browser') return;
                // Use modules from the actual output chunks. Tailwind also
                // contributes generated CSS without a JavaScript import.
                const packages = new Set(['node_modules/tailwindcss']);
                for (const part of Object.values(bundle)) {
                    if (part.type !== 'chunk') continue;
                    for (const id of Object.keys(part.modules)) {
                        const relative = path.relative(process.cwd(), id).replaceAll('\\', '/');
                        const match = relative.match(/^(node_modules\/(?:.*\/node_modules\/)?(?:@[^/]+\/)?[^/]+)/);
                        if (match) packages.add(match[1]);
                    }
                }
                this.emitFile({
                    type: 'asset', fileName: 'ui-packages.json',
                    source: JSON.stringify([...packages].sort()),
                });
            },
        },
        {
            name: 'pentimento-local-content',
            apply: 'build',
            transformIndexHtml() {
                const scripts = mode === 'cef' ? '__CEF_ENTRY__' : "'self' 'wasm-unsafe-eval'";
                const content = [
                    "default-src 'none'", "base-uri 'none'", "form-action 'none'",
                    `script-src ${scripts}`, "connect-src 'self'", "worker-src 'self' blob:",
                    "img-src 'self' blob: data:", "font-src 'self' data:",
                    "style-src 'self' 'unsafe-inline'",
                ].join('; ');
                return [{tag: 'meta', attrs: {'http-equiv': 'Content-Security-Policy', content},
                    injectTo: 'head-prepend'}];
            },
        },
    ],
    root: './ui',
    // CEF embeds the native controls and runs the scene in the desktop process.
    publicDir: mode === 'cef' ? false : '../dist/wasm-public',
    // Use relative paths for assets (required for Electron file:// protocol)
    base: './',
    build: {
        // A CEF rebuild must not erase the Electron host's WASM files.
        outDir: mode === 'cef' ? '../dist/cef-ui' : '../dist/ui',
        emptyOutDir: true,
        rollupOptions: {
            output: {
                entryFileNames: 'assets/[name].js',
                chunkFileNames: 'assets/[name].js',
                assetFileNames: 'assets/[name].[ext]',
            },
        },
    },
    resolve: {
        alias: {
            '$lib': path.resolve('./ui/src/lib'),
        },
    },
    server: {
        port: 5173,
        strictPort: true,
        fs: {
            // Allow serving files from dist/wasm during development
            allow: ['..'],
        },
    },
}));
