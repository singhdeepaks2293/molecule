// Live e0168488: candidate built, gate+drain+old-stop, then .env
// temp chown to exact operator EPERM despite Compose cap_add
// CHOWN (non-root user: exec clears effective caps), and rollback
// env rewrite failed the same way leaving web down. Fixes pinned
// here: ambient-CAP_CHOWN entrypoint, pre-gate env write probe,
// previous-restart fallback when env already points at deployed.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { probeEnvWrite } from '../lib/envfile.mjs';
import { UpdateOrchestrator } from '../lib/orchestrator.mjs';
import { commitTag } from '../lib/retention.mjs';

const repo = path.join(path.dirname(fileURLToPath(import.meta.url)), '..', '..', '..');
const tmp = () => fs.mkdtempSync(path.join(os.tmpdir(), 'updater-chown-'));
const DEPLOYED = 'a'.repeat(40);
const DEPLOYED_ID = 'sha256:' + 'b'.repeat(64);

test('env write probe: real temp chown to operator:gid 0640, cleaned up', () => {
  const dir = tmp();
  const envPath = path.join(dir, '.env');
  fs.writeFileSync(envPath, 'MOLECULE_IMAGE=x\n');
  const operatorUid = process.getuid() === 0 ? 1000 : process.getuid();
  const gid = process.getgid();
  const r = probeEnvWrite(envPath, { operatorUid, gid });
  assert.equal(r.uid, operatorUid);
  assert.equal(r.gid, gid);
  assert.equal(r.mode, 0o640);
  assert.deepEqual(fs.readdirSync(dir), ['.env'], 'probe temp removed, .env untouched');
  assert.equal(fs.readFileSync(envPath, 'utf8'), 'MOLECULE_IMAGE=x\n');
});

test('env write probe failure refuses before build/gate, no temp left', () => {
  const dir = tmp();
  // Unwritable/missing project dir: probe cannot create+chown temp.
  assert.throws(
    () => probeEnvWrite(path.join(dir, 'missing', '.env'),
      { operatorUid: 1000, gid: process.getgid() }),
    /env write probe failed.*refusing before build\/gate/s);
  assert.throws(
    () => probeEnvWrite(path.join(dir, '.env'), { operatorUid: null }),
    /exact operator uid required/);
  assert.deepEqual(fs.readdirSync(dir), []);
});

test('entrypoint/compose/dockerfile: ambient CHOWN drop, no user pin', () => {
  const entry = fs.readFileSync(path.join(repo, 'scripts/updater/entrypoint.sh'), 'utf8');
  assert.match(entry, /--reuid=10003 --regid=10003/);
  assert.match(entry, /--inh-caps=\+chown --ambient-caps=\+chown/);
  assert.match(entry, /--nnp/);
  assert.doesNotMatch(entry, /--bounding-set/, 'bounding drop needs CAP_SETPCAP, not granted');
  const compose = fs.readFileSync(path.join(repo, 'docker-compose.web.yml'), 'utf8');
  const updater = compose.slice(compose.indexOf('molecule-updater:'));
  assert.match(updater, /cap_add: \[SETUID, SETGID, CHOWN\]/);
  assert.doesNotMatch(updater, /^\s+user: "10003:10003"/m,
    'non-root user pin clears effective CHOWN (live e0168488)');
  const dockerfile = fs.readFileSync(path.join(repo, 'Dockerfile.updater'), 'utf8');
  assert.match(dockerfile, /util-linux/);
  assert.match(dockerfile, /ENTRYPOINT \["\/opt\/updater\/entrypoint\.sh"\]/);
  assert.doesNotMatch(dockerfile, /^USER molecule-updater/m);
});

function fallbackOrchestrator(envContent) {
  const dir = tmp();
  fs.writeFileSync(path.join(dir, '.env'), envContent);
  const orch = Object.create(UpdateOrchestrator.prototype);
  const observations = [];
  orch.cfg = { projectDirectory: dir, operatorUid: null, expectedRpcGid: process.getgid(),
    projectName: 'mol', service: 'molecule-web' };
  orch.journal = { observation: (action, data) => observations.push({ action, ...data }) };
  orch.docker = {
    imageIdOf: async (ref) => (ref === commitTag(DEPLOYED) ? DEPLOYED_ID : null),
    findAppContainer: async () => orch.container,
  };
  orch.liveLog = { push: () => {} };
  orch.gate = { gatePresent: () => false };
  orch.clock = () => new Date();
  orch.needsOperator = false;
  orch.act = async (action, operationId, params, fn) => fn();
  return { orch, observations, dir };
}

test('rollback env rewrite failure + env already previous+maintenance0: restart anyway', async () => {
  const { orch, observations } = fallbackOrchestrator(
    `MOLECULE_IMAGE=${commitTag(DEPLOYED)}\nMOLECULE_START_MAINTENANCE=0\n`);
  // operatorUid null forces updateEnvCas to throw (stand-in for
  // chown EPERM); env already points at deployed, so no throw.
  const r = await orch.setPreviousEnvOrFallback('op1',
    { commit: DEPLOYED, imageId: DEPLOYED_ID }, commitTag(DEPLOYED), 'env-set-previous');
  assert.equal(r.fallback, true);
  assert.equal(r.maintenance, '0');
  assert.equal(orch.needsOperator, true);
  assert.ok(observations.some((o) => o.action === 'env-rewrite-failed-previous-fallback' &&
    o.pointsAtDeployed === true));
});

test('rollback env rewrite failure + env points at candidate: refuse, never up wrong image', async () => {
  const { orch } = fallbackOrchestrator(
    `MOLECULE_IMAGE=${commitTag('c'.repeat(40))}\nMOLECULE_START_MAINTENANCE=1\n`);
  await assert.rejects(
    orch.setPreviousEnvOrFallback('op1',
      { commit: DEPLOYED, imageId: DEPLOYED_ID }, commitTag(DEPLOYED), 'env-set-previous'),
    /exact operator uid required/);
});

test('ungated restart: already previous+maintenance0+gate absent verifies in place', async () => {
  const { orch, observations } = fallbackOrchestrator(
    `MOLECULE_IMAGE=${commitTag(DEPLOYED)}\nMOLECULE_START_MAINTENANCE=0\n`);
  orch.container = {
    Id: 'prev-1', Image: DEPLOYED_ID,
    State: { StartedAt: '2026-12-07T20:43:00Z', Running: true },
    Config: { Env: ['MOLECULE_START_MAINTENANCE=0'] },
  };
  orch.pollHealth = async () => ({ passed: true });
  const r = await orch.ungatedRestartPrevious('op1', { commit: DEPLOYED, imageId: DEPLOYED_ID });
  assert.deepEqual(r, { ok: true, alreadyUngated: true });
  assert.ok(observations.some((o) => o.action === 'rollback-ungated-already-ungated'));
});
