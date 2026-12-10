// #80 reviewer round 2 (ChatGPT + Qwen re-audit of 8ea0808):
// helper restart policy/terminal exit, bootstrap proof fail-closed,
// helperRunning three-state, needsOperator origin tracking,
// cancel-stuck gate-absent reattest + web no-early-return,
// createReplacement per-attempt cap, ownContainer previous suffix,
// configIdentity base-image env subtraction.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import {
  SelfSwapMachine, SelfSwapStarter, writeSelfSwapState, configHash, configIdentity,
  replacementSpec, helperSpec, HELPER_RESTART_POLICY, armHelperRestartPolicy,
  disarmHelperRestartPolicy,
} from '../lib/selfswap.mjs';
import { Journal } from '../lib/journal.mjs';
import { commitTag } from '../lib/retention.mjs';
import {
  selfSwapHelperState, relaunchInterruptedSelfSwap,
  maybeAutoClearSelfSwapOperatorRecovery, bootstrapPromoted, createHttpServer,
  clearInMemoryNeedsOperatorAfterSelfSwapClear, reconcileOnStartup,
} from '../sidecar.mjs';

const CAND = 'c'.repeat(40); const OLD = 'a'.repeat(40);
const tmp = () => fs.mkdtempSync(path.join(os.tmpdir(), 'reviewer-r2-'));
const here = path.dirname(fileURLToPath(import.meta.url));

test('helper restart unless-stopped + terminal disarm/exit 0 (no loop)', async () => {
  const spec = helperSpec({ candidateImageId: 'sha256:cand', operationId: 'op-12345678',
    journalVolume: 'v', projectDirectory: '/srv/molecule' });
  // unless-stopped resumes after daemon/host restart even with no
  // sidecar alive; the terminal disarm below prevents the loop.
  assert.deepEqual(spec.HostConfig.RestartPolicy, { Name: 'unless-stopped' });
  assert.deepEqual(HELPER_RESTART_POLICY, { Name: 'unless-stopped' });
  // Adopted old helper (RestartPolicy=no) is armed before restart;
  // terminal exit disarms to 'no'.
  const updates = [];
  let policy = { Name: 'no' };
  const docker = { updateRestartPolicy: async (id, p) => { updates.push([id, p]); policy = p; },
    inspectContainer: async (id) => ({ Id: id, HostConfig: { RestartPolicy: policy } }) };
  assert.equal((await armHelperRestartPolicy(docker, 'helper1')).armed, true);
  assert.equal((await disarmHelperRestartPolicy(docker, 'helper1')).disarmed, true);
  assert.deepEqual(updates, [['helper1', { Name: 'unless-stopped' }],
    ['helper1', { Name: 'no' }]]);
  // Helper entrypoint: every terminal phase (incl.
  // operator-recovery) disarms then exits 0; exceptions exit 1
  // bounded by the attempt counter, then disarm.
  const src = fs.readFileSync(path.join(here, '..', 'selfswap-helper.mjs'), 'utf8');
  assert.match(src, /SELFSWAP_TERMINAL_PHASES\.includes\(state\.phase\)/);
  assert.match(src, /await disarm\(\);\s*process\.exit\(0\)/);
  assert.match(src, /HELPER_MAX_EXCEPTION_ATTEMPTS/);
  // Machine on a terminal operator-recovery state returns it
  // immediately (the exit-0 path), never re-runs mutations.
  const dir = tmp();
  writeSelfSwapState(dir, { operationId: 'op1', phase: 'operator-recovery',
    needsOperator: true, error: 'ambiguous', logTail: [] });
  const machine = new SelfSwapMachine({ docker: {}, journalDir: dir, pollMs: 1 });
  assert.equal((await machine.run()).phase, 'operator-recovery');
});

function bootstrapSc(dir, mutate = () => {}) {
  const journal = new Journal(path.join(dir, 'j.jsonl')); journal.load();
  fs.writeFileSync(path.join(dir, '.env'),
    `MOLECULE_IMAGE=${commitTag(CAND)}\nMOLECULE_START_MAINTENANCE=0\n`);
  const calls = [];
  const sc = {
    cfg: { journalDir: dir, projectName: 'molecule', service: 'molecule-web',
      projectDirectory: dir },
    journal, journalError: null, needsOperator: true,
    gate: { gatePresent: () => false,
      readAttestation: () => ({ attestationSeq: 1, gateState: 'absent' }),
      issue: (a) => { calls.push(['issue', a]); return { attestationSeq: 2, ...a }; } },
    engine: { authMe: async () => ({ username: 'admin', permissions: ['update:admin'] }),
      status: async () => ({ operation: { operationId: 'op1', state: 'verifying', candidateCommit: CAND },
        deployment: { commit: CAND, gate: { decision: 'normal', gated: false, reasons: [] } } }),
      recordOutcome: async (...a) => calls.push(['recordOutcome', ...a]) },
    docker: { findAppContainer: async () => ({ Id: 'app1', Image: 'sha256:app',
        State: { Running: true, StartedAt: '2026-12-10T00:00:00Z' },
        Config: { Labels: { 'org.opencontainers.image.revision': CAND } } }),
      imageIdOf: async () => 'sha256:app' },
    orchestrator: { runningOperationId: null, needsOperator: true,
      latestDeployedCommit: () => OLD,
      pollHealth: async () => ({ passed: true, report: { commit: CAND } }),
      finalHealthDeadline: () => new Date(Date.now() + 300000),
      dbEvidence: async () => ({ operationId: 'op1', operationState: 'promoted',
        operationTerminal: true, schemaVersion: 35 }) },
  };
  mutate(sc, dir);
  return { sc, calls };
}

test('bootstrap proof fail-closed: missing revision/candidate image/.env/maintenance', async () => {
  const variants = [
    ['missing revision label', (sc) => {
      sc.docker.findAppContainer = async () => ({ Id: 'app1', Image: 'sha256:app',
        State: { Running: true }, Config: { Labels: {} } });
    }, /no revision label/],
    ['candidate image unresolvable', (sc) => {
      sc.docker.imageIdOf = async () => null;
    }, /does not resolve/],
    ['env image unset', (sc, dir) => {
      fs.writeFileSync(path.join(dir, '.env'), 'MOLECULE_START_MAINTENANCE=0\n');
    }, /MOLECULE_IMAGE unset/],
    ['maintenance=1', (sc, dir) => {
      fs.writeFileSync(path.join(dir, '.env'),
        `MOLECULE_IMAGE=${commitTag(CAND)}\nMOLECULE_START_MAINTENANCE=1\n`);
    }, /MOLECULE_START_MAINTENANCE=1 != 0/],
    ['maintenance missing', (sc, dir) => {
      fs.writeFileSync(path.join(dir, '.env'), `MOLECULE_IMAGE=${commitTag(CAND)}\n`);
    }, /MOLECULE_START_MAINTENANCE=null != 0/],
    ['env image resolves elsewhere', (sc) => {
      const real = sc.docker.imageIdOf;
      sc.docker.imageIdOf = async (ref) => ref === commitTag(CAND) ? 'sha256:app' : 'sha256:other';
      void real;
      // env image == commitTag here, so point .env at another ref:
      fs.writeFileSync(path.join(sc.cfg.projectDirectory, '.env'),
        'MOLECULE_IMAGE=molecule-web:other\nMOLECULE_START_MAINTENANCE=0\n');
    }, /!= app container image/],
    ['env file missing', (sc, dir) => {
      fs.rmSync(path.join(dir, '.env'));
    }, /\.env not found/],
  ];
  for (const [name, mutate, pattern] of variants) {
    const { sc, calls } = bootstrapSc(tmp(), mutate);
    await assert.rejects(bootstrapPromoted(sc, { acknowledge: true, operationId: 'op1' }),
      pattern, name);
    assert.ok(!calls.some((c) => c[0] === 'recordOutcome' || c[0] === 'issue'),
      `${name}: nothing recorded`);
  }
  // Full proof passes and records.
  const { sc, calls } = bootstrapSc(tmp());
  const res = await bootstrapPromoted(sc, { acknowledge: true, operationId: 'op1' });
  assert.equal(res.promoted, true);
  assert.ok(calls.some((c) => c[0] === 'recordOutcome'));
});

test('helper state three-state: running / not-running / unknown; relaunch refuses unknown', async () => {
  const state = { operationId: 'op-12345678', phase: 'health' };
  const mk = (listContainers) => ({ docker: { listContainers } });
  assert.equal(await selfSwapHelperState(mk(async () => [{
    Names: ['/molecule-updater-selfswap-op-12345'], State: 'running' }]), state), 'running');
  assert.equal(await selfSwapHelperState(mk(async () => [{
    Names: ['/molecule-updater-selfswap-op-12345'], State: 'exited' }]), state), 'not-running');
  assert.equal(await selfSwapHelperState(mk(async () => []), state), 'not-running');
  assert.equal(await selfSwapHelperState(mk(async () => { throw new Error('daemon busy'); }), state),
    'unknown');
  assert.equal(await selfSwapHelperState({ docker: {} }, state), 'unknown');
  assert.equal(await selfSwapHelperState(mk(async () => null), state), 'unknown');

  const dir = tmp();
  writeSelfSwapState(dir, { operationId: 'op-12345678', phase: 'health',
    candidateCommit: CAND, candidateImageId: 'sha256:cand',
    containerName: 'molecule-molecule-updater-1', needsOperator: false, logTail: [] });
  const journal = new Journal(path.join(dir, 'j.jsonl')); journal.load();
  const sc = { cfg: { journalDir: dir, projectName: 'molecule' }, journal, journalError: null,
    orchestrator: { runningOperationId: null }, gate: { gatePresent: () => false },
    selfswap: { inFlight: null },
    docker: { listContainers: async () => { throw new Error('daemon busy'); } },
    engine: { statusLive: async () => ({ operation: { state: 'verifying' } }) } };
  const out = await relaunchInterruptedSelfSwap(sc, { via: 'test' });
  assert.equal(out.relaunched, false);
  assert.equal(out.helperState, 'unknown');
  assert.match(out.reason, /helper state unknown/);
});

test('needsOperator origin: null-cause unrelated preserved, selfswap origin cleared', async () => {
  // Direct clear: unknown origin + null cause preserved exactly.
  const sc = { needsOperator: true, needsOperatorCause: null, needsOperatorOrigin: null,
    orchestrator: { needsOperator: true, needsOperatorCause: null,
      needsOperatorOrigin: 'orphan-cleanup' } };
  clearInMemoryNeedsOperatorAfterSelfSwapClear(sc);
  assert.equal(sc.needsOperator, true, 'null cause no longer counts as related');
  assert.equal(sc.orchestrator.needsOperator, true);
  assert.equal(sc.orchestrator.needsOperatorOrigin, 'orphan-cleanup');
  // Selfswap origin clears even with null cause; unrelated side stays.
  sc.needsOperatorOrigin = 'selfswap';
  clearInMemoryNeedsOperatorAfterSelfSwapClear(sc);
  assert.equal(sc.needsOperator, false);
  assert.equal(sc.orchestrator.needsOperator, true, 'per-side clear');
  // Legacy related cause without origin still clears.
  const legacy = { needsOperator: true, needsOperatorOrigin: null,
    needsOperatorCause: 'self-swap operator-recovery: x', orchestrator: null };
  clearInMemoryNeedsOperatorAfterSelfSwapClear(legacy);
  assert.equal(legacy.needsOperator, false);

  // Auto-clear path preserves an unrelated origin.
  const dir = tmp();
  writeSelfSwapState(dir, { operationId: 'op-auto', phase: 'operator-recovery',
    needsOperator: true, containerName: 'molecule-molecule-updater-1',
    previousName: 'molecule-molecule-updater-1-previous-op-auto', error: 'x', logTail: [] });
  const journal = new Journal(path.join(dir, 'j.jsonl')); journal.load();
  const sc2 = { cfg: { journalDir: dir }, journal, journalError: null,
    needsOperator: true, needsOperatorCause: null, needsOperatorOrigin: 'retention',
    orchestrator: { runningOperationId: null, needsOperator: true,
      needsOperatorCause: null, needsOperatorOrigin: 'selfswap' },
    gate: { gatePresent: () => false },
    engine: { statusLive: async () => ({ operation: { state: 'failed' } }) },
    selfswap: { ownContainer: async () => ({ Id: 'own1', Image: 'sha256:old',
      Name: '/molecule-molecule-updater-1', State: { Running: true } }) },
    docker: { listContainers: async () => [] } };
  assert.equal((await maybeAutoClearSelfSwapOperatorRecovery(sc2)).cleared, true);
  assert.equal(sc2.needsOperator, true, 'unrelated retention flag preserved');
  assert.equal(sc2.orchestrator.needsOperator, false, 'selfswap flag cleared');
});

test('cancel-stuck gate-absent reattests terminal op; web has no early return', async () => {
  const dir = tmp();
  writeSelfSwapState(dir, { operationId: 'op1', phase: 'operator-recovery',
    needsOperator: true, error: 'ambiguous', logTail: [] });
  const journal = new Journal(path.join(dir, 'j.jsonl')); journal.load();
  journal.append('terminal', { operationId: 'op1', outcome: 'failed', reason: 'swap failed' });
  const issues = [];
  let opState = 'verifying';
  const sc = { cfg: { journalDir: dir, projectName: 'molecule', service: 'molecule-web',
      projectDirectory: dir },
    journal, journalError: null, needsOperator: true,
    needsOperatorOrigin: 'selfswap', needsOperatorCause: 'self-swap operator-recovery',
    orchestrator: { runningOperationId: null, needsOperator: true,
      needsOperatorOrigin: 'retention', needsOperatorCause: null,
      latestDeployedCommit: () => OLD,
      dbEvidence: async () => ({ operationId: 'op1', operationState: opState,
        operationTerminal: true, schemaVersion: 35 }) },
    gate: { gatePresent: () => false,
      readAttestation: () => ({ attestationSeq: 1, gateState: 'absent', operationId: 'opOld' }),
      issue: (a) => { issues.push(a); return { attestationSeq: 9, ...a }; } },
    engine: { authMe: async () => ({ username: 'admin', permissions: ['update:admin'] }),
      statusLive: async () => ({ operation: { operationId: 'op1', state: opState, candidateCommit: CAND },
        deployment: { commit: OLD } }),
      status: async () => ({ operation: { operationId: 'op1', state: opState, candidateCommit: CAND },
        deployment: { commit: OLD, gate: { decision: 'normal', gated: false, reasons: [] } } }),
      recordOutcome: async (id, outcome) => { opState = outcome; } },
    docker: {} };
  const server = createHttpServer(sc);
  await new Promise((r) => server.listen(0, '127.0.0.1', r));
  try {
    const res = await fetch(`http://127.0.0.1:${server.address().port}/operator/cancel-stuck`,
      { method: 'POST', headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ operationId: 'op1', sessionToken: 't' }) });
    const body = await res.json();
    assert.equal(res.status, 200, JSON.stringify(body));
    assert.equal(body.cancelled, true);
    assert.equal(body.reattested, true, JSON.stringify(body));
    assert.equal(body.attestationSeq, 9);
    assert.equal(issues.length, 1, 'attestation re-bound to terminal op in same call');
    assert.equal(issues[0].operationId, 'op1');
    assert.equal(issues[0].operationState, 'failed');
    assert.equal(sc.needsOperator, false, 'selfswap origin cleared');
    assert.equal(sc.orchestrator.needsOperator, true, 'unrelated origin preserved');
  } finally { server.close(); }
  // Web layer: gate-absent cancel returns recovered only when the
  // sidecar also re-attested; otherwise it falls through to
  // bootstrap-promoted.
  const web = fs.readFileSync(path.join(here, '..', '..', 'web-server.mjs'), 'utf8');
  assert.match(web, /!cancel\.body\.gatePresent && cancel\.body\.reattested === true/);
  assert.ok(!/if \(!cancel\.body\.gatePresent\) \{\s*return apiOk\(\{ recovered: true/.test(web),
    'no gate-absent early return');
});

function inspect(id, name, image, running = true, env = []) {
  return { Id: id, Name: `/${name}`, Image: image,
    Config: { Env: env, Labels: { 'com.docker.compose.project': 'molecule',
        'com.docker.compose.service': 'molecule-updater',
        'org.opencontainers.image.revision': OLD },
      Entrypoint: ['/opt/updater/entrypoint.sh'], Cmd: ['node', 'sidecar'], User: '' },
    HostConfig: { Binds: [], CapDrop: ['ALL'], GroupAdd: ['992'],
      SecurityOpt: ['no-new-privileges:true'],
      RestartPolicy: { Name: 'unless-stopped' }, ReadonlyRootfs: true },
    NetworkSettings: { Networks: { 'molecule_molecule-internal': { Aliases: ['molecule-updater'] } } },
    State: { Running: running } };
}

test('createReplacement per-attempt cap: create 180s, lookup attempts <=30s', async () => {
  const dir = tmp();
  const oldEnv = ['MOLECULE_PROJECT_DIR=/srv/molecule', 'NODE_VERSION=24.1.0'];
  const old = inspect('old1', 'molecule-molecule-updater-1', 'sha256:old', true, oldEnv);
  const state = { operationId: 'op-12345678', candidateCommit: CAND, phase: 'create-new',
    containerName: 'molecule-molecule-updater-1',
    previousName: 'molecule-molecule-updater-1-previous-op-12345',
    oldContainerId: 'old1', oldImageId: 'sha256:old', oldCommit: OLD,
    candidateImageId: 'sha256:cand', configEnvSubtracted: true,
    oldImageEnv: ['NODE_VERSION=24.1.0'], oldImageLabels: {},
    candidateImageEnv: ['NODE_VERSION=24.2.0'], candidateImageLabels: {},
    configHash: configHash(old, { imageEnv: ['NODE_VERSION=24.1.0'] }),
    oldInspect: structuredClone(old), logTail: [], needsOperator: false };
  writeSelfSwapState(dir, state);
  const seen = [];
  // Exact replacement as Docker would merge it: spec env (old base
  // dropped) + candidate image env.
  const spec = replacementSpec(old, state);
  assert.ok(!spec.Env.includes('NODE_VERSION=24.1.0'), 'old base env not pinned');
  const replacement = inspect('new1', state.containerName, 'sha256:cand', false,
    [...spec.Env, 'NODE_VERSION=24.2.0']);
  replacement.Config.Labels = spec.Labels;
  const docker = {
    createContainer: async (name, specArg, opts) => {
      seen.push(['create', opts?.timeoutMs]);
      throw Object.assign(new Error('create timed out'), { timeout: true });
    },
    listContainers: async (opts) => {
      seen.push(['list', opts?.timeoutMs]);
      return [{ Id: 'new1', Names: [`/${state.containerName}`], State: 'exited' }];
    },
    inspectContainer: async (id, opts) => {
      seen.push(['inspect', opts?.timeoutMs]);
      return structuredClone(replacement);
    },
  };
  const machine = new SelfSwapMachine({ docker, journalDir: dir, pollMs: 1 });
  const created = await machine.createReplacement(state);
  assert.equal(created.adopted, true, 'base-env change does not break adoption hash');
  assert.deepEqual(seen[0], ['create', 180000]);
  for (const [kind, timeoutMs] of seen.slice(1)) {
    assert.ok(timeoutMs > 0 && timeoutMs <= 30000, `${kind} attempt capped: ${timeoutMs}`);
  }
});

test('configIdentity subtracts base image env/labels only', () => {
  const old = inspect('old1', 'updater', 'sha256:old', true,
    ['NODE_VERSION=24.1.0', 'PATH=/usr/local/bin', 'OPERATOR_SET=1']);
  old.Config.Labels['base.version'] = '1';
  const cand = inspect('new1', 'updater', 'sha256:cand', true,
    ['NODE_VERSION=24.2.0', 'PATH=/usr/local/sbin', 'OPERATOR_SET=1']);
  cand.Config.Labels['base.version'] = '2';
  cand.Config.Labels['org.opencontainers.image.revision'] = CAND;
  const oldHash = configHash(old, { imageEnv: ['NODE_VERSION=24.1.0', 'PATH=/usr/local/bin'],
    imageLabels: { 'base.version': '1' } });
  const candHash = configHash(cand, { imageEnv: ['NODE_VERSION=24.2.0', 'PATH=/usr/local/sbin'],
    imageLabels: { 'base.version': '2' } });
  assert.equal(candHash, oldHash, 'base refresh hashes equal after subtraction');
  // Operator override differing from image default still hashes.
  const overridden = structuredClone(cand);
  overridden.Config.Env = overridden.Config.Env.map((e) =>
    e.startsWith('PATH=') ? 'PATH=/custom' : e);
  assert.notEqual(configHash(overridden,
    { imageEnv: ['NODE_VERSION=24.2.0', 'PATH=/usr/local/sbin'],
      imageLabels: { 'base.version': '2' } }), oldHash);
  assert.ok(!configIdentity(cand, { imageEnv: ['NODE_VERSION=24.2.0'] }).env
    .includes('NODE_VERSION=24.2.0'));
});

test('ownContainer previous suffix broader than hex; stopped canonical chosen', async () => {
  const dir = tmp();
  const containers = new Map([
    ['prev1', inspect('prev1', 'molecule-molecule-updater-1-previous-op-12345', 'sha256:old', false)],
    ['old1', inspect('old1', 'molecule-molecule-updater-1', 'sha256:old', false)],
  ]);
  const docker = {
    listContainers: async () => [...containers.values()].map((c) => ({
      Id: c.Id, Names: [c.Name], Image: c.Image, Labels: c.Config.Labels,
      State: c.State.Running ? 'running' : 'exited' })),
    inspectContainer: async (id) => structuredClone(containers.get(id)),
  };
  const journal = new Journal(path.join(dir, 'j.jsonl')); journal.load();
  const starter = new SelfSwapStarter({
    cfg: { journalDir: dir, projectName: 'molecule' }, journal, docker, engine: {} });
  assert.equal((await starter.ownContainer()).Id, 'old1',
    'non-hex previous suffix not mistaken for canonical');
  containers.set('old2', inspect('old2', 'molecule-molecule-updater-2', 'sha256:old', false));
  await assert.rejects(starter.ownContainer(), /multiple stopped updater containers/);
  containers.delete('old1'); containers.delete('old2');
  await assert.rejects(starter.ownContainer(), /only a retained previous/);
});

test('startup reconcile: helper state unknown flags operator, origin selfswap', async () => {
  const dir = tmp();
  writeSelfSwapState(dir, { operationId: 'op-12345678', phase: 'health',
    needsOperator: false, candidateCommit: CAND, logTail: [] });
  const journal = new Journal(path.join(dir, 'j.jsonl')); journal.load();
  const att = { attestationSeq: 3, gateState: 'absent', operationId: 'opOld',
    operationState: 'promoted', operationTerminal: true, journalSeq: 0 };
  const sc = {
    journalError: null, needsOperator: false, reconciled: false, helperError: null,
    cfg: { journalDir: dir, journalWarnBytes: Number.MAX_SAFE_INTEGER },
    adoption: { deployedCommit: OLD },
    identity: { deploymentId: 'dep1', adoptionRecordHash: 'hash1', controlVolumeId: 'vol1' },
    marker: { deploymentId: 'dep1', adoptionRecordHash: 'hash1', controlVolumeId: 'vol1',
      publicKeyFingerprint: 'fp1' },
    keys: { fingerprint: 'fp1' }, journal,
    gate: { gatePresent: () => false, readAttestation: () => att,
      reconcileGate: async () => ({ action: 'consistent-ungated',
        requiresOperator: false, attestation: att }),
      issue: (a) => ({ attestationSeq: 7, ...a }), enterRecovery: async () => {} },
    engine: { status: async () => ({
        operation: { operationId: 'op-12345678', state: 'verifying', candidateCommit: CAND },
        deployment: { commit: OLD } }),
      statusLive: async function () { return this.status(); },
      recordOutcome: async () => { throw new Error('must not terminalize on unknown'); } },
    orchestrator: { runningOperationId: null, needsOperator: false,
      latestDeployedCommit: () => OLD,
      dbEvidence: async () => ({ operationId: 'op-12345678', operationState: 'verifying',
        operationTerminal: false, schemaVersion: 35, instanceId: 'i1' }) },
    retention: { verifyRetained: async () => [] },
    docker: { listContainers: async () => { throw new Error('daemon busy'); } },
  };
  const report = await reconcileOnStartup(sc);
  assert.equal(report.needsOperator, true);
  assert.equal(sc.needsOperatorOrigin, 'selfswap');
  assert.match(sc.needsOperatorCause, /helper state unknown/);
  assert.ok(report.steps.some((x) => x.helperState === 'unknown'));
});
