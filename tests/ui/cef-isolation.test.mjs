import test from 'node:test';
import assert from 'node:assert/strict';
import { assertRendererIsolation } from '../native/cef-isolation.mjs';

const host = 'NSpid:\t421 35\nSeccomp_filters:\t1\n';
const renderer = `NSpid: 481 62 8
CapEff: 0000000000000000
NoNewPrivs: 1
Seccomp: 2
Seccomp_filters: 2
`;

test('CEF isolation requires process-level proof beyond any existing host sandbox', () => {
    assert.equal(assertRendererIsolation(host, renderer, []).filters, 2);
    for (const [field, value] of Object.entries({
        NSpid: '481 62', CapEff: '00001', NoNewPrivs: '0', Seccomp: '0', Seccomp_filters: '1',
    })) {
        const modified = renderer.replace(new RegExp(`^${field}: .*$`, 'm'), `${field}: ${value}`);
        assert.throws(() => assertRendererIsolation(host, modified, []), /Renderer/);
    }
    for (const flag of ['--no-sandbox', '--disable-seccomp-filter-sandbox', '--disable-namespace-sandbox=true']) {
        assert.throws(() => assertRendererIsolation(host, renderer, [flag]), /sandbox bypass/);
    }
});
