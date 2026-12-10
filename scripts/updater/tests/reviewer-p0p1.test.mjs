// #80 reviewer P0/P1 (Qwen + ChatGPT audit 2026-12-10): candidate
// booting self-flag, in-memory needsOperator clear, helper relaunch,
// create-new timeout adoption, bootstrap final-health proof, stale
// revision/config identity, retained-previous ownContainer, rollback
// retag verify, terminalize no-guess retry, persisted continuation,
// periodic reconcile.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import {
  SelfSwapMachine, SelfSwapStarter, writeSelfSwapState, readSelfSwapState,
  configHash, replacementSpec, terminalizeSelfSwapFailure,
} from '../lib/selfswap.mjs';
import { Journal } from '../lib/journal.mjs';
import { KeyMaterial } from '../lib/keybundle.mjs';
import { ApprovalStore } from '../lib/approval.mjs';
import {
  reconcileOnStartup, relaunchInterruptedSelfSwap, periodicReconcileTick,
  maybeAutoClearSelfSwapOperatorRecovery, bootstrapPromoted, createHttpServer,
} from '../sidecar.mjs';

const CAND = 'c'.repeat(40); const OLD = 'a'.repeat(40);
const tmp = () => fs.mkdtempSync(path.join(os.tmpdir(), 'reviewer-p0p1-'));
function inspect(id, name, image, running = true, revision = OLD) {
  return {
    Id: id, Name: `/${name}`, Image: image,
    Config: { Env: ['MOLECULE_PROJECT_DIR=/srv/molecule', `MOLECULE_COMMIT=${revision}`],
      Labels: { 'com.docker.compose.project': 'molecule',
        'com.docker.compose.service': 'molecule-updater',
        'org.opencontainers.image.revision': revision },
      Entrypoint: ['/opt/updater/entrypoint.sh'], Cmd: ['node', '/opt/updater/sidecar.mjs'], User: '' },
    HostConfig: { Binds: ['/var/run/docker.sock:/var/run/docker.sock'],
      Mounts: [{ Type: 'volume', Source: 'molecule_molecule-updater-journal', Target: '/journal' }],
      CapAdd: [], CapDrop: ['ALL'], GroupAdd: ['992'],
      SecurityOpt: ['no-new-privileges:true'], RestartPolicy: { Name: 'unless-stopped' },
      ReadonlyRootfs: true },
    NetworkSettings: { Networks: { 'molecule_molecule-internal': { Aliases: ['molecule-updater'] } } },
    State: { Running: running },
  };
}
class FakeDocker {
  constructor() {
    this.containers = new Map(); this.tags = new Map([['molecule-updater:current', 'sha256:old']]);
    this.deleted = []; this.seq = 0;
    this.containers.set('old1', inspect('old1', 'molecule-molecule-updater-1', 'sha256:old'));
  }
  async listContainers({ filters } = {}) {
    let all = [...this.containers.values()];
    if (filters?.label) all = all.filter((c) => filters.label.every((l) => {
      const [k, v] = l.split('='); return c.Config.Labels[k] === v;
    }));
    return all.map((c) => ({ Id: c.Id, Names: [c.Name], Image: c.Image, ImageID: c.Image,
      Labels: c.Config.Labels, State: c.State.Running ? 'running' : 'exited' }));
  }
  async inspectContainer(id) {
    const c = this.containers.get(id);
    if (!c) { const e = new Error('no such container'); e.status = 404; throw e; }
    return structuredClone(c);
  }
  async inspectImage(ref) {
    const id = this.tags.get(ref) || ref;
    return { Id: id, Config: { Labels: { 'org.opencontainers.image.revision': CAND } } };
  }
  async imageIdOf(ref) { return this.tags.get(ref) || null; }
  async tagImage(id, repo, tag) { this.tags.set(`${repo}:${tag}`, id); }
  async stopContainer(id) { this.containers.get(id).State.Running = false; }
  async startContainer(id) { this.containers.get(id).State.Running = true; }
  async updateRestartPolicy(id, policy) {
    this.containers.get(id).HostConfig.RestartPolicy = { ...policy }; }
  async renameContainer(id, name) { this.containers.get(id).Name = `/${name}`; }
  async removeContainer(id) { this.deleted.push(id); this.containers.delete(id); }
  async createContainer(name, spec) {
    if ([...this.containers.values()].some((c) => c.Name === `/${name}`)) {
      throw Object.assign(new Error('name conflict'), { status: 409 });
    }
    const id = `new${++this.seq}`;
    const c = inspect(id, name, spec.Image, false);
    c.Config.Env = spec.Env; c.Config.Labels = spec.Labels;
    c.Config.Entrypoint = spec.Entrypoint; c.Config.Cmd = spec.Cmd;
    this.containers.set(id, c);
    return { Id: id };
  }
}
function swapSetup() {
  const dir = tmp(); const docker = new FakeDocker();
  const old = docker.containers.get('old1');
  const state = {
    operationId: 'op-12345678', candidateCommit: CAND, phase: 'intent-prepared',
    containerName: 'molecule-molecule-updater-1',
    previousName: 'molecule-molecule-updater-1-previous-op-12345',
    oldContainerId: 'old1', oldImageId: 'sha256:old', oldCommit: OLD,
    newContainerId: null, candidateImageId: 'sha256:cand',
    configHash: configHash(old), oldInspect: structuredClone(old),
    journalSeqAtIntent: 5, logTail: [], error: null, needsOperator: false,
  };
  writeSelfSwapState(dir, state);
  return { dir, docker, state };
}
const machine = (s, healthOk = true) => new SelfSwapMachine({
  docker: s.docker, journalDir: s.dir, pollMs: 1, healthTimeoutMs: 50,
  healthProbe: async ({ expectedImageId }) => ({
    ok: healthOk || expectedImageId === 'sha256:old',
    problems: healthOk || expectedImageId === 'sha256:old' ? [] : ['identity mismatch'] }),
});

test('config identity excludes image-baked commit; replacement carries candidate identity', () => {
  const old = inspect('old1', 'molecule-molecule-updater-1', 'sha256:old');
  const spec = replacementSpec(old, { candidateImageId: 'sha256:cand', candidateCommit: CAND });
  assert.ok(spec.Env.includes(`MOLECULE_COMMIT=${CAND}`));
  assert.ok(!spec.Env.includes(`MOLECULE_COMMIT=${OLD}`));
  assert.equal(spec.Labels['org.opencontainers.image.revision'], CAND);
  const cand = inspect('new1', 'molecule-molecule-updater-1', 'sha256:cand', true, CAND);
  cand.Config.Env = spec.Env; cand.Config.Labels = spec.Labels;
  assert.equal(configHash(cand), configHash(old), 'identity change must not break config hash');
});

test('create-new timeout: exact replacement adopted; alien refused, never deleted', async () => {
  const s = swapSetup();
  const real = FakeDocker.prototype.createContainer.bind(s.docker);
  let creates = 0;
  s.docker.createContainer = async (name, spec) => {
    creates++;
    const created = await real(name, spec);
    void created;
    throw Object.assign(new Error('create timed out after 180000ms'), { timeout: true });
  };
  const end = await machine(s).run();
  assert.equal(end.phase, 'complete', end.error);
  assert.equal(creates, 1);
  assert.ok(end.logTail.some((l) => l.includes('adopted exact replacement')));

  const s2 = swapSetup();
  s2.docker.createContainer = async (name) => {
    const alien = inspect('alien1', name, 'sha256:alien', false);
    s2.docker.containers.set('alien1', alien);
    throw Object.assign(new Error('create timed out after 180000ms'), { timeout: true });
  };
  const end2 = await machine(s2).run();
  assert.notEqual(end2.phase, 'complete');
  assert.ok(s2.docker.containers.has('alien1'), 'alien canonical never deleted by adoption check');
});

test('ownContainer ignores retained previous; stale revision label does not skip swap', async () => {
  const s = swapSetup();
  const prev = inspect('prev1', 'molecule-molecule-updater-1-previous-op-12345', 'sha256:old', false);
  s.docker.containers.set('prev1', prev);
  const cfg = { journalDir: s.dir, projectName: 'molecule', projectDirectory: s.dir,
    operatorUid: 1000, env: {}, dockerBin: 'docker',
    updaterCommit: OLD, updaterImageId: 'sha256:old' };
  const journal = new Journal(path.join(s.dir, 'j.jsonl')); journal.load();
  const starter = new SelfSwapStarter({ cfg, journal, docker: s.docker,
    engine: { authMe: async () => ({ username: 'admin', permissions: ['update:admin'] }) } });
  assert.equal((await starter.ownContainer()).Id, 'old1');
  // Label claims candidate but injected identity says old: not skipped.
  s.docker.containers.get('old1').Config.Labels['org.opencontainers.image.revision'] = CAND;
  fs.rmSync(path.join(s.dir, 'selfswap-state.json'), { force: true });
  const runner = async (argv) => ({ stdout: argv.includes('rev-parse') ? CAND + '\n' : '' });
  const starter2 = new SelfSwapStarter({ cfg, journal, docker: s.docker, runner,
    engine: { authMe: async () => ({ username: 'admin', permissions: ['update:admin'] }),
      statusLive: async () => ({ operation: { state: 'verifying' } }),
      recordOutcome: async () => {} } });
  const out = await starter2.start({ operationId: 'op-stale', candidateCommit: CAND, sessionToken: 't' });
  assert.ok(out.accepted && !out.skipped, 'stale label must not skip the swap');
  await starter2.background; // checksum failure terminalizes; phase failed
  assert.equal(readSelfSwapState(s.dir).phase, 'failed');
});

test('replacement restores compose labels; ownContainer fallback finds unlabeled canonical', async () => {
  // Live 7e2f5be: canonical running without compose.service, only
  // the retained previous carried it -> label lookup refused.
  const old = inspect('old1', 'molecule-molecule-updater-1', 'sha256:old');
  delete old.Config.Labels['com.docker.compose.project'];
  delete old.Config.Labels['com.docker.compose.service'];
  const spec = replacementSpec(old, { candidateImageId: 'sha256:cand',
    candidateCommit: CAND, projectName: 'molecule',
    oldImageLabels: { 'com.docker.compose.project': 'molecule',
      'com.docker.compose.service': 'molecule-updater' } });
  assert.equal(spec.Labels['com.docker.compose.project'], 'molecule');
  assert.equal(spec.Labels['com.docker.compose.service'], 'molecule-updater');
  assert.equal(spec.Labels['com.docker.compose.container-number'], '1');
  const cand = inspect('new1', 'molecule-molecule-updater-1', 'sha256:cand', true, CAND);
  cand.Config.Env = spec.Env; cand.Config.Labels = spec.Labels;
  assert.equal(configHash(cand), configHash(old),
    'restored compose labels must not break config hash');

  const s = swapSetup();
  const canonical = s.docker.containers.get('old1');
  delete canonical.Config.Labels['com.docker.compose.project'];
  delete canonical.Config.Labels['com.docker.compose.service'];
  canonical.Config.Labels['molecule.update.selfswap'] = 'true';
  canonical.Config.Labels['molecule.role'] = 'updater-sidecar';
  s.docker.containers.set('prev1',
    inspect('prev1', 'molecule-molecule-updater-1-previous-9e3987f8', 'sha256:old', false));
  const journal = new Journal(path.join(s.dir, 'j.jsonl')); journal.load();
  const starter = new SelfSwapStarter({
    cfg: { journalDir: s.dir, projectName: 'molecule' }, journal,
    docker: s.docker, engine: {} });
  assert.equal((await starter.ownContainer()).Id, 'old1',
    'exact canonical name + running + selfswap/role label is own container');
  // Name alone is not proof: strip identity labels -> refuse again.
  delete canonical.Config.Labels['molecule.update.selfswap'];
  delete canonical.Config.Labels['molecule.role'];
  await assert.rejects(starter.ownContainer(), /only a retained previous/);
});

test('terminalize: unknown state retries, never guesses; moved state re-read', async () => {
  const outcomes = [];
  let calls = 0;
  const unknown = await terminalizeSelfSwapFailure({
    engine: { statusLive: async () => { calls++; throw new Error('engine down'); },
      recordOutcome: async (...a) => outcomes.push(a) },
    state: { operationId: 'op1', phase: 'failed', error: 'x' },
    attempts: 3, retryMs: 0 });
  assert.equal(unknown.retryable, true);
  assert.equal(calls, 3);
  assert.deepEqual(outcomes, [], 'no guessed expected state recorded');

  let state = 'verifying'; let first = true;
  const moved = await terminalizeSelfSwapFailure({
    engine: { statusLive: async () => ({ operation: { state } }),
      recordOutcome: async (id, outcome, expected) => {
        if (first) { first = false; state = 'migrating'; throw new Error('expected state mismatch'); }
        outcomes.push([id, outcome, expected]); state = outcome;
      } },
    state: { operationId: 'op1', phase: 'rolled-back', error: 'x' },
    attempts: 3, retryMs: 0 });
  assert.equal(moved.terminalized, true);
  assert.deepEqual(outcomes[0], ['op1', 'failed', 'migrating']);
});

test('rollback retag verify: :current resolving elsewhere warns, rolled-back stands', async () => {
  const s = swapSetup();
  const realTag = FakeDocker.prototype.tagImage.bind(s.docker);
  s.docker.tagImage = async (id, repo, tag) => {
    await realTag(id, repo, tag);
    if (tag === 'current' && id === 'sha256:old') s.docker.tags.set('molecule-updater:current', 'sha256:other');
  };
  const end = await machine(s, false).run();
  assert.equal(end.phase, 'rolled-back', end.error);
  assert.match(end.previousTagWarning, /resolves to sha256:other/);
  assert.ok(end.logTail.some((l) => l.includes('warning: could not tag restored old image')));
});

function startupSc(dir, helperState) {
  const journal = new Journal(path.join(dir, 'j.jsonl')); journal.load();
  return {
    journalError: null, needsOperator: false, reconciled: false, reconcileReport: null,
    helperError: null,
    cfg: { journalDir: dir, journalWarnBytes: Number.MAX_SAFE_INTEGER, helperImageId: 'img' },
    adoption: { deployedCommit: OLD }, identity: { deploymentId: 'dep1', adoptionRecordHash: 'hash1', controlVolumeId: 'vol1' },
    marker: { deploymentId: 'dep1', adoptionRecordHash: 'hash1', controlVolumeId: 'vol1', publicKeyFingerprint: 'fp1' },
    keys: { fingerprint: 'fp1' }, journal,
    gate: { gatePresent: () => false,
      readAttestation: () => ({ attestationSeq: 3, gateState: 'absent', operationId: 'opOld',
        operationState: 'promoted', operationTerminal: true, journalSeq: 0 }),
      reconcileGate: async () => ({ action: 'consistent-ungated', requiresOperator: false,
        attestation: { attestationSeq: 3, gateState: 'absent', operationId: 'opOld',
          operationState: 'promoted', operationTerminal: true, journalSeq: 0 } }),
      issue: (a) => ({ attestationSeq: 7, ...a }), enterRecovery: async () => {} },
    engine: { status: async () => ({
        operation: { operationId: 'op-12345678', state: 'verifying', candidateCommit: CAND },
        deployment: { commit: OLD } }),
      statusLive: async function () { return this.status(); },
      recordOutcome: async () => {} },
    orchestrator: { runningOperationId: null, needsOperator: false,
      latestDeployedCommit: () => OLD,
      dbEvidence: async () => ({ operationId: 'op-12345678', operationState: 'verifying',
        operationTerminal: false, schemaVersion: 30, instanceId: 'i1' }) },
    retention: { verifyRetained: async () => [] },
    docker: { listContainers: async () => helperState ? [{
      Id: 'helper1', Names: ['/molecule-updater-selfswap-op-12345'],
      Labels: { 'molecule.update.selfswap-operation': 'op-12345678' },
      State: helperState }] : [] },
  };
}

test('candidate booting under running helper does not flag needsOperator; dead helper does', async () => {
  for (const [helperState, expected] of [['running', false], ['exited', true], [null, true]]) {
    const dir = tmp();
    writeSelfSwapState(dir, { operationId: 'op-12345678', phase: 'health',
      needsOperator: false, candidateCommit: CAND, logTail: [] });
    const sc = startupSc(dir, helperState);
    const report = await reconcileOnStartup(sc);
    assert.equal(report.needsOperator, expected,
      `helper=${helperState}: ${JSON.stringify(report.steps)}`);
    if (!expected) {
      assert.ok(report.steps.some((x) => x.note?.includes('booting under running self-swap helper')));
    }
  }
});

test('relaunch interrupted helper (health phase, helper dead) and pull resume', async () => {
  const s = swapSetup();
  // Candidate canonical running, phase health, helper exited.
  s.docker.containers.delete('old1');
  const cand = inspect('new1', 'molecule-molecule-updater-1', 'sha256:cand', true, CAND);
  s.docker.containers.set('new1', cand);
  const helper = inspect('helper1', 'molecule-updater-selfswap-op-12345', 'sha256:cand', false, CAND);
  helper.Config.Labels = { 'molecule.update.selfswap-helper': 'true',
    'molecule.update.selfswap-operation': 'op-12345678' };
  s.docker.containers.set('helper1', helper);
  const st = { ...s.state, phase: 'health', newContainerId: 'new1' };
  writeSelfSwapState(s.dir, st);
  const journal = new Journal(path.join(s.dir, 'j.jsonl')); journal.load();
  const cfg = { journalDir: s.dir, projectName: 'molecule', projectDirectory: s.dir,
    journalVolumeName: 'molecule_molecule-updater-journal' };
  const starter = new SelfSwapStarter({ cfg, journal, docker: s.docker, engine: {} });
  const sc = { cfg, journal, journalError: null, docker: s.docker, selfswap: starter,
    orchestrator: { runningOperationId: null }, gate: { gatePresent: () => false },
    engine: { statusLive: async () => ({ operation: { state: 'verifying' } }) } };
  const out = await relaunchInterruptedSelfSwap(sc, { via: 'startup' });
  assert.equal(out.relaunched, true, out.reason);
  assert.equal(out.mode, 'helper-relaunch');
  assert.ok(s.docker.containers.get('helper1').State.Running, 'exact exited helper restarted');
  // Helper now running: second relaunch is a no-op.
  assert.equal((await relaunchInterruptedSelfSwap(sc)).helperRunning, true);

  // Pull phase interrupted in old sidecar: starter resume.
  const s2 = swapSetup();
  writeSelfSwapState(s2.dir, { ...s2.state, phase: 'pull' });
  const journal2 = new Journal(path.join(s2.dir, 'j.jsonl')); journal2.load();
  const cfg2 = { journalDir: s2.dir, projectName: 'molecule', projectDirectory: s2.dir,
    operatorUid: 1000, env: {}, dockerBin: 'docker' };
  const runner = async (argv) => ({ stdout: argv.includes('rev-parse') ? CAND + '\n' : '' });
  const starter2 = new SelfSwapStarter({ cfg: cfg2, journal: journal2, docker: s2.docker, runner,
    engine: { statusLive: async () => ({ operation: { state: 'verifying' } }),
      recordOutcome: async () => {} } });
  const sc2 = { cfg: cfg2, journal: journal2, journalError: null, docker: s2.docker,
    selfswap: starter2, orchestrator: { runningOperationId: null },
    gate: { gatePresent: () => false },
    engine: { statusLive: async () => ({ operation: { state: 'verifying' } }) } };
  const out2 = await relaunchInterruptedSelfSwap(sc2, { via: 'periodic' });
  assert.equal(out2.relaunched, true, out2.reason);
  assert.equal(out2.mode, 'starter-resume');
  await starter2.background;
});

test('auto-clear and cancel-stuck clear in-memory needsOperator; cancel unknown state 503 no guess', async () => {
  const dir = tmp();
  writeSelfSwapState(dir, { operationId: 'op-auto', phase: 'operator-recovery',
    needsOperator: true, containerName: 'molecule-molecule-updater-1',
    previousName: 'molecule-molecule-updater-1-previous-op-auto', error: 'x', logTail: [] });
  const journal = new Journal(path.join(dir, 'j.jsonl')); journal.load();
  const sc = { cfg: { journalDir: dir }, journal, journalError: null,
    needsOperator: true, needsOperatorCause: 'self-swap operator-recovery: x',
    orchestrator: { runningOperationId: null, needsOperator: true,
      needsOperatorCause: 'nonterminal verifying operation op-auto from an interrupted run' },
    gate: { gatePresent: () => false },
    engine: { statusLive: async () => ({ operation: { state: 'failed' } }) },
    selfswap: { ownContainer: async () => ({ Id: 'own1', Image: 'sha256:old',
      Name: '/molecule-molecule-updater-1', State: { Running: true } }) },
    docker: { listContainers: async () => [] } };
  assert.equal((await maybeAutoClearSelfSwapOperatorRecovery(sc)).cleared, true);
  assert.equal(sc.needsOperator, false);
  assert.equal(sc.orchestrator.needsOperator, false);

  const outcomes = [];
  const sc2 = { cfg: { journalDir: dir }, journal, journalError: null,
    orchestrator: { runningOperationId: null }, gate: { gatePresent: () => false },
    engine: { authMe: async () => ({ username: 'admin', permissions: ['update:admin'] }),
      statusLive: async () => { throw new Error('engine down'); },
      recordOutcome: async (...a) => outcomes.push(a) } };
  const server = createHttpServer(sc2);
  await new Promise((r) => server.listen(0, '127.0.0.1', r));
  try {
    const res = await fetch(`http://127.0.0.1:${server.address().port}/operator/cancel-stuck`,
      { method: 'POST', headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ operationId: 'op-auto', sessionToken: 't' }) });
    assert.equal(res.status, 503);
    assert.equal((await res.json()).retryable, true);
    assert.deepEqual(outcomes, []);
  } finally { server.close(); }
});

test('persisted continuation: authorize, periodic tick mints approval and runs; manifest change refuses', async () => {
  const dir = tmp();
  const journal = new Journal(path.join(dir, 'j.jsonl')); journal.load();
  const keys = KeyMaterial.generate();
  const approvals = new ApprovalStore({ journal, keys });
  const manifest = { commit: CAND, previousCommit: OLD };
  let opState = 'verifying'; let manifestNow = manifest;
  const engine = { statusLive: async () => ({
      operation: { operationId: 'op-12345678', state: opState, candidateCommit: CAND, manifest: manifestNow },
      deployment: { commit: OLD } }),
    status: async function () { return this.statusLive(); } };
  const cont = await approvals.authorizeContinuation(
    { operationId: 'op-12345678', candidateCommit: CAND, approver: 'admin', engine });
  assert.ok(cont.signature);
  assert.ok(!JSON.stringify(journal.records).includes('sessionToken'));
  writeSelfSwapState(dir, { operationId: 'op-12345678', phase: 'complete',
    candidateCommit: CAND, needsOperator: false, logTail: [] });
  const accepted = [];
  const sc = { cfg: { journalDir: dir }, journal, journalError: null, approvals,
    reconciled: true, needsOperator: false, gate: { gatePresent: () => false },
    engine, docker: { listContainers: async () => [] },
    selfswap: { ownContainer: async () => ({ Id: 'own1', Image: 'sha256:cand',
      Name: '/molecule-molecule-updater-1', State: { Running: true } }) },
    orchestrator: { runningOperationId: null, needsOperator: false,
      acceptRun: async (id) => { accepted.push(id); opState = 'building';
        return { accepted: true, operationId: id }; } } };
  const tick = await periodicReconcileTick(sc, { via: 'test' });
  assert.equal(tick.continuation.completed, true, JSON.stringify(tick));
  assert.deepEqual(accepted, ['op-12345678']);
  assert.ok(journal.records.some((r) => r.kind === 'approval' && r.viaContinuationId === cont.authorizationId));
  assert.ok(journal.records.some((r) => r.kind === 'selfswap-continuation-consumed'));
  // Manifest changed after authorization: approval refused.
  const dir2 = tmp();
  const journal2 = new Journal(path.join(dir2, 'j.jsonl')); journal2.load();
  opState = 'verifying'; manifestNow = manifest;
  const approvals2 = new ApprovalStore({ journal: journal2, keys });
  const cont2 = await approvals2.authorizeContinuation(
    { operationId: 'op-12345678', candidateCommit: CAND, approver: 'admin', engine });
  manifestNow = { commit: CAND, previousCommit: OLD, tampered: true };
  await assert.rejects(approvals2.witnessFromContinuation(cont2, { engine }), /manifest changed/);
});

test('bootstrapPromoted final health proof: unhealthy candidate never recorded promoted', async () => {
  const dir = tmp();
  const journal = new Journal(path.join(dir, 'j.jsonl')); journal.load();
  const calls = [];
  fs.writeFileSync(path.join(dir, '.env'),
    `MOLECULE_IMAGE=molecule-web:${CAND.slice(0, 12)}\nMOLECULE_START_MAINTENANCE=0\n`);
  const sc = { cfg: { journalDir: dir, projectName: 'molecule', service: 'molecule-web',
      projectDirectory: dir },
    journal, journalError: null, needsOperator: true,
    gate: { gatePresent: () => false,
      readAttestation: () => ({ attestationSeq: 1, gateState: 'absent' }),
      issue: (a) => { calls.push(['issue', a]); return { attestationSeq: 2, ...a }; } },
    engine: { authMe: async () => ({ username: 'admin', permissions: ['update:admin'] }),
      status: async () => ({ operation: { operationId: 'op1', state: 'verifying', candidateCommit: CAND },
        deployment: { commit: CAND, gate: { decision: 'gated', gated: true, reasons: ['x'] } } }),
      recordOutcome: async (...a) => calls.push(['recordOutcome', ...a]) },
    docker: { findAppContainer: async () => ({ Id: 'app1', Image: 'sha256:app',
        State: { Running: true }, Config: { Labels: { 'org.opencontainers.image.revision': CAND } } }),
      imageIdOf: async () => 'sha256:app' },
    orchestrator: { runningOperationId: null, needsOperator: true,
      latestDeployedCommit: () => OLD,
      pollHealth: async () => ({ passed: false, reason: 'health deadline expired', report: { commit: CAND } }),
      finalHealthDeadline: () => new Date(Date.now() + 300000),
      dbEvidence: async () => ({ operationId: 'op1', operationState: 'promoted', operationTerminal: true }) } };
  await assert.rejects(bootstrapPromoted(sc, { acknowledge: true, operationId: 'op1' }),
    /final health proof failed.*refusing to record promotion/);
  assert.ok(!calls.some((c) => c[0] === 'recordOutcome' || c[0] === 'issue'));
});
