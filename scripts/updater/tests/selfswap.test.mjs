// #80 self-swap: journaled idempotent state machine, kill-boundary
// resume, rollback, ambiguous=operator-recovery, bounded exact prune.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import {
  SelfSwapMachine, SelfSwapStarter, boundedPrune, resolveChecksums,
  writeSelfSwapState, readSelfSwapState, configHash, verifyHealthStatus,
  createSelfSwapHelper, helperSpec,
} from '../lib/selfswap.mjs';
import { DockerClient, CONTAINER_CREATE_TIMEOUT_MS, DOCKER_API_TIMEOUT_MS } from '../lib/docker.mjs';
import { Journal } from '../lib/journal.mjs';

const CAND = 'c'.repeat(40); const OLD = 'a'.repeat(40);
function inspect(id, name, image, running = true) {
  return {
    Id: id, Name: `/${name}`, Image: image,
    Config: { Env: ['MOLECULE_PROJECT_DIR=/srv/molecule', 'MOLECULE_OPERATOR_UID=1000'],
      Labels: { 'com.docker.compose.project': 'molecule',
        'com.docker.compose.service': 'molecule-updater',
        'org.opencontainers.image.revision': OLD },
      Entrypoint: ['/opt/updater/entrypoint.sh'], Cmd: ['node', '/opt/updater/sidecar.mjs'], User: '' },
    HostConfig: { Binds: ['/var/run/docker.sock:/var/run/docker.sock'],
      Mounts: [{ Type: 'volume', Source: 'molecule_molecule-updater-journal', Target: '/journal' }],
      CapAdd: ['CHOWN', 'SETGID', 'SETUID'], CapDrop: ['ALL'], GroupAdd: ['992'],
      SecurityOpt: ['no-new-privileges:true'], RestartPolicy: { Name: 'unless-stopped' },
      ReadonlyRootfs: true },
    NetworkSettings: { Networks: { 'molecule_molecule-internal': { Aliases: ['molecule-updater'] } } },
    State: { Running: running },
  };
}
class FakeDocker {
  constructor() {
    this.containers = new Map();
    this.images = new Map([['sha256:old', { Id: 'sha256:old', RepoTags: ['molecule-updater:current'] }],
      ['sha256:cand', { Id: 'sha256:cand', RepoTags: [] }]]);
    this.tags = new Map([['molecule-updater:current', 'sha256:old']]);
    this.deleted = []; this.seq = 0;
    const old = inspect('old1', 'molecule-molecule-updater-1', 'sha256:old');
    this.containers.set('old1', old);
  }
  async listContainers({ filters } = {}) {
    let all = [...this.containers.values()];
    if (filters?.label) all = all.filter((c) => filters.label.every((l) => {
      const [k, v] = l.split('='); return c.Config.Labels[k] === v;
    }));
    return all.map((c) => ({ Id: c.Id, Names: [c.Name], Image: c.Image,
      ImageID: c.Image, Labels: c.Config.Labels, State: c.State.Running ? 'running' : 'exited' }));
  }
  async inspectContainer(id) {
    const c = this.containers.get(id);
    if (!c) { const e = new Error('no such container'); e.status = 404; throw e; }
    return structuredClone(c);
  }
  async inspectImage(ref) {
    const id = this.tags.get(ref) || ref;
    const img = this.images.get(id);
    return img ? { ...img, Config: { Labels: { 'org.opencontainers.image.revision': CAND } } } : null;
  }
  async imageIdOf(ref) { return this.tags.get(ref) || null; }
  async tagImage(id, repo, tag) { this.tags.set(`${repo}:${tag}`, id); }
  async stopContainer(id) { this.containers.get(id).State.Running = false; }
  async startContainer(id) { this.containers.get(id).State.Running = true; }
  async renameContainer(id, name) { this.containers.get(id).Name = `/${name}`; }
  async removeContainer(id) { this.deleted.push(id); this.containers.delete(id); }
  async createContainer(name, spec) {
    const id = `new${++this.seq}`;
    const c = inspect(id, name, spec.Image, false);
    c.Config.Env = spec.Env; c.Config.Labels = spec.Labels;
    c.Config.Entrypoint = spec.Entrypoint; c.Config.Cmd = spec.Cmd; c.Config.User = spec.User || '';
    this.containers.set(id, c);
    return { Id: id };
  }
  async listImages() { return [...this.images.values()].filter((i) => !(i.RepoTags || []).some((t) => t && t !== '<none>:<none>')); }
  async deleteImage(id) { this.deleted.push(id); this.images.delete(id); }
}
function setup(healthOk = true) {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'selfswap-'));
  const docker = new FakeDocker();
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
  const healthProbe = async ({ expectedImageId, expectedCommit }) => ({
    ok: healthOk || expectedImageId === 'sha256:old',
    problems: healthOk || expectedImageId === 'sha256:old' ? [] : ['identity mismatch'],
    expectedImageId, expectedCommit });
  return { dir, docker, healthProbe };
}
const machine = (s, extra = {}) => new SelfSwapMachine({
  docker: s.docker, journalDir: s.dir, healthProbe: s.healthProbe, pollMs: 1, healthTimeoutMs: 50, ...extra });

test('swap completes: canonical=candidate running, retagged, old container removed', async () => {
  const s = setup();
  const end = await machine(s).run();
  assert.equal(end.phase, 'complete');
  const names = [...s.docker.containers.values()];
  assert.equal(names.length, 1);
  assert.equal(names[0].Image, 'sha256:cand'); assert.ok(names[0].State.Running);
  assert.equal(s.docker.tags.get('molecule-updater:current'), 'sha256:cand');
  assert.equal(s.docker.tags.get('molecule-updater:previous'), 'sha256:old');
  assert.ok(end.logTail.some((l) => l.includes('complete')));
});

for (const crash of ['stop-old', 'rename-old', 'create-new', 'start-new', 'health', 'retag', 'remove-old']) {
  test(`kill after ${crash}: resume converges idempotently`, async () => {
    const s = setup();
    await assert.rejects(machine(s, { crashAfter: crash }).run(), /simulated crash/, JSON.stringify(readSelfSwapState(s.dir)));
    const end = await machine(s).run();
    assert.equal(end.phase, 'complete', `after ${crash}: ${end.error}`);
    const running = [...s.docker.containers.values()].filter((c) => c.State.Running);
    assert.equal(running.length, 1); assert.equal(running[0].Image, 'sha256:cand');
  });
}

test('candidate health failure rolls back to previous + config verified', async () => {
  const s = setup(false);
  const end = await machine(s).run();
  assert.equal(end.phase, 'rolled-back');
  const names = [...s.docker.containers.values()];
  assert.equal(names.length, 1);
  assert.equal(names[0].Id, 'old1'); assert.ok(names[0].State.Running);
  assert.equal(configHash(names[0]), end.configHash);
  assert.equal(s.docker.tags.get('molecule-updater:current'), 'sha256:old');
});

test('ambiguous reality -> operator-recovery, nothing deleted', async () => {
  const s = setup();
  const alien = inspect('alien1', 'molecule-molecule-updater-1', 'sha256:alien');
  s.docker.containers.set('alien1', alien);
  s.docker.containers.get('old1').Name = '/other';
  const end = await machine(s).run();
  assert.equal(end.phase, 'operator-recovery');
  assert.ok(end.needsOperator);
  assert.deepEqual(s.docker.deleted, []);
});

test('health gate verifies identity, journal, operator state', () => {
  const good = { updaterImageId: 'sha256:cand', updaterCommit: CAND,
    journal: { records: 9 }, adopted: true, needsOperator: false };
  assert.ok(verifyHealthStatus(good, { expectedImageId: 'sha256:cand', expectedCommit: CAND, journalSeqAtIntent: 5 }).ok);
  assert.ok(!verifyHealthStatus({ ...good, updaterImageId: 'sha256:old' },
    { expectedImageId: 'sha256:cand', expectedCommit: CAND }).ok);
  assert.ok(!verifyHealthStatus({ ...good, journal: { records: 2 } },
    { expectedImageId: 'sha256:cand', expectedCommit: CAND, journalSeqAtIntent: 5 }).ok);
});

test('checksums fail closed; env-sourced values persisted atomically', () => {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'env-'));
  const envPath = path.join(dir, '.env');
  fs.writeFileSync(envPath, 'FOO=bar\n');
  assert.throws(() => resolveChecksums({ envPath, env: {}, operatorUid: 1000 }), /fail closed/);
  const a = 'a'.repeat(64); const b = 'b'.repeat(64);
  // Running as the test uid: chown to self is the only portable case.
  const uid = process.getuid();
  const out = resolveChecksums({ envPath, env: { DOCKER_CLI_SHA256: a, COMPOSE_CLI_SHA256: b }, operatorUid: uid });
  assert.equal(out.DOCKER_CLI_SHA256, a);
  const content = fs.readFileSync(envPath, 'utf8');
  assert.ok(content.includes(`DOCKER_CLI_SHA256=${a}`) && content.includes('FOO=bar'));
});

test('bounded prune: exact dangling IDs only, protected/in-use excluded, intent journaled', async () => {
  const s = setup();
  s.docker.images.set('sha256:dangle', { Id: 'sha256:dangle', RepoTags: ['<none>:<none>'] });
  s.docker.images.set('sha256:inuse', { Id: 'sha256:inuse', RepoTags: [] });
  const c = inspect('x1', 'other', 'sha256:inuse'); s.docker.containers.set('x1', c);
  const journal = new Journal(path.join(s.dir, 'journal.jsonl')); journal.load();
  const out = await boundedPrune({ docker: s.docker, journal, operationId: 'op-1' });
  assert.deepEqual(out.removed.sort(), ['sha256:cand', 'sha256:dangle'].sort());
  assert.ok(s.docker.images.has('sha256:inuse') && s.docker.images.has('sha256:old'));
  const intent = journal.records.find((r) => r.kind === 'intent' && r.action === 'bounded-prune');
  assert.deepEqual(intent.imageIds.sort(), out.removed.sort());
});

test('starter: auth required, single-flight, skipped when already candidate', async () => {
  const s = setup();
  const cfg = { journalDir: s.dir, projectName: 'molecule', projectDirectory: s.dir,
    operatorUid: 1000, env: {}, dockerBin: 'docker' };
  const journal = new Journal(path.join(s.dir, 'j.jsonl')); journal.load();
  const noAuth = new SelfSwapStarter({ cfg, journal, docker: s.docker,
    engine: { authMe: async () => ({ username: 'op', permissions: [] }) } });
  await assert.rejects(noAuth.start({ operationId: 'op-1', candidateCommit: CAND, sessionToken: 't' }),
    /lacks update:admin/);
  fs.unlinkSync(path.join(s.dir, 'selfswap-state.json'));
  s.docker.containers.get('old1').Config.Labels['org.opencontainers.image.revision'] = CAND;
  const starter = new SelfSwapStarter({ cfg, journal, docker: s.docker,
    engine: { authMe: async () => ({ username: 'admin', permissions: ['update:admin'] }) } });
  const out = await starter.start({ operationId: 'op-2', candidateCommit: CAND, sessionToken: 't' });
  assert.ok(out.skipped);
  assert.equal(readSelfSwapState(s.dir).phase, 'skipped');
});

test('checksum failure terminal-fails operation (not stuck verifying)', async () => {
  const s = setup();
  const cfg = { journalDir: s.dir, projectName: 'molecule', projectDirectory: s.dir,
    operatorUid: 1000, env: {}, dockerBin: 'docker' };
  const journal = new Journal(path.join(s.dir, 'j2.jsonl')); journal.load();
  const outcomes = [];
  const engine = {
    authMe: async () => ({ username: 'admin', permissions: ['update:admin'] }),
    statusLive: async () => ({ operation: { state: 'verifying' } }),
    recordOutcome: async (...a) => { outcomes.push(a); },
  };
  // runner: git clean + HEAD=candidate, then checksums throw (no .env values)
  const runner = async (argv) => ({ stdout: argv.includes('rev-parse') ? CAND + '\n' : '' });
  fs.rmSync(path.join(s.dir, 'selfswap-state.json'), { force: true });
  const starter = new SelfSwapStarter({ cfg, journal, docker: s.docker, engine, runner });
  const out = await starter.start({ operationId: 'op-stuck', candidateCommit: CAND, sessionToken: 't' });
  assert.ok(out.accepted);
  await starter.background;
  assert.equal(readSelfSwapState(s.dir).phase, 'failed');
  assert.match(readSelfSwapState(s.dir).error, /checksums fail closed/);
  assert.equal(outcomes.length, 1);
  assert.deepEqual(outcomes[0].slice(0, 3), ['op-stuck', 'failed', 'verifying']);
  assert.match(outcomes[0][3], /checksums fail closed/);
  // idempotent: already-terminal operation is not re-recorded
  const { terminalizeSelfSwapFailure } = await import('../lib/selfswap.mjs');
  const again = await terminalizeSelfSwapFailure({ engine: {
    ...engine, statusLive: async () => ({ operation: { state: 'failed' } }) },
    journal, state: readSelfSwapState(s.dir) });
  assert.ok(again.alreadyTerminal);
  assert.equal(outcomes.length, 1);
});

test('cancel-stuck terminalizes stuck op, refuses while running', async () => {
  const { createHttpServer } = await import('../sidecar.mjs');
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'cancel-stuck-'));
  writeSelfSwapState(dir, { operationId: 'op-stuck', phase: 'failed',
    error: 'checksums fail closed', logTail: [] });
  const journal = new Journal(path.join(dir, 'j.jsonl')); journal.load();
  const outcomes = [];
  const sc = {
    cfg: { journalDir: dir }, journal, journalError: null,
    orchestrator: { runningOperationId: null },
    gate: { gatePresent: () => false },
    engine: {
      authMe: async () => ({ username: 'admin', permissions: ['update:admin'] }),
      statusLive: async () => ({ operation: { state: 'migrating' } }),
      recordOutcome: async (...a) => { outcomes.push(a); },
    },
  };
  const server = createHttpServer(sc);
  await new Promise((r) => server.listen(0, '127.0.0.1', r));
  const base = `http://127.0.0.1:${server.address().port}`;
  try {
    let res = await fetch(base + '/operator/cancel-stuck', { method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({ operationId: 'op-stuck', sessionToken: 't' }) });
    const body0 = await res.clone().text(); assert.equal(res.status, 200, body0);
    const body = await res.json();
    assert.equal(body.operationState, 'failed');
    assert.equal(body.gatePresent, false);
    assert.deepEqual(outcomes[0].slice(0, 3), ['op-stuck', 'failed', 'migrating']);
    sc.orchestrator.runningOperationId = 'op-live';
    res = await fetch(base + '/operator/cancel-stuck', { method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({ operationId: 'op-stuck', sessionToken: 't' }) });
    assert.equal(res.status, 409);
  } finally { server.close(); }
});

// #80 live failure: helper create timed out (30s generic API timeout)
// after the candidate build. Create now gets 180s, and a timeout is
// reconciled by exact name instead of failing the whole swap.
const HELPER_NAME = 'molecule-updater-selfswap-op-12345';
const helperArgs = (docker) => ({
  docker, name: HELPER_NAME, operationId: 'op-12345678',
  candidateImageId: 'sha256:cand', lookupAttempts: 3, lookupPollMs: 0,
  spec: helperSpec({ candidateImageId: 'sha256:cand', operationId: 'op-12345678',
    journalVolume: 'molecule_molecule-updater-journal', projectDirectory: '/srv/molecule' }),
});
const timeoutError = () => Object.assign(
  new Error(`Docker API POST /containers/create?name=${HELPER_NAME} timed out after 180000ms`),
  { timeout: true });

test('container create + generic API use 180s timeouts, not the old 30s generic one', async () => {
  assert.equal(CONTAINER_CREATE_TIMEOUT_MS, 180000);
  const seen = [];
  const client = new DockerClient({ transport: async (method, apiPath, body, opts) => {
    seen.push({ method, apiPath, opts });
    return { status: 201, json: { Id: 'h1' } };
  } });
  await client.createContainer(HELPER_NAME, { Image: 'sha256:cand' });
  assert.equal(seen[0].opts.timeoutMs, 180000);
  await client.request('GET', '/_ping');
  assert.equal(DOCKER_API_TIMEOUT_MS, 180000);
  assert.equal(seen[1].opts.timeoutMs, 180000);
});

test('helper create timeout: daemon-side container adopted by name', async () => {
  const docker = new FakeDocker();
  let creates = 0; const timeouts = [];
  docker.createContainer = async function (name, spec, opts) {
    creates++; timeouts.push(opts?.timeoutMs);
    const created = await FakeDocker.prototype.createContainer.call(this, name, spec);
    void created;
    throw timeoutError(); // created daemon-side, response lost
  };
  const out = await createSelfSwapHelper(helperArgs(docker));
  assert.ok(out.adopted);
  assert.equal(creates, 1);
  assert.deepEqual(timeouts, [180000]);
  const helper = [...docker.containers.values()].find((c) => c.Name === `/${HELPER_NAME}`);
  assert.equal(out.Id, helper.Id);
  assert.deepEqual(docker.deleted, []);
});

test('helper create timeout: nothing created -> one clean retry', async () => {
  const docker = new FakeDocker();
  let creates = 0;
  const real = FakeDocker.prototype.createContainer.bind(docker);
  docker.createContainer = async (name, spec, opts) => {
    creates++;
    if (creates === 1) throw timeoutError();
    return real(name, spec, opts);
  };
  const out = await createSelfSwapHelper(helperArgs(docker));
  assert.ok(!out.adopted && out.retried);
  assert.equal(creates, 2);
});

test('helper create 409: existing exact helper adopted, no second create', async () => {
  const docker = new FakeDocker();
  const args = helperArgs(docker);
  await FakeDocker.prototype.createContainer.call(docker, HELPER_NAME, args.spec);
  let creates = 0;
  docker.createContainer = async () => {
    creates++;
    throw Object.assign(new Error('name already in use'), { status: 409 });
  };
  const out = await createSelfSwapHelper(args);
  assert.ok(out.adopted);
  assert.equal(creates, 1);
  assert.deepEqual(docker.deleted, []);
});

test('helper create timeout: alien container under name fails closed, never deleted', async () => {
  const docker = new FakeDocker();
  const alien = inspect('alien-h', HELPER_NAME, 'sha256:alien', false);
  docker.containers.set('alien-h', alien);
  docker.createContainer = async () => { throw timeoutError(); };
  await assert.rejects(createSelfSwapHelper(helperArgs(docker)),
    /not this operation's helper.*refusing to adopt or delete/);
  assert.ok(docker.containers.has('alien-h'));
  assert.deepEqual(docker.deleted, []);
});

test('helper create timeout: same-operation wrong-image helper cleaned and recreated', async () => {
  const docker = new FakeDocker();
  const args = helperArgs(docker);
  const stale = inspect('stale-h', HELPER_NAME, 'sha256:old', false);
  stale.Config.Labels = { ...args.spec.Labels };
  docker.containers.set('stale-h', stale);
  let creates = 0;
  const real = FakeDocker.prototype.createContainer.bind(docker);
  docker.createContainer = async (name, spec, opts) => {
    creates++;
    if (creates === 1) throw timeoutError();
    return real(name, spec, opts);
  };
  const out = await createSelfSwapHelper(args);
  assert.ok(out.retried && !out.adopted);
  assert.deepEqual(docker.deleted, ['stale-h']);
  assert.equal(docker.containers.get(out.Id).Image, 'sha256:cand');
});

// Live #80: rollback restored the previous updater, but its health
// gate compared the restored sidecar's null identity (Compose-created
// container, no identity env) against the expected image and entered
// operator-recovery with the operation stuck verifying.
test('rollback health: previous null identity accepted, candidate answering rejected', async () => {
  const previousStatus = { updaterImageId: null, updaterCommit: null,
    journal: { records: 9 }, adopted: true, needsOperator: false };
  // Previous gate: unidentified (null) restored updater is healthy.
  assert.ok(verifyHealthStatus(previousStatus,
    { expectedImageId: 'sha256:old', expectedCommit: OLD, journalSeqAtIntent: 5,
      allowUnidentifiedIdentity: true, identityLabel: 'previous' }).ok);
  // Candidate still answering during rollback: non-null mismatch fails.
  const candAnswering = verifyHealthStatus(
    { ...previousStatus, updaterImageId: 'sha256:cand', updaterCommit: CAND },
    { expectedImageId: 'sha256:old', expectedCommit: OLD, journalSeqAtIntent: 5,
      allowUnidentifiedIdentity: true, identityLabel: 'previous' });
  assert.ok(!candAnswering.ok);
  assert.match(candAnswering.problems.join('; '), /!= previous sha256:old/);
  // Candidate gate stays exact: null identity never passes it.
  assert.ok(!verifyHealthStatus(previousStatus,
    { expectedImageId: 'sha256:cand', expectedCommit: CAND, journalSeqAtIntent: 5 }).ok);

  // Machine level: candidate health fails, restored previous reports
  // null identity through the real verifyHealthStatus -> rolled-back,
  // and the rollback probe expects the previous image/commit.
  const s = setup(false);
  const probes = [];
  s.healthProbe = async (opts) => {
    probes.push(opts);
    if (opts.identityLabel === 'previous') {
      return verifyHealthStatus(previousStatus, opts);
    }
    return { ok: false, problems: ['candidate identity mismatch'] };
  };
  const end = await machine(s).run();
  assert.equal(end.phase, 'rolled-back', end.error);
  assert.equal(end.needsOperator, false);
  const rollbackProbe = probes.find((p) => p.identityLabel === 'previous');
  assert.equal(rollbackProbe.expectedImageId, 'sha256:old');
  assert.equal(rollbackProbe.expectedCommit, OLD);
  assert.equal(rollbackProbe.allowUnidentifiedIdentity, true);
});

test('operator-recovery: op terminalizes, cancel-stuck clears flag after bootstrap', async () => {
  const { terminalizeSelfSwapFailure } = await import('../lib/selfswap.mjs');
  const { createHttpServer, resolveOwnIdentity } = await import('../sidecar.mjs');
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'op-recovery-'));
  const state = { operationId: 'op-rec', phase: 'operator-recovery', needsOperator: true,
    error: 'previous updater restored but health failed: updater image null != previous sha256:old',
    logTail: [] };
  writeSelfSwapState(dir, state);
  const journal = new Journal(path.join(dir, 'j.jsonl')); journal.load();
  const outcomes = [];
  let opState = 'verifying';
  const engine = {
    authMe: async () => ({ username: 'admin', permissions: ['update:admin'] }),
    statusLive: async () => ({ operation: { state: opState } }),
    recordOutcome: async (...a) => { outcomes.push(a); opState = a[1]; },
  };
  // Startup terminalize (manual bootstrap sidecar): verifying -> failed,
  // but needsOperator is NOT auto-cleared.
  const term = await terminalizeSelfSwapFailure({ engine, journal, state });
  assert.ok(term.terminalized);
  assert.deepEqual(outcomes[0].slice(0, 3), ['op-rec', 'failed', 'verifying']);
  assert.equal(readSelfSwapState(dir).needsOperator, true);
  // Explicit cancel/recover clears the flag even though the op is
  // already terminal; error preserved, phase settles failed.
  const sc = {
    cfg: { journalDir: dir, updaterImageId: null, updaterCommit: null },
    journal, journalError: null,
    orchestrator: { runningOperationId: null },
    gate: { gatePresent: () => false },
    engine,
    selfswap: { ownContainer: async () => ({ Image: 'sha256:old',
      Config: { Labels: { 'org.opencontainers.image.revision': OLD } } }) },
  };
  const server = createHttpServer(sc);
  await new Promise((r) => server.listen(0, '127.0.0.1', r));
  const base = `http://127.0.0.1:${server.address().port}`;
  try {
    const res = await fetch(base + '/operator/cancel-stuck', { method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({ operationId: 'op-rec', sessionToken: 't' }) });
    const body0 = await res.clone().text(); assert.equal(res.status, 200, body0);
    const body = await res.json();
    assert.ok(body.alreadyTerminal);
    assert.equal(body.selfswapCleared, true);
    assert.equal(body.gatePresent, false);
    const cleared = readSelfSwapState(dir);
    assert.equal(cleared.phase, 'failed');
    assert.equal(cleared.needsOperator, false);
    assert.match(cleared.error, /health failed/);
    assert.equal(cleared.operatorClearedBy, 'admin');
    assert.ok(journal.records.some((r) => r.action === 'selfswap-operator-cleared'));
    // /status no longer demands an operator for the self-swap.
    const status = await (await fetch(base + '/status')).json();
    assert.equal(status.selfswap.needsOperator, false);
    assert.equal(status.needsOperator, false);
  } finally { server.close(); }
  // Self-identification: Compose-created sidecar resolves exact
  // image/commit from its own container instead of reporting null.
  await resolveOwnIdentity(sc);
  assert.equal(sc.cfg.updaterImageId, 'sha256:old');
  assert.equal(sc.cfg.updaterCommit, OLD);
});

test('cancel-stuck on verifying operator-recovery op: fails op and clears in one call', async () => {
  const { createHttpServer } = await import('../sidecar.mjs');
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'op-recovery2-'));
  writeSelfSwapState(dir, { operationId: 'op-rec2', phase: 'operator-recovery',
    needsOperator: true, error: 'ambiguous', logTail: [] });
  const journal = new Journal(path.join(dir, 'j.jsonl')); journal.load();
  const outcomes = [];
  const sc = {
    cfg: { journalDir: dir }, journal, journalError: null,
    orchestrator: { runningOperationId: null },
    gate: { gatePresent: () => false },
    engine: {
      authMe: async () => ({ username: 'admin', permissions: ['update:admin'] }),
      statusLive: async () => ({ operation: { state: 'verifying' } }),
      recordOutcome: async (...a) => { outcomes.push(a); },
    },
  };
  const server = createHttpServer(sc);
  await new Promise((r) => server.listen(0, '127.0.0.1', r));
  try {
    const res = await fetch(`http://127.0.0.1:${server.address().port}/operator/cancel-stuck`,
      { method: 'POST', headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ operationId: 'op-rec2', sessionToken: 't' }) });
    const body = await res.json();
    assert.equal(body.cancelled, true);
    assert.equal(body.operationState, 'failed');
    assert.equal(body.selfswapCleared, true);
    assert.deepEqual(outcomes[0].slice(0, 3), ['op-rec2', 'failed', 'verifying']);
    assert.equal(readSelfSwapState(dir).needsOperator, false);
  } finally { server.close(); }
});

// Live #80: stop-old POST /containers/<old>/stop?t=30 timed out
// after the generic 30s, forcing rollback -> operator-recovery.
// Lifecycle mutations now get 180s and a timeout is reconciled by
// polling inspect for the desired state.
test('lifecycle mutations use 180s timeout and verify state on timeout', async () => {
  const { CONTAINER_LIFECYCLE_TIMEOUT_MS } = await import('../lib/docker.mjs');
  assert.equal(CONTAINER_LIFECYCLE_TIMEOUT_MS, 180000);
  const seen = [];
  let running = true; let exists = true;
  const client = new DockerClient({
    lifecycleVerifyMs: 50, lifecyclePollMs: 1,
    transport: async (method, apiPath, body, opts) => {
      seen.push({ method, apiPath, timeoutMs: opts?.timeoutMs });
      if (method === 'GET') {
        return exists
          ? { status: 200, json: { Id: 'c1', Name: '/c1', State: { Running: running } } }
          : { status: 404, text: 'no such container' };
      }
      // Mutation applied daemon-side, response lost to a timeout.
      if (apiPath.includes('/stop')) running = false;
      if (apiPath.includes('/start')) running = true;
      if (method === 'DELETE') exists = false;
      throw Object.assign(new Error(`Docker API ${method} ${apiPath} timed out after 180000ms`),
        { timeout: true });
    },
  });
  await client.stopContainer('c1', 30);   // inspect proves stopped
  assert.equal(running, false);
  await client.startContainer('c1');      // inspect proves running
  assert.equal(running, true);
  await client.removeContainer('c1');     // inspect proves gone
  assert.equal(exists, false);
  const mutations = seen.filter((s) => s.method !== 'GET');
  assert.deepEqual(mutations.map((s) => s.timeoutMs), [180000, 180000, 180000]);
  // Remove of an already-gone container is idempotent, not an error.
  const gone = new DockerClient({ transport: async () => ({ status: 404, text: 'gone' }) });
  assert.equal(await gone.removeContainer('c1'), null);
});

test('lifecycle timeout with unproven state still fails (no guessing)', async () => {
  const client = new DockerClient({
    lifecycleVerifyMs: 20, lifecyclePollMs: 1,
    transport: async (method) => {
      if (method === 'GET') {
        return { status: 200, json: { Id: 'c1', Name: '/c1', State: { Running: true } } };
      }
      throw Object.assign(new Error('Docker API POST /containers/c1/stop?t=30 timed out after 180000ms'),
        { timeout: true });
    },
  });
  await assert.rejects(client.stopContainer('c1', 30), /timed out after 180000ms/);
});

// Live #80: old GUI Recover ungated the deployment but never
// cleared selfswap needsOperator, so Check stayed disabled.
// Proof-bound auto-clear runs at sidecar startup and after the
// old-GUI recover endpoints succeed.
test('auto-clear operator-recovery: terminal op + gate absent + canonical updater running', async () => {
  const { maybeAutoClearSelfSwapOperatorRecovery } = await import('../sidecar.mjs');
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'auto-clear-'));
  const writeState = () => writeSelfSwapState(dir, {
    operationId: 'op-auto', phase: 'operator-recovery', needsOperator: true,
    containerName: 'molecule-molecule-updater-1',
    previousName: 'molecule-molecule-updater-1-previous-op-auto',
    error: 'stop timed out', logTail: [] });
  writeState();
  const journal = new Journal(path.join(dir, 'j.jsonl')); journal.load();
  let opState = 'failed'; let gate = false; let containers = [];
  const sc = {
    cfg: { journalDir: dir }, journal, journalError: null,
    orchestrator: { runningOperationId: null },
    gate: { gatePresent: () => gate },
    engine: { statusLive: async () => ({ operation: { state: opState } }) },
    selfswap: { ownContainer: async () => ({ Id: 'own1', Image: 'sha256:old',
      Name: '/molecule-molecule-updater-1', State: { Running: true } }) },
    docker: { listContainers: async () => containers },
  };
  // Refuses while the operation is non-terminal, gate present, or
  // a previous container remains — flag untouched in each case.
  opState = 'verifying';
  assert.equal((await maybeAutoClearSelfSwapOperatorRecovery(sc)).cleared, false);
  opState = 'failed'; gate = true;
  assert.equal((await maybeAutoClearSelfSwapOperatorRecovery(sc)).cleared, false);
  gate = false;
  containers = [{ Id: 'prev1', Names: ['/molecule-molecule-updater-1-previous-op-auto'], State: 'exited' }];
  assert.equal((await maybeAutoClearSelfSwapOperatorRecovery(sc)).cleared, false);
  assert.equal(readSelfSwapState(dir).needsOperator, true);
  // All proofs pass: cleared + journaled, error preserved.
  containers = [];
  const out = await maybeAutoClearSelfSwapOperatorRecovery(sc, { via: 'startup' });
  assert.equal(out.cleared, true);
  const cleared = readSelfSwapState(dir);
  assert.equal(cleared.phase, 'failed');
  assert.equal(cleared.needsOperator, false);
  assert.match(cleared.error, /stop timed out/);
  assert.ok(journal.records.some((r) => r.action === 'selfswap-operator-auto-cleared'
    && r.via === 'startup' && r.operationId === 'op-auto'));
});

// Live #80: helper restored the previous updater healthy and
// exited, but phase stayed 'rollback' (active) and the operation
// 'verifying': GUI stage rollback, Check disabled, no Recover.
// Startup reconcile terminalizes + auto-clears on proof only.
test('startup stuck rollback: terminalize verifying op + auto-clear on proof', async () => {
  const { reconcileStuckSelfSwapAtStartup } = await import('../sidecar.mjs');
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'stuck-rollback-'));
  const writeState = (phase, needsOperator = true) => writeSelfSwapState(dir, {
    operationId: 'op-stuck', phase, needsOperator,
    containerName: 'molecule-molecule-updater-1',
    previousName: 'molecule-molecule-updater-1-previous-op-stuck',
    oldContainerId: 'old1', oldImageId: 'sha256:old',
    error: 'retag previous 404', logTail: [] });
  const journal = new Journal(path.join(dir, 'j.jsonl')); journal.load();
  let opState = 'verifying'; let gate = false; let running = null;
  let containers = [{ Id: 'helper1', Names: ['/molecule-updater-selfswap-op-stuck'],
    State: 'exited' }];
  let ownRunning = true;
  const outcomes = [];
  const sc = {
    cfg: { journalDir: dir }, journal, journalError: null,
    orchestrator: { get runningOperationId() { return running; } },
    gate: { gatePresent: () => gate },
    engine: {
      statusLive: async () => ({ operation: { state: opState } }),
      recordOutcome: async (...a) => { outcomes.push(a); opState = a[1]; },
    },
    selfswap: { ownContainer: async () => ({ Id: 'old1', Image: 'sha256:old',
      Name: '/molecule-molecule-updater-1', State: { Running: ownRunning } }) },
    docker: { listContainers: async () => containers },
  };
  // Refusals leave phase, flag and operation untouched.
  writeState('rollback');
  containers = [{ Id: 'helper1', Names: ['/molecule-updater-selfswap-op-stuck'],
    State: 'running' }];
  assert.equal((await reconcileStuckSelfSwapAtStartup(sc)).cleared, false,
    'helper running');
  containers = [{ Id: 'helper1', Names: ['/molecule-updater-selfswap-op-stuck'],
    State: 'exited' },
    { Id: 'prev1', Names: ['/molecule-molecule-updater-1-previous-op-stuck'],
      State: 'exited' }];
  assert.equal((await reconcileStuckSelfSwapAtStartup(sc)).cleared, false,
    'previous remains');
  containers = containers.slice(0, 1); gate = true;
  assert.equal((await reconcileStuckSelfSwapAtStartup(sc)).cleared, false, 'gated');
  gate = false; running = 'op-stuck';
  assert.equal((await reconcileStuckSelfSwapAtStartup(sc)).cleared, false, 'executing');
  running = null; ownRunning = false;
  assert.equal((await reconcileStuckSelfSwapAtStartup(sc)).cleared, false,
    'canonical not running');
  ownRunning = true;
  assert.equal(readSelfSwapState(dir).phase, 'rollback');
  assert.equal(readSelfSwapState(dir).needsOperator, true);
  assert.deepEqual(outcomes, []);
  // All proofs pass (previous canonical + healthy, helper exited,
  // gate ungated): op terminal-failed, phase rolled-back, cleared.
  const out = await reconcileStuckSelfSwapAtStartup(sc);
  assert.equal(out.cleared, true, out.reason);
  assert.equal(out.terminalized, true);
  assert.deepEqual(outcomes[0].slice(0, 3), ['op-stuck', 'failed', 'verifying']);
  const settled = readSelfSwapState(dir);
  assert.equal(settled.phase, 'rolled-back');
  assert.equal(settled.needsOperator, false);
  assert.match(settled.error, /retag previous 404/);
  assert.ok(journal.records.some((r) => r.action === 'selfswap-operator-auto-cleared'
    && r.fromPhase === 'rollback' && r.terminalized === true));
  // Idempotent: settled state is not re-processed.
  assert.equal((await reconcileStuckSelfSwapAtStartup(sc)).cleared, false);
  // rolled-back still flagging needsOperator, op already terminal:
  // cleared without another outcome.
  writeState('rolled-back'); opState = 'failed'; outcomes.length = 0;
  const out2 = await reconcileStuckSelfSwapAtStartup(sc);
  assert.equal(out2.cleared, true, out2.reason);
  assert.equal(out2.terminalized, false);
  assert.deepEqual(outcomes, []);
  assert.equal(readSelfSwapState(dir).phase, 'rolled-back');
  assert.equal(readSelfSwapState(dir).needsOperator, false);
  // operator-recovery with a verifying op: terminalize + clear,
  // phase settles failed.
  writeState('operator-recovery'); opState = 'verifying';
  const out3 = await reconcileStuckSelfSwapAtStartup(sc);
  assert.equal(out3.cleared, true, out3.reason);
  assert.equal(out3.terminalized, true);
  assert.equal(readSelfSwapState(dir).phase, 'failed');
  assert.equal(readSelfSwapState(dir).needsOperator, false);
});

test('old-GUI recover endpoint (bootstrap-promoted) clears selfswap needsOperator', async () => {
  const { createHttpServer } = await import('../sidecar.mjs');
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'old-gui-recover-'));
  writeSelfSwapState(dir, {
    operationId: 'op1', phase: 'operator-recovery', needsOperator: true,
    containerName: 'molecule-molecule-updater-1',
    previousName: 'molecule-molecule-updater-1-previous-op1',
    error: 'previous updater restored but health failed', logTail: [] });
  const journal = new Journal(path.join(dir, 'j.jsonl')); journal.load();
  journal.records.push({ kind: 'terminal', operationId: 'op1', outcome: 'failed' });
  const sc = {
    cfg: { journalDir: dir }, journal, journalError: null, needsOperator: true,
    gate: { gatePresent: () => false,
      readAttestation: () => ({ attestationSeq: 1, gateState: 'absent' }),
      issue: (a) => ({ attestationSeq: 2, ...a }) },
    engine: {
      authMe: async () => ({ username: 'admin', permissions: ['update:admin'] }),
      status: async () => ({
        operation: { operationId: 'op1', state: 'failed', candidateCommit: 'cand123' },
        deployment: { commit: 'prev123', schemaVersion: 30, instanceId: 'instance-uuid',
          gate: { decision: 'normal', gated: false, gatePresent: false, reasons: [] } } }),
      statusLive: async function () { return this.status(); },
      recordOutcome: async () => {},
    },
    orchestrator: { runningOperationId: null, needsOperator: true,
      latestDeployedCommit: () => 'prev123',
      dbEvidence: async (operationId) => ({ operationId, operationState: 'failed',
        operationTerminal: true, schemaVersion: 30, instanceId: 'instance-uuid',
        source: 'signed-status', observedAt: '2026-12-10T00:00:00Z' }) },
    selfswap: { ownContainer: async () => ({ Id: 'own1', Image: 'sha256:old',
      Name: '/molecule-molecule-updater-1', State: { Running: true } }) },
    docker: { listContainers: async () => [] },
  };
  const server = createHttpServer(sc);
  await new Promise((r) => server.listen(0, '127.0.0.1', r));
  try {
    const base = `http://127.0.0.1:${server.address().port}`;
    const res = await fetch(base + '/operator/bootstrap-promoted', { method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({ acknowledge: true, sessionToken: 't' }) });
    const body0 = await res.clone().text(); assert.equal(res.status, 200, body0);
    const body = await res.json();
    assert.equal(body.selfswapCleared, true);
    assert.equal(readSelfSwapState(dir).needsOperator, false);
    const status = await (await fetch(base + '/status')).json();
    assert.equal(status.needsOperator, false);
  } finally { server.close(); }
});

// Live #80: swap passed stop/rename/create/start/health, then
// retag old -> :previous 404'd (old image pruned/replaced by a
// manual bootstrap) and rolled back the healthy candidate.
// :previous is retention only: warn, keep the previous container
// as the rollback artifact, complete. Candidate -> :current stays
// required, first, and verified.
test('retag previous 404 (old image missing): warn, retain previous container, complete', async () => {
  const s = setup();
  const calls = [];
  const realTag = FakeDocker.prototype.tagImage.bind(s.docker);
  s.docker.tagImage = async (id, repo, tag) => {
    calls.push(`${id}->${repo}:${tag}`);
    if (tag === 'previous') {
      throw Object.assign(new Error(
        `Docker API POST /images/${encodeURIComponent(id)}/tag?repo=molecule-updater&tag=previous `
        + `-> 404: {"message":"No such image: ${id}"}`), { status: 404 });
    }
    return realTag(id, repo, tag);
  };
  const end = await machine(s).run();
  assert.equal(end.phase, 'complete', end.error);
  assert.equal(end.needsOperator, false);
  // Candidate :current tagged (and verified) before :previous tried.
  assert.deepEqual(calls, ['sha256:cand->molecule-updater:current',
    'sha256:old->molecule-updater:previous']);
  assert.equal(s.docker.tags.get('molecule-updater:current'), 'sha256:cand');
  assert.equal(s.docker.tags.has('molecule-updater:previous'), false);
  // Canonical candidate running; previous container retained, stopped.
  const byName = new Map([...s.docker.containers.values()].map((c) => [c.Name, c]));
  const canonical = byName.get('/molecule-molecule-updater-1');
  assert.equal(canonical.Image, 'sha256:cand'); assert.ok(canonical.State.Running);
  const previous = [...byName.values()].find((c) => c.Name.includes('-previous-'));
  assert.ok(previous, 'previous container retained for rollback');
  assert.equal(previous.Id, 'old1'); assert.equal(previous.State.Running, false);
  assert.deepEqual(s.docker.deleted, []);
  assert.match(end.previousTagWarning, /No such image/);
  assert.ok(end.logTail.some((l) => l.includes('warning: could not tag old image')
    && l.includes('retaining previous container')));
  assert.ok(end.logTail.some((l) => l.includes('complete')
    && l.includes('previous container') && l.includes('retained')));
});

test('candidate retag :current failure still rolls back, :previous never attempted', async () => {
  const s = setup();
  const calls = [];
  const realTag = FakeDocker.prototype.tagImage.bind(s.docker);
  s.docker.tagImage = async (id, repo, tag) => {
    calls.push(`${id}->${repo}:${tag}`);
    if (id === 'sha256:cand') throw new Error('tag candidate boom');
    return realTag(id, repo, tag);
  };
  const end = await machine(s).run();
  assert.equal(end.phase, 'rolled-back');
  // :current first; failure short-circuits :previous. Rollback then
  // re-points :current at the restored old image.
  assert.deepEqual(calls, ['sha256:cand->molecule-updater:current',
    'sha256:old->molecule-updater:current']);
  assert.equal(s.docker.tags.get('molecule-updater:current'), 'sha256:old');
  const names = [...s.docker.containers.values()];
  assert.equal(names.length, 1);
  assert.equal(names[0].Id, 'old1'); assert.ok(names[0].State.Running);
});

test('candidate retag :current resolving elsewhere rolls back (verified, not assumed)', async () => {
  const s = setup();
  const realTag = FakeDocker.prototype.tagImage.bind(s.docker);
  s.docker.tagImage = async (id, repo, tag) => {
    if (id === 'sha256:cand' && tag === 'current') {
      s.docker.tags.set('molecule-updater:current', 'sha256:someone-else');
      return;
    }
    return realTag(id, repo, tag);
  };
  const end = await machine(s).run();
  assert.equal(end.phase, 'rolled-back');
  assert.match(end.error, /molecule-updater:current resolves to sha256:someone-else/);
  assert.equal(s.docker.tags.get('molecule-updater:current'), 'sha256:old');
  const names = [...s.docker.containers.values()];
  assert.equal(names.length, 1);
  assert.equal(names[0].Id, 'old1'); assert.ok(names[0].State.Running);
});

// #80 audit: tag/delete timeouts verify reality idempotently;
// prune gets a 5m budget. A timed-out mutation applied
// daemon-side must not fail the swap/promotion.
test('tag/delete timeout: verified applied state resolves, unproven fails', async () => {
  let tagged = false; let imageGone = false; const seen = [];
  const client = new DockerClient({ transport: async (method, apiPath, body, opts) => {
    seen.push({ method, apiPath, timeoutMs: opts?.timeoutMs });
    if (apiPath.includes('/tag?')) {
      tagged = true;
      throw Object.assign(new Error('Docker API POST tag timed out after 180000ms'), { timeout: true });
    }
    if (method === 'DELETE') {
      imageGone = true;
      throw Object.assign(new Error('Docker API DELETE timed out after 180000ms'), { timeout: true });
    }
    if (apiPath.includes('/build/prune')) return { status: 200, json: {} };
    // inspect image
    if (apiPath.includes('molecule-updater%3Acurrent')) {
      return tagged ? { status: 200, json: { Id: 'sha256:cand' } } : { status: 404, text: 'no' };
    }
    return imageGone ? { status: 404, text: 'no' } : { status: 200, json: { Id: 'sha256:cand' } };
  } });
  await client.tagImage('sha256:cand', 'molecule-updater', 'current');
  await client.deleteImage('sha256:cand');
  await client.pruneBuildCache();
  assert.equal(seen.find((s) => s.apiPath.includes('/build/prune')).timeoutMs, 300000);
  // Unproven: tag never landed -> original timeout surfaces.
  const bad = new DockerClient({ transport: async (method, apiPath) => {
    if (apiPath.includes('/tag?')) {
      throw Object.assign(new Error('Docker API POST tag timed out after 180000ms'), { timeout: true });
    }
    return { status: 404, text: 'no' };
  } });
  await assert.rejects(bad.tagImage('sha256:cand', 'molecule-updater', 'current'),
    /timed out after 180000ms/);
});
