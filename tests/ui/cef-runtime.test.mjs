import { createHash } from 'node:crypto';
import test from 'node:test';
import assert from 'node:assert/strict';
import { cpSync, mkdtempSync, mkdirSync, readFileSync, writeFileSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { cefRuntimeDirectory, lockedCefBinding } from '../../scripts/cef-runtime.mjs';

const binding = '154.5.0+154.0.34';
const resources = ['libcef.so', 'icudtl.dat', 'resources.pak', 'chrome_100_percent.pak', 'chrome_200_percent.pak', 'locales/en-US.pak'];
const digest = createHash('sha256').update('fixture').digest('hex');
const pin = {
    name: 'cef_binary_154.0.34+g14c5a08+chromium-154.0.8037.98_linux64_minimal.tar.bz2',
    sha1: 'fake-archive-digest',
    files: Object.fromEntries(resources.map(name => [name, digest])),
};
function fixture(t, version = '154.0.34') {
    const directory = mkdtempSync(join(tmpdir(), 'pentimento-cef-runtime-'));
    t.after(() => rmSync(directory, { recursive: true, force: true }));
    writeFileSync(join(directory, 'archive.json'), JSON.stringify({
        name: `cef_binary_${version}+g14c5a08+chromium-154.0.8037.98_linux64_minimal.tar.bz2`,
        type: 'minimal',
        sha1: pin.sha1,
    }));
    mkdirSync(join(directory, 'locales'));
    for (const file of resources) {
        writeFileSync(join(directory, file), 'fixture');
    }
    return directory;
}

test('CEF runtime resolves only matching packaged resources beside the executable', t => {
    const directory = fixture(t);
    assert.equal(cefRuntimeDirectory(directory, binding, pin), directory);
});

test('CEF runtime is put beside the executable if Cargo left it in the build folder', t => {
    const directory = mkdtempSync(join(tmpdir(), 'pentimento-cef-layout-'));
    t.after(() => rmSync(directory, { recursive: true, force: true }));
    const nested = join(directory, 'build');
    cpSync(fixture(t), nested, { recursive: true });
    assert.equal(cefRuntimeDirectory(directory, binding, pin), directory);
    assert.equal(readFileSync(join(directory, 'locales/en-US.pak'), 'utf8'), 'fixture');
    // The files of an earlier version give way to the ones that belong to the binding.
    rmSync(join(directory, 'libcef.so'));
    writeFileSync(join(directory, 'libcef.so'), 'earlier');
    assert.equal(cefRuntimeDirectory(directory, binding, pin), directory);
    assert.equal(readFileSync(join(directory, 'libcef.so'), 'utf8'), 'fixture');
    rmSync(directory, { recursive: true, force: true });
    cpSync(fixture(t, '154.0.35'), nested, { recursive: true });
    assert.throws(() => cefRuntimeDirectory(directory, binding, pin), /does not match/);
    assert.throws(() => readFileSync(join(directory, 'libcef.so')), /ENOENT/);
});

test('CEF runtime rejects older and newer archives rather than selecting a stale cache', t => {
    for (const version of ['143.0.14', '154.0.35']) {
        assert.throws(() => cefRuntimeDirectory(fixture(t, version), binding, pin), /does not match/);
    }
});

test('CEF runtime rejects missing resources and malformed metadata', t => {
    const directory = fixture(t);
    rmSync(join(directory, 'resources.pak'));
    assert.throws(() => cefRuntimeDirectory(directory, binding, pin), /ENOENT/);
    assert.throws(() => cefRuntimeDirectory(directory, '154.5.0'), /must identify/);
    writeFileSync(join(directory, 'archive.json'), '{}');
    assert.throws(() => cefRuntimeDirectory(directory, binding, pin), /does not match/);
});


test('CEF runtime version comes from exactly one generated lock entry', () => {
    const lock = '[[package]]\nname = "cef-dll-sys"\nversion = "154.5.0+154.0.34"\n';
    assert.equal(lockedCefBinding(lock), binding);
    assert.throws(() => lockedCefBinding(''), /Expected one/);
    assert.throws(() => lockedCefBinding(lock + lock), /Expected one/);
});

test('CEF rejects a substituted archive, modified library or altered translation', t => {
    assert.throws(() => cefRuntimeDirectory(fixture(t), binding), /reviewed archive/);
    for (const path of ['libcef.so', 'locales/en-US.pak']) {
        const directory = fixture(t);
        writeFileSync(join(directory, path), 'altered');
        assert.throws(() => cefRuntimeDirectory(directory, binding, pin), /SHA-256/);
    }
    const directory = fixture(t);
    writeFileSync(join(directory, 'locales/unlisted.pak'), 'extra');
    assert.throws(() => cefRuntimeDirectory(directory, binding, pin), /Unexpected CEF locale/);
});
