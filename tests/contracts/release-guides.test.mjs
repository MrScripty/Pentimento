import test from 'node:test';
import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';

test('guides that ship with the SDK and editors refer only to files beside them', () => {
  const check = spawnSync('python3', ['-B', 'scripts/release_guides.py'], { encoding: 'utf8' });
  assert.equal(check.status, 0, check.stderr);
});
