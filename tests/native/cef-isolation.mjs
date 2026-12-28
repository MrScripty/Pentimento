// Linux CEF qualification. Read only the descendants of this test's app.
// Compare against the host because a container may already apply seccomp.
import assert from 'node:assert/strict';
import { readFileSync, readdirSync } from 'node:fs';
import { join } from 'node:path';

function fields(status) {
    const entries = status.split('\n').map(line => line.split(/:\s*/, 2));
    const values = Object.fromEntries(entries);
    return {
        namespaces: values.NSpid?.trim().split(/\s+/).length,
        capabilities: values.CapEff,
        no_new_privileges: Number(values.NoNewPrivs),
        seccomp: Number(values.Seccomp),
        filters: Number(values.Seccomp_filters),
    };
}

export function assertRendererIsolation(hostStatus, rendererStatus, args) {
    const host = fields(hostStatus);
    const renderer = fields(rendererStatus);
    assert.ok(!args.some(arg => /^--(?:no-sandbox|disable-(?:seccomp-filter-sandbox|namespace-sandbox))(?:=|$)/.test(arg)),
        'CEF renderer has a sandbox bypass flag');
    assert.ok(renderer.namespaces > host.namespaces, 'Renderer must be inside a separate PID namespace');
    assert.match(renderer.capabilities ?? '', /^0+$/, 'Renderer must have no effective capabilities');
    assert.equal(renderer.no_new_privileges, 1, 'Renderer may acquire new privileges');
    assert.equal(renderer.seccomp, 2, 'Renderer lacks a seccomp filter');
    assert.ok(renderer.filters > host.filters, 'Renderer has no additional seccomp filter');
    return renderer;
}

function read(pid, name) {
    return readFileSync(join('/proc', String(pid), name), 'utf8');
}

// CEF forks renderers from a zygote. On Linux they can retain the zygote's
// argv. Chromium identifies the host process IDs through its browser endpoint.
export async function rendererIsolation(browser, pid) {
    const session = await browser.newBrowserCDPSession();
    let processInfo;
    try {
        ({ processInfo } = await session.send('SystemInfo.getProcessInfo'));
    } finally {
        await session.detach();
    }
    const ids = new Set(processInfo.filter(p => p.type === 'renderer').map(p => p.id));
    const host = read(pid, 'status');
    const renderers = [];
    const descendants = new Set([pid]);
    for (const child of descendants) {
        try {
            const args = read(child, 'cmdline').split('\0');
            if (ids.has(child) || args.includes('--type=renderer')) {
                const evidence = assertRendererIsolation(host, read(child, 'status'), args);
                renderers.push({ pid: child, ...evidence });
            }
            for (const tid of readdirSync(`/proc/${child}/task`)) {
                const children = read(child, `task/${tid}/children`);
                for (const id of children.match(/\d+/g) ?? []) descendants.add(Number(id));
            }
        } catch (error) {
            // Short-lived Chromium workers can finish while enumerating them.
            if (error.code !== 'ENOENT' && error.code !== 'ESRCH') throw error;
        }
    }
    assert.ok(renderers.length > 0, 'Could not verify isolation of a running CEF renderer');
    for (const id of ids) {
        assert.ok(renderers.some(r => r.pid === id), `Could not verify Chromium renderer ${id} in the app's process tree`);
    }
    return { renderers };
}
