// #98: reconcile reported consistent-ungated while molecule-web
// was completely absent (2026-12-16 noon incident). Promoted /
// ungated state + missing or unhealthy web container must be
// needsOperator, never consistent.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { checkWebContainer } from '../sidecar.mjs';

const scWith = (container) => ({
  cfg: { projectName: 'molecule', service: 'molecule-web' },
  docker: { findAppContainer: async () => container },
});

test('missing web container is not ok', async () => {
  const r = await checkWebContainer(scWith(null));
  assert.equal(r.ok, false);
  assert.match(r.reason, /web container missing/);
});

test('stopped web container is not ok', async () => {
  const r = await checkWebContainer(scWith({
    Id: 'abc', State: { Running: false, Status: 'exited' },
  }));
  assert.equal(r.ok, false);
  assert.match(r.reason, /not running/);
});

test('unhealthy web container is not ok', async () => {
  const r = await checkWebContainer(scWith({
    Id: 'abc', State: { Running: true, Health: { Status: 'unhealthy' } },
  }));
  assert.equal(r.ok, false);
  assert.match(r.reason, /health is unhealthy/);
});

test('running healthy web container is ok', async () => {
  const r = await checkWebContainer(scWith({
    Id: 'abc', State: { Running: true, Health: { Status: 'healthy' } },
  }));
  assert.equal(r.ok, true);
  assert.equal(r.containerId, 'abc');
});

test('docker error is unproven, not ok', async () => {
  const sc = {
    cfg: { projectName: 'molecule', service: 'molecule-web' },
    docker: { findAppContainer: async () => { throw new Error('socket gone'); } },
  };
  const r = await checkWebContainer(sc);
  assert.equal(r.ok, false);
  assert.match(r.reason, /unproven/);
});
