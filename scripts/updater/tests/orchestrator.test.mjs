import { test } from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { execFileSync } from 'node:child_process';
import { Journal } from '../lib/journal.mjs';
import { KeyMaterial } from '../lib/keybundle.mjs';
import { GateManager } from '../lib/attestation.mjs';
import { ApprovalStore } from '../lib/approval.mjs';
import { Retention, commitTag } from '../lib/retention.mjs';
import { UpdateOrchestrator, isHandoverComplete, handoverWaitReason, healthFailureReason, envReadableVerdict, backupsWritableVerdict, isTransientEngineSocketError } from '../lib/orchestrator.mjs';
import { auditHelperSpec, helperSpec } from '../lib/docker.mjs';
import { parseManaged } from '../lib/envfile.mjs';

const DEPLOYED = 'a'.repeat(40);
const CANDIDATE = 'c'.repeat(40);
const DEPLOYED_ID = 'sha256:' + '1'.repeat(64);
const CANDIDATE_ID = 'sha256:' + '2'.repeat(64);
const HELPER_ID = 'sha256:' + '3'.repeat(64);

class FakeDocker {
  constructor(envPath) {
    this.envPath = envPath;
    this.images = new Map([
      [DEPLOYED_ID, { Id: DEPLOYED_ID, Size: 1000, Config: { Labels: { 'org.opencontainers.image.revision': DEPLOYED } } }],
      [HELPER_ID, { Id: HELPER_ID, Size: 100, Config: { Labels: {} } }],
    ]);
    this.tags = new Map([[commitTag(DEPLOYED), DEPLOYED_ID]]);
    this.helperRuns = [];
    this.pruneCalls = 0;
    this.onPrune = null;
    this.running = true;
    this.backupsDir = null;
    this.containerSeq = 1;
    this.containerId = 'app-container-1';
    this.startedAt = new Date().toISOString();
    this.soleWriterCalls = [];
    this.rogueWriter = false;
  }
  async inspectImage(ref) {
    const id = this.tags.get(ref) || ref;
    return this.images.get(id) || null;
  }
  async imageIdOf(ref) { const img = await this.inspectImage(ref); return img?.Id ?? null; }
  async verifyTagResolvesTo(ref, expected) {
    const id = await this.imageIdOf(ref);
    if (id !== expected) throw new Error(`${ref} resolves to ${id}, expected ${expected}`);
    return id;
  }
  async tagImage(id, repo, tag) {
    if (!this.images.has(id)) throw new Error(`no such image ${id}`);
    this.tags.set(`${repo}:${tag}`, id);
  }
  async deleteImage(id) {
    if (!this.images.delete(id)) { const e = new Error('not found'); e.status = 404; throw e; }
  }
  async findAppContainer() {
    const managed = parseManaged(fs.readFileSync(this.envPath, 'utf8'));
    const imageId = this.tags.get(managed.MOLECULE_IMAGE) || DEPLOYED_ID;
    return { Id: this.containerId, Image: imageId,
      State: { Running: this.running, Status: this.running ? 'running' : 'exited',
        StartedAt: this.startedAt },
      NetworkSettings: { Ports: { '8080/tcp': [{ HostIp: '0.0.0.0', HostPort: '7689' }] } } };
  }
  async listContainers() {
    return [{ Id: this.containerId,
      Ports: [{ PrivatePort: 8080, PublicPort: 7689, Type: 'tcp' }] }];
  }
  async assertSoleDataWriter(volume, allowed) {
    this.soleWriterCalls.push({ volume, allowed, helperRuns: this.helperRuns.length,
      composeCalls: [...(this.composeCalls || [])] });
    if (this.rogueWriter) throw new Error('sole-data-writer violation: rogue also mounts RW');
    return allowed ? [allowed] : [];
  }
  async pruneBuildCache() { this.pruneCalls++; if (this.onPrune) this.onPrune(); return { SpaceReclaimed: 4096 }; }
  async runHelper({ helperImageId, cmd, mounts, labels, onCreated }) {
    const spec = helperSpec({ helperImageId, cmd, mounts, labels });
    auditHelperSpec(spec, { helperImageId }); // real audit on every fake run
    this.helperRuns.push({ cmd, mounts, image: helperImageId });
    if (onCreated) await onCreated('helper-' + this.helperRuns.length, spec);
    const joined = cmd.join(' ');
    if (joined.includes('backup-probe.mjs')) {
      const name = cmd[cmd.length - 2].split('/').pop();
      const nonce = cmd[cmd.length - 1];
      const file = path.join(this.backupsDir, name);
      fs.writeFileSync(file, nonce + '\n', { mode: 0o640 });
      fs.chmodSync(file, 0o640);
      const st = fs.lstatSync(file);
      return { containerId: 'h', exitCode: 0, logs: JSON.stringify({
        ok: true, path: cmd[cmd.length - 2], uid: st.uid, gid: st.gid,
        mode: st.mode & 0o777, size: st.size }) };
    }
    if (joined.includes('db-size.mjs')) {
      return { containerId: 'h', exitCode: 0, logs: JSON.stringify({
        ok: true, db: this.dbBytes ?? 0, '-wal': this.walBytes ?? 0,
        '-shm': 0, totalBytes: (this.dbBytes ?? 0) + (this.walBytes ?? 0) }) };
    }
    if (joined.includes('backup-fallback.mjs')) {
      // Primary quiesced-copy backup (direct RO --backup-db is gone:
      // WAL + RO mount has no writable -shm, live op13d0dfd2).
      const name = cmd[cmd.length - 1].split('/').pop();
      const file = path.join(this.backupsDir, name);
      execFileSync('sqlite3', [file,
        'CREATE TABLE schema_migrations(version INTEGER); INSERT INTO schema_migrations VALUES (28);']);
      fs.chmodSync(file, 0o640);
      return { containerId: 'h', exitCode: 0, logs: '' };
    }
    if (joined.includes('--db-schema-version')) {
      return { containerId: 'h', exitCode: 0, logs: JSON.stringify({ schemaVersion: 29 }) };
    }
    if (joined.includes('--rollback-decision')) {
      const flag = (n) => cmd[cmd.indexOf(n) + 1];
      const candSchema = flag('--candidate-schema');
      const maxRollback = flag('--max-rollback-schema');
      const accepted = flag('--candidate-accepted-writes') === 'true' ? '1' : '0';
      const migFailed = flag('--migration-failed') === 'true' ? '1' : '0';
      const backupAvail = flag('--verified-backup-available') === 'true' ? '1' : '0';
      let decision = 'recovery';
      if (accepted === '1') decision = 'recovery';
      else if (migFailed === '1') decision = 'restart_previous';
      else if (Number(candSchema) <= Number(maxRollback)) decision = 'restart_previous';
      else if (backupAvail === '1') decision = 'restore_backup_then_restart_previous';
      return { containerId: 'h', exitCode: 0, logs: JSON.stringify({ decision, ruleVersion: 1 }) };
    }
    if (joined.includes('restore.mjs')) { if (this.onRestore) this.onRestore(); return { containerId: 'h', exitCode: 0, logs: '{"ok":true}' }; }
    return { containerId: 'h', exitCode: 0, logs: '' };
  }
}

class FakeCompose {
  constructor(docker) { this.docker = docker; this.calls = []; }
  async renderConfig() {
    return 'services:\n  molecule-web:\n    image: molecule-web:aaaaaaaaaaaa\n' +
      '    cap_add:\n      - SETUID\n      - SETGID\n      - CHOWN\n      - FOWNER\n      - KILL\n';
  }
  contextRecord() { return { projectName: 'mol', projectDirectory: '/proj' }; }
  async stopService() { this.calls.push('stop'); this.docker.running = false; }
  async upService() {
    this.calls.push('up'); this.docker.running = true;
    this.docker.containerId = `app-container-${++this.docker.containerSeq}`;
    this.docker.startedAt = new Date(Date.now() + 3600e3 + this.docker.containerSeq * 1000).toISOString(); // ahead of fake-clock jumps in tests
  }
  async buildCandidate({ candidateCommit }) {
    this.calls.push('build');
    this.docker.images.set(CANDIDATE_ID, {
      Id: CANDIDATE_ID, Size: 1100,
      Config: { Labels: { 'org.opencontainers.image.revision': candidateCommit },
        Env: [`MOLECULE_COMMIT=${candidateCommit}`], User: '',
        Entrypoint: ['node', 'scripts/entrypoint.mjs'] },
    });
    this.docker.tags.set(commitTag(candidateCommit), CANDIDATE_ID);
    return { tag: commitTag(candidateCommit), outputTail: '' };
  }
}

class FakeEngine {
  constructor({ healthFailsForCandidate = false, candidateSchema = 29 } = {}) {
    this.state = 'verifying';
    this.healthFailsForCandidate = healthFailsForCandidate;
    this.candidateSchema = candidateSchema;
    this.outcome = null;
    this.manifest = {
      version: '1.1.0', commit: CANDIDATE, previousCommit: DEPLOYED,
      components: ['engine'], buildTargets: ['cargo'], engineRestart: true,
      electronRestart: false, rendererReload: false, migrationRequired: true,
      minCompatibleSchema: 28, maxRollbackSchema: 28, longStartup: false,
    };
  }
  op() {
    return {
      operationId: 'op1', state: this.state, candidateCommit: CANDIDATE,
      previousCommit: DEPLOYED, manifest: this.manifest, tag: null,
    };
  }
  async authMe() { return { username: 'admin', permissions: ['update:admin'] }; }
  async status() { return { operation: this.op(), deployment: { schemaVersion: 28, instanceId: 'db-instance-1', commit: CANDIDATE } }; }
  async setStage(opId, stage) { this.state = stage; return { operation: this.op() }; }
  async beginMaintenance() { this.state = 'maintenance'; return {}; }
  async handover() { this.handoverCalls = (this.handoverCalls || 0) + 1; return { released: true, runningNodes: 0, releasedInstances: 0 }; }
  async health(opId, expectedCommit) {
    if (this.state === 'migrating') this.state = 'validating';
    if (expectedCommit === CANDIDATE && this.healthFailsForCandidate) {
      return { passed: false, schemaVersion: this.candidateSchema, commit: expectedCommit, layers: [
        { name: 'gate', passed: false, detail: 'gated-inconsistent: attestation lags database' },
        { name: 'version', passed: true, detail: 'ok' }] };
    }
    return { passed: true, gated: false, schemaVersion: expectedCommit === CANDIDATE ? this.candidateSchema : 28,
      commit: expectedCommit, layers: [] };
  }
  async recordOutcome(opId, outcome) {
    this.state = outcome; this.outcome = outcome;
    return { operation: this.op() };
  }
  async signedCall(method) {
    // Reconstruction lands the operation in rolled_back (finalState).
    if (method === 'update.reconstruct') this.state = 'rolled_back';
    return { ok: true, method };
  }
}

function setup({ healthFailsForCandidate = false, candidateSchema = 29, freeBytes = 10 ** 12 } = {}) {
  const statfsState = { free: freeBytes };
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'updater-orch-'));
  const projectDirectory = path.join(dir, 'proj');
  for (const d of ['keys', 'journal', 'backups', 'control', 'build', 'repo', 'sentinel', 'proj']) {
    fs.mkdirSync(path.join(dir, d), { recursive: true });
  }
  const envPath = path.join(projectDirectory, '.env');
  fs.writeFileSync(envPath, `OPERATOR_SECRET=keep-me\nMOLECULE_IMAGE=${commitTag(DEPLOYED)}\n`);
  const composeFile = path.join(projectDirectory, 'docker-compose.yml');
  fs.writeFileSync(composeFile,
    'services:\n  molecule-web:\n    image: ${MOLECULE_IMAGE:-molecule-web:current}\n');
  const cfg = {
    production: false, keysDir: path.join(dir, 'keys'),
    journalDir: path.join(dir, 'journal'), backupsDir: path.join(dir, 'backups'),
    controlDir: path.join(dir, 'control'), buildDir: path.join(dir, 'build'),
    repoDir: path.join(dir, 'repo'), projectDirectory,
    sentinelDir: path.join(dir, 'sentinel'), dataDir: path.join(dir, 'data'),
    dataVolumeName: 'molecule-data', backupsVolumeName: 'molecule-updater-backups',
    projectName: 'mol', composeFiles: [composeFile], envFiles: [], profiles: ['updater'],
    service: 'molecule-web', helperImageId: HELPER_ID,
    expectedEngineUid: process.getuid(), expectedRpcGid: process.getgid(),
    sidecarUid: process.getuid(), operatorUid: process.getuid() === 0 ? 1000 : process.getuid(),
    buildTimeoutMs: 60000, drainTimeoutMs: 5000, pollMs: 1,
    layerCacheFactor: 2, headroomBytes: 1024, sqliteBin: 'sqlite3',
    appHealthUrl: 'http://unused/health', env: {},
  };
  const journal = new Journal(path.join(cfg.journalDir, 'journal.jsonl')).load();
  const keys = KeyMaterial.generate();
  const identity = {
    deploymentId: 'instance-1', adoptionRecordHash: 'a'.repeat(64), controlVolumeId: 'uuid-1',
  };
  const adoption = { deployedCommit: DEPLOYED, deployedImageId: DEPLOYED_ID, ...identity };
  try { fs.chownSync(envPath, cfg.operatorUid, cfg.expectedRpcGid); } catch {}
  fs.chmodSync(envPath, 0o640);
  fs.chmodSync(cfg.backupsDir, 0o2770);
  const docker = new FakeDocker(envPath);
  docker.backupsDir = cfg.backupsDir;
  const compose = new FakeCompose(docker);
  docker.composeCalls = compose.calls;
  const engine = new FakeEngine({ healthFailsForCandidate, candidateSchema });
  // Restored backup reverts the operation row to maintenance.
  docker.onRestore = () => { engine.state = 'maintenance'; };
  const gate = new GateManager({ journal, keys, controlDir: cfg.controlDir, identity });
  const approvals = new ApprovalStore({ journal, keys });
  const retention = new Retention({ journal, docker });
  const orchestrator = new UpdateOrchestrator({
    cfg, journal, keys, docker, compose, engine, gate, approvals, retention,
    identity, adoption,
    sleep: async () => {},
    statfsFn: () => ({ bavail: statfsState.free, bsize: 1 }),
    fetchHealth: async () => true,
    provenanceFn: async () => ({ remoteUrl: 'canonical', head: CANDIDATE, clean: true }),
  });
  orchestrator.reconciled = true;
  orchestrator.advanceRepoVolume = async (operationId, candidateCommit) => ({ ok: true, candidateCommit });
  return { dir, cfg, journal, keys, docker, compose, engine, gate, approvals, retention, orchestrator, envPath, statfsState };
}

async function approve(s) {
  // ApprovalStore.witness uses engine.authMe + status; FakeEngine has both.
  const engineAdapter = {
    authMe: () => s.engine.authMe(),
    status: () => s.engine.status(),
  };
  return s.approvals.witness({
    operationId: 'op1', candidateCommit: CANDIDATE,
    sessionToken: 'tok', engine: engineAdapter,
  });
}

test('full D4 promotion: gate, backup, candidate, provisional+final, aliases, journal chain', async () => {
  const s = setup();
  await approve(s);
  const accepted = await s.orchestrator.acceptRun('op1', { wait: true });
  assert.equal(accepted.accepted, true);
  assert.equal(s.orchestrator.lastResult.outcome, 'promoted', JSON.stringify(s.orchestrator.lastResult)+' journal:'+JSON.stringify(s.journal.records.filter(r=>r.action==='execute-failure')));
  assert.equal(s.gate.gatePresent(), false);
  assert.equal(s.gate.readAttestation().gateState, 'absent');
  assert.equal(s.docker.tags.get('molecule-web:current'), CANDIDATE_ID);
  assert.equal(s.docker.tags.get('molecule-web:previous'), DEPLOYED_ID);
  assert.equal(s.docker.tags.get('molecule-web:staged'), CANDIDATE_ID);
  const env = fs.readFileSync(s.envPath, 'utf8');
  assert.match(env, /OPERATOR_SECRET=keep-me/);
  assert.equal(parseManaged(env).MOLECULE_IMAGE, commitTag(CANDIDATE));
  assert.equal(parseManaged(env).MOLECULE_START_MAINTENANCE, '0');
  // Every helper one-off used the exact helper image, never candidate.
  assert.ok(s.docker.helperRuns.length >= 1);
  assert.ok(s.docker.helperRuns.every((r) => r.image === HELPER_ID));
  // Backup verified by sidecar's own sqlite3 and journaled with hash.
  const backupRec = s.journal.last((r) => r.kind === 'backup-verified');
  assert.match(backupRec.sha256, /^[0-9a-f]{64}$/);
  assert.equal(backupRec.schemaVersion, 28);
  // Journal chain intact after the whole run; no dangling intents
  // except env-update intents resolved by envfile outcomes.
  const reloaded = new Journal(s.journal.file).load();
  assert.equal(reloaded.headHash, s.journal.headHash);
  const soleLabels = s.journal.records
    .filter((r) => r.action === 'sole-data-writer-verified').map((r) => r.label);
  assert.ok(soleLabels.includes('before-backup'), JSON.stringify(soleLabels));
  assert.ok(soleLabels.includes('before-candidate'), JSON.stringify(soleLabels));
  assert.ok(soleLabels.indexOf('before-backup') < soleLabels.indexOf('before-candidate'));
  // Terminal run refused on re-accept.
  await assert.rejects(s.orchestrator.acceptRun('op1'), /terminal/);
});

test('live 2ba538d shape: migrationRequired (Unknown paths) but schema == maxRollback promotes', async () => {
  // Candidate latest schema == deployed == maxRollbackSchema (30 live,
  // 28 here); manifest migrationRequired is conservative, no bump.
  const s = setup({ candidateSchema: 28 });
  s.engine.manifest.components = ['engine', 'unknown'];
  await approve(s);
  await s.orchestrator.acceptRun('op1', { wait: true });
  assert.equal(s.orchestrator.lastResult.outcome, 'promoted',
    JSON.stringify(s.orchestrator.lastResult));
  assert.equal(s.gate.gatePresent(), false);
  // Unit boundaries of the same rule.
  const o = s.orchestrator;
  assert.equal(o.candidateSchemaFailure({ schemaVersion: 28 }, s.engine.manifest, { schemaVersion: 28 }), null);
  assert.match(o.candidateSchemaFailure({ schemaVersion: 27 }, s.engine.manifest, { schemaVersion: 28 }), /below/);
  assert.match(o.candidateSchemaFailure({ schemaVersion: 28 },
    { ...s.engine.manifest, targetSchemaVersion: 29 }, { schemaVersion: 28 }), /target schema 29/);
  assert.match(o.candidateSchemaFailure({ schemaVersion: 29 },
    { ...s.engine.manifest, migrationRequired: false }, { schemaVersion: 28 }), /without migrationRequired/);
});

test('schema expectation matrix: migrations/data-only/conservative/floor/conflicts', async () => {
  const s = setup({ candidateSchema: 28 });
  const o = s.orchestrator;
  const base = { ...s.engine.manifest, components: ['engine'], migrationRequired: false };
  const backup = { schemaVersion: 28 };
  const check = (schema, manifest, bk = backup) =>
    o.candidateSchemaFailure({ schemaVersion: schema }, manifest, bk);
  const cases = [
    // [name, schema, manifest, backup, expected: null | regex]
    ['unchanged equal promotes', 28, base, backup, null],
    ['unchanged bumped refused', 29, base, backup, /without migrationRequired/],
    ['below floor refused', 27, { ...base, migrationRequired: true }, backup, /below/],
    // Conservative Unknown, no migrations component: equal or bumped.
    ['conservative equal promotes', 28,
      { ...base, components: ['engine', 'unknown'], migrationRequired: true }, backup, null],
    ['conservative bumped promotes', 29,
      { ...base, components: ['engine', 'unknown'], migrationRequired: true }, backup, null],
    // Migrations component, no target: bump expected/unknown.
    ['migrations unchanged refused (legacy)', 28,
      { ...base, components: ['migrations'], migrationRequired: true }, backup, /components include migrations/],
    ['migrations bumped promotes (legacy)', 29,
      { ...base, components: ['migrations'], migrationRequired: true }, backup, null],
    ['migrations unknown unchanged refused', 28,
      { ...base, components: ['migrations'], migrationRequired: true, schemaExpectation: 'unknown' },
      backup, /components include migrations/],
    ['migrations bump-expectation unchanged refused', 28,
      { ...base, components: ['migrations'], migrationRequired: true, schemaExpectation: 'bump' },
      backup, /did not advance|components include migrations/],
    ['migrations bump-expectation bumped promotes', 29,
      { ...base, components: ['migrations'], migrationRequired: true, schemaExpectation: 'bump' },
      backup, null],
    // Declared data-only policy is the exception.
    ['migrations data-only equal promotes', 28,
      { ...base, components: ['migrations'], migrationRequired: true, schemaExpectation: 'data-only' },
      backup, null],
    ['migrations data-only bumped refused', 29,
      { ...base, components: ['migrations'], migrationRequired: true, schemaExpectation: 'data-only' },
      backup, /schemaExpectation is data-only/],
    ['migrations unchanged-expectation equal refused (needs data-only/target)', 28,
      { ...base, components: ['migrations'], migrationRequired: true, schemaExpectation: 'unchanged' },
      backup, /components include migrations/],
    // Exact target governs, incl. target at floor with migrations.
    ['migrations target-at-floor equal promotes', 28,
      { ...base, components: ['migrations'], migrationRequired: true, targetSchemaVersion: 28 },
      backup, null],
    ['target bump hit promotes', 29,
      { ...base, migrationRequired: true, targetSchemaVersion: 29 }, backup, null],
    ['target bump missed refused', 28,
      { ...base, migrationRequired: true, targetSchemaVersion: 29 }, backup, /target schema 29/],
    ['alias schemaVersion target hit promotes', 29,
      { ...base, migrationRequired: true, schemaVersion: 29 }, backup, null],
    ['agreeing target+alias promotes', 29,
      { ...base, migrationRequired: true, targetSchemaVersion: 29, schemaVersion: 29 }, backup, null],
    ['conflicting target+alias refused even when schema matches one', 29,
      { ...base, migrationRequired: true, targetSchemaVersion: 29, schemaVersion: 28 },
      backup, /conflicts with schemaVersion/],
    ['non-integer target refused', 28,
      { ...base, targetSchemaVersion: '29' }, backup, /not an integer/],
    ['bump expectation conflicts target-at-floor', 28,
      { ...base, migrationRequired: true, schemaExpectation: 'bump', targetSchemaVersion: 28 },
      backup, /conflicts with target/],
    ['data-only conflicts target-above-floor', 29,
      { ...base, components: ['migrations'], migrationRequired: true,
        schemaExpectation: 'data-only', targetSchemaVersion: 29 },
      backup, /conflicts with target/],
    ['unknown expectation value refused', 28,
      { ...base, schemaExpectation: 'maybe' }, backup, /not recognised/],
    ['explicit unknown without migrationRequired bumped refused', 29,
      { ...base, schemaExpectation: 'unknown' }, backup, /without migrationRequired/],
    ['explicit bump without migrationRequired bumped promotes', 29,
      { ...base, schemaExpectation: 'bump' }, backup, null],
    ['explicit bump without migrationRequired equal refused', 28,
      { ...base, schemaExpectation: 'bump' }, backup, /did not advance/],
    // Floor unknown fails closed (no backup schema, no maxRollback).
    ['floor null refused equal', 28,
      { ...base, maxRollbackSchema: undefined }, {}, /floor unknown/],
    ['floor null refused bumped', 29,
      { ...base, maxRollbackSchema: null, migrationRequired: true }, null, /floor unknown/],
    ['floor from maxRollback when backup missing', 28, base, {}, null],
    ['floor is max(backup, maxRollback)', 28,
      { ...base, maxRollbackSchema: 30, migrationRequired: true }, backup, /below/],
  ];
  for (const [name, schema, manifest, bk, expected] of cases) {
    const got = check(schema, manifest, bk);
    if (expected === null) assert.equal(got, null, `${name}: ${got}`);
    else assert.match(got ?? '', expected, name);
  }
});

test('migrations component with unchanged schema rolls back, data-only promotes', async () => {
  const s = setup({ candidateSchema: 28 });
  s.engine.manifest.components = ['engine', 'migrations'];
  await approve(s);
  await s.orchestrator.acceptRun('op1', { wait: true });
  assert.equal(s.orchestrator.lastResult.outcome, 'rolled_back',
    JSON.stringify(s.orchestrator.lastResult));
  assert.match(s.orchestrator.lastResult.reason, /components include migrations/);
  assert.equal(s.gate.gatePresent(), false);

  const s2 = setup({ candidateSchema: 28 });
  s2.engine.manifest.components = ['engine', 'migrations'];
  s2.engine.manifest.schemaExpectation = 'data-only';
  await approve(s2);
  await s2.orchestrator.acceptRun('op1', { wait: true });
  assert.equal(s2.orchestrator.lastResult.outcome, 'promoted',
    JSON.stringify(s2.orchestrator.lastResult));
  assert.equal(s2.gate.gatePresent(), false);
});

test('run acceptance idempotent while running; approval required', async () => {
  const s = setup();
  await assert.rejects(s.orchestrator.acceptRun('op1'), /no valid.*approval/);
  s.orchestrator.runningOperationId = 'op1';
  const again = await s.orchestrator.acceptRun('op1');
  assert.deepEqual(again, { accepted: true, operationId: 'op1', alreadyRunning: true });
});

test('health failure after migration: restore-backup rollback, gate cleared, previous serving', async () => {
  const s = setup({ healthFailsForCandidate: true });
  // Health deadline would spin: pollHealth loops until deadline with
  // instant sleep; shrink by making clock jump after candidate start.
  let jumps = 0;
  const realClock = () => new Date();
  s.orchestrator.clock = () => (jumps++ > 200 ? new Date(Date.now() + 3600e3) : realClock());
  await approve(s);
  await s.orchestrator.acceptRun('op1', { wait: true });
  assert.equal(s.orchestrator.lastResult.outcome, 'rolled_back');
  assert.equal(s.orchestrator.lastResult.decision, 'restore_backup_then_restart_previous');
  assert.equal(s.gate.gatePresent(), false);
  assert.equal(s.gate.readAttestation().gateState, 'absent');
  assert.equal(s.gate.readAttestation().operationState, 'rolled_back');
  assert.equal(parseManaged(fs.readFileSync(s.envPath, 'utf8')).MOLECULE_IMAGE, commitTag(DEPLOYED));
  // Rollback resets maintenance env + recreates previous ungated,
  // and the candidate failure reason (failing layer) is surfaced.
  assert.equal(parseManaged(fs.readFileSync(s.envPath, 'utf8')).MOLECULE_START_MAINTENANCE, '0');
  assert.match(s.orchestrator.lastResult.reason, /gate: gated-inconsistent/);
  assert.equal(s.orchestrator.lastResult.ungatedRestart.ok, true);
  assert.ok(s.orchestrator.liveLog.snapshot().lines.some((l) => /candidate failed:.*gate:/.test(l)));
  assert.ok(s.orchestrator.liveLog.snapshot().lines.some((l) => /rolled back; gate cleared/.test(l)));
  const cmds = s.docker.helperRuns.map((r) => r.cmd.join(' '));
  assert.ok(cmds.some((c) => c.includes('--rollback-decision')));
  assert.ok(cmds.some((c) => c.includes('restore.mjs')));
  // Restore one-off is the only RW data mount; decision has no mounts.
  const decisionRun = s.docker.helperRuns.find((r) => r.cmd.join(' ').includes('--rollback-decision'));
  assert.equal(decisionRun.mounts.length, 0);
  const restoreRun = s.docker.helperRuns.find((r) => r.cmd.join(' ').includes('restore.mjs'));
  assert.equal(restoreRun.mounts.find((m) => m.Target === '/data').ReadOnly, false);
  assert.equal(restoreRun.mounts.find((m) => m.Target === '/backups').ReadOnly, true);
});


test('candidate socket race: peercred ENOENT on set-stage migrating retries, promotes (live 0be49657)', async () => {
  const s = setup();
  let migratingAttempts = 0;
  const origSetStage = s.engine.setStage.bind(s.engine);
  s.engine.setStage = async (opId, stage) => {
    if (stage === 'migrating' && ++migratingAttempts <= 2) {
      throw new Error('peercred helper exit 3: peercred: connect failed: [Errno 2] No such file or directory');
    }
    return origSetStage(opId, stage);
  };
  await approve(s);
  await s.orchestrator.acceptRun('op1', { wait: true });
  assert.equal(s.orchestrator.lastResult.outcome, 'promoted', JSON.stringify(s.orchestrator.lastResult));
  assert.equal(migratingAttempts, 3);
  const waits = s.journal.records.filter((r) => r.action === 'engine-socket-wait');
  assert.equal(waits.length, 2);
  assert.ok(waits.every((r) => r.stage === 'migrating'));
  const ready = s.journal.last((r) => r.action === 'engine-socket-ready');
  assert.equal(ready.attempts, 3);
  assert.equal(s.journal.records.some((r) => r.action === 'rollback-start'), false);
});

test('rollback set-stage tolerates engine down: journaled, rollback proceeds', async () => {
  const s = setup({ healthFailsForCandidate: true });
  s.cfg.rollbackStageWaitMs = 50;
  s.cfg.rollbackStageMaxAttempts = 3;
  const origSetStage = s.engine.setStage.bind(s.engine);
  s.engine.setStage = async (opId, stage) => {
    if (stage === 'rolling_back') {
      throw new Error('peercred helper exit 3: peercred: connect failed: [Errno 111] Connection refused');
    }
    return origSetStage(opId, stage);
  };
  let jumps = 0;
  const realClock = () => new Date();
  s.orchestrator.clock = () => (jumps++ > 200 ? new Date(Date.now() + 3600e3) : realClock());
  await approve(s);
  await s.orchestrator.acceptRun('op1', { wait: true });
  assert.equal(s.orchestrator.lastResult.outcome, 'rolled_back');
  const unrecorded = s.journal.last((r) => r.action === 'rolling-back-stage-unrecorded');
  assert.ok(unrecorded, 'rolling-back stage failure journaled');
  assert.equal(unrecorded.attempts, 3);
  assert.equal(s.gate.gatePresent(), false);
});

test('engine socket wait: deadline and container-exit fail, non-transient never retries', async () => {
  assert.equal(isTransientEngineSocketError(new Error('peercred: connect failed: [Errno 2] No such file or directory')), true);
  assert.equal(isTransientEngineSocketError(new Error('connect ECONNREFUSED /rpc/engine.sock')), true);
  assert.equal(isTransientEngineSocketError(new Error('peer uid 10001 != expected 10002')), false);
  const s = setup();
  s.orchestrator.opState = 'maintenance';
  let calls = 0;
  s.engine.setStage = async () => { calls++; throw new Error('peercred: connect failed: [Errno 2] No such file or directory'); };
  await assert.rejects(
    s.orchestrator.setStageWaitingForEngine('op1', 'migrating', {
      deadline: new Date(Date.now() + 60000), maxAttempts: 3 }),
    /engine socket not ready for stage migrating after 3 attempt/);
  assert.equal(calls, 3);
  // Container exited: fail immediately, no further retries.
  calls = 0;
  s.docker.running = false;
  await assert.rejects(
    s.orchestrator.setStageWaitingForEngine('op1', 'migrating', {
      deadline: new Date(Date.now() + 60000), containerId: s.docker.containerId, maxAttempts: 60 }),
    /exited while waiting for engine socket/);
  assert.equal(calls, 1);
  // Non-transient: single attempt.
  calls = 0;
  s.engine.setStage = async () => { calls++; throw new Error('maintenanceAuth signature invalid'); };
  await assert.rejects(
    s.orchestrator.setStageWaitingForEngine('op1', 'migrating', {
      deadline: new Date(Date.now() + 60000), maxAttempts: 60 }),
    /signature invalid/);
  assert.equal(calls, 1);
});

test('helper-only one-off audit rejects candidate image, network, socket, keys mounts', () => {
  const good = helperSpec({ helperImageId: HELPER_ID, cmd: ['true'], mounts: [] });
  assert.equal(auditHelperSpec(good, { helperImageId: HELPER_ID }), true);
  const candidate = helperSpec({ helperImageId: CANDIDATE_ID, cmd: ['true'], mounts: [] });
  assert.throws(() => auditHelperSpec(candidate, { helperImageId: HELPER_ID }), /exact pinned helper/);
  const net = helperSpec({ helperImageId: HELPER_ID, cmd: ['true'], mounts: [] });
  net.HostConfig.NetworkMode = 'bridge';
  assert.throws(() => auditHelperSpec(net, { helperImageId: HELPER_ID }), /network must be none/);
  const sock = helperSpec({ helperImageId: HELPER_ID, cmd: ['true'], mounts: [
    { Type: 'bind', Source: '/var/run/docker.sock', Target: '/var/run/docker.sock' }] });
  assert.throws(() => auditHelperSpec(sock, { helperImageId: HELPER_ID }), /Docker socket/);
  const keysMount = helperSpec({ helperImageId: HELPER_ID, cmd: ['true'], mounts: [
    { Type: 'volume', Source: 'molecule-updater-keys', Target: '/keys' }] });
  assert.throws(() => auditHelperSpec(keysMount, { helperImageId: HELPER_ID }), /must not mount \/keys/);
});

test('retention: external deletion consequences, deadline-only pruning', async () => {
  const s = setup();
  const past = new Date(Date.now() - 1000).toISOString();
  const future = new Date(Date.now() + 3600e3).toISOString();
  await s.retention.recordRetained({ imageId: DEPLOYED_ID, role: 'historical-retained', deadlineISO: future });
  // External deletion before deadline.
  s.docker.images.delete(DEPLOYED_ID);
  let breaches = await s.retention.verifyRetained();
  assert.equal(breaches.length, 1);
  assert.equal(breaches[0].consequence, 'breach-ack-required');
  // Not eligible before deadline: prune does nothing.
  assert.deepEqual(await s.retention.pruneEligible(), []);

  const s2 = setup();
  await s2.retention.recordRetained({ imageId: DEPLOYED_ID, role: 'historical-retained', deadlineISO: past });
  const deleted = await s2.retention.pruneEligible();
  assert.deepEqual(deleted, [DEPLOYED_ID]);
  assert.equal(s2.docker.images.has(DEPLOYED_ID), false);
  // Current role never pruned here even past deadline.
  const s3 = setup();
  await s3.retention.recordRetained({ imageId: DEPLOYED_ID, role: 'current', deadlineISO: past });
  assert.deepEqual(await s3.retention.pruneEligible(), []);
  // Rollback image missing -> gated recovery consequence.
  const s4 = setup();
  await s4.retention.recordRetained({ imageId: DEPLOYED_ID, role: 'rollback', deadlineISO: future });
  s4.docker.images.delete(DEPLOYED_ID);
  breaches = await s4.retention.verifyRetained();
  assert.equal(breaches[0].consequence, 'gated-recovery');
});

test('disk: staged candidate image reused, no rebuild, headroom-only need', async () => {
  // Free 2000 < build need (1000*2+1024) but > headroom 1024:
  // live #35 retry after post-build disk failure.
  const s = setup({ freeBytes: 2000 });
  s.docker.images.set(CANDIDATE_ID, {
    Id: CANDIDATE_ID, Size: 1100,
    Config: { Labels: { 'org.opencontainers.image.revision': CANDIDATE },
      Env: [`MOLECULE_COMMIT=${CANDIDATE}`], User: '',
      Entrypoint: ['node', 'scripts/entrypoint.mjs'] },
  });
  s.docker.tags.set(commitTag(CANDIDATE), CANDIDATE_ID);
  s.docker.tags.set('molecule-web:staged', CANDIDATE_ID);
  await approve(s);
  await s.orchestrator.acceptRun('op1', { wait: true });
  assert.equal(s.orchestrator.lastResult.outcome, 'promoted', JSON.stringify(s.orchestrator.lastResult));
  assert.ok(!s.compose.calls.includes('build'), 'candidate must not be rebuilt');
  const reuse = s.journal.last((r) => r.action === 'candidate-image-reuse-check');
  assert.equal(reuse.reused, true);
  assert.equal(s.journal.last((r) => r.action === 'candidate-built').reused, true);
  const pre = s.journal.find((r) => r.action === 'disk-preflight' && r.phase === 'pre-build').pop();
  assert.equal(pre.buildRequired, false);
  assert.equal(pre.checks.find((c) => c.fs === 'daemon').need, 1024);
});

test('disk: candidate tag with wrong revision label is rebuilt, not reused', async () => {
  const s = setup();
  s.docker.images.set(CANDIDATE_ID, {
    Id: CANDIDATE_ID, Size: 1100,
    Config: { Labels: { 'org.opencontainers.image.revision': 'd'.repeat(40) } },
  });
  s.docker.tags.set(commitTag(CANDIDATE), CANDIDATE_ID);
  await approve(s);
  await s.orchestrator.acceptRun('op1', { wait: true });
  assert.equal(s.orchestrator.lastResult.outcome, 'promoted', JSON.stringify(s.orchestrator.lastResult));
  assert.ok(s.compose.calls.includes('build'));
  const reuse = s.journal.last((r) => r.action === 'candidate-image-reuse-check');
  assert.equal(reuse.reused, false);
  assert.match(reuse.reason, /revision label/);
});

test('disk: post-build need is headroom only; builder-cache prune retry recovers', async () => {
  const s = setup({ freeBytes: 10000 });
  const origBuild = s.compose.buildCandidate.bind(s.compose);
  s.compose.buildCandidate = async (args) => {
    const r = await origBuild(args);
    s.statfsState.free = 500; // build cache consumed the disk
    return r;
  };
  s.docker.onPrune = () => { s.statfsState.free = 5000; };
  await approve(s);
  await s.orchestrator.acceptRun('op1', { wait: true });
  assert.equal(s.orchestrator.lastResult.outcome, 'promoted', JSON.stringify(s.orchestrator.lastResult));
  assert.equal(s.docker.pruneCalls, 1);
  assert.ok(s.journal.last((r) => r.action === 'builder-cache-pruned'));
  const post = s.journal.find((r) => r.action === 'disk-preflight' && r.phase === 'post-build').pop();
  assert.equal(post.buildRequired, false);
  assert.equal(post.checks.find((c) => c.fs === 'daemon').need, 1024);
});

test('disk: post-build free above headroom passes without prune (live 1.08G case)', async () => {
  const s = setup({ freeBytes: 10000 });
  const origBuild = s.compose.buildCandidate.bind(s.compose);
  s.compose.buildCandidate = async (args) => {
    const r = await origBuild(args);
    s.statfsState.free = 1500; // > headroom, << old 2x-image need
    return r;
  };
  await approve(s);
  await s.orchestrator.acceptRun('op1', { wait: true });
  assert.equal(s.orchestrator.lastResult.outcome, 'promoted', JSON.stringify(s.orchestrator.lastResult));
  assert.equal(s.docker.pruneCalls, 0);
});

test('handover: real engine shape {released,runningNodes} completes drain (live fede384)', async () => {
  assert.equal(isHandoverComplete({ released: true, runningNodes: 0, releasedInstances: 2 }), true);
  assert.equal(isHandoverComplete({ released: false, runningNodes: 3 }), false);
  assert.equal(isHandoverComplete({ error: 'boom' }), false);
  assert.match(handoverWaitReason({ released: false, runningNodes: 3 }), /3 workflow/);
  const s = setup();
  await approve(s);
  await s.orchestrator.acceptRun('op1', { wait: true });
  assert.equal(s.orchestrator.lastResult.outcome, 'promoted', JSON.stringify(s.orchestrator.lastResult));
  assert.equal(s.engine.handoverCalls, 1);
  const drained = s.journal.last((r) => r.action === 'handover-drained');
  assert.equal(drained.attempts, 1);
  assert.equal(drained.result.released, true);
});

test('handover: waits while runningNodes>0, then promotes; wait reason in live log', async () => {
  const s = setup();
  let calls = 0;
  s.engine.handover = async () => (++calls < 3
    ? { released: false, runningNodes: 2, releasedInstances: 0, reason: '2 workflow node(s) still actively executing' }
    : { released: true, runningNodes: 0, releasedInstances: 1 });
  await approve(s);
  await s.orchestrator.acceptRun('op1', { wait: true });
  assert.equal(s.orchestrator.lastResult.outcome, 'promoted', JSON.stringify(s.orchestrator.lastResult));
  assert.equal(calls, 3);
  assert.ok(s.orchestrator.liveLog.snapshot().lines.some((l) => /waiting for drain/.test(l)));
});

test('handover: drain timeout surfaces last reason, gate cleared, no promotion', async () => {
  const s = setup();
  s.cfg.drainTimeoutMs = 30;
  s.orchestrator.sleep = async () => { await new Promise((r) => setTimeout(r, 10)); };
  s.engine.handover = async () => ({ released: false, runningNodes: 5, releasedInstances: 0 });
  await approve(s);
  await s.orchestrator.acceptRun('op1', { wait: true });
  assert.equal(s.orchestrator.lastResult.outcome, 'failed');
  assert.match(s.orchestrator.lastResult.reason, /drain timeout after \d+ handover poll/);
  assert.match(s.orchestrator.lastResult.reason, /5 workflow/);
  assert.equal(s.gate.gatePresent(), false);
  assert.ok(s.journal.last((r) => r.action === 'handover-drain-timeout'));
  assert.ok(!s.compose.calls.includes('stop'));
});

test('healthFailureReason surfaces failing layers / http / rpc error', () => {
  assert.match(healthFailureReason({ passed: false, layers: [
    { name: 'version', passed: false, detail: 'MOLECULE_COMMIT x != y' }] }),
    /version: MOLECULE_COMMIT x != y/);
  assert.match(healthFailureReason({ passed: true, layers: [] }, false), /HTTP \/health/);
  assert.match(healthFailureReason({ passed: false, error: 'socket gone' }), /socket gone/);
});

test('rollback gate clear failure: no synthetic operator ack, gate remains for real operator', async () => {
  const s = setup({ healthFailsForCandidate: true });
  let jumps = 0;
  const realClock = () => new Date();
  s.orchestrator.clock = () => (jumps++ > 200 ? new Date(Date.now() + 3600e3) : realClock());
  const realClear = s.gate.clearGate.bind(s.gate);
  let clearCalls = 0;
  s.gate.clearGate = async (args) => {
    if (++clearCalls === 1) throw new Error('evidence unavailable (injected)');
    return realClear(args);
  };
  await approve(s);
  await s.orchestrator.acceptRun('op1', { wait: true });
  assert.equal(s.orchestrator.needsOperator, true);
  assert.equal(s.gate.gatePresent(), true, 'gate stays until a real operator reconcile');
  assert.ok(s.journal.last((r) => r.action === 'gate-clear-failed-operator-required'));
  assert.ok(!s.journal.last((r) => r.kind === 'operator-acknowledge'),
    'no synthetic operator acknowledgement was journaled');
});

test('acceptRun: synchronous reservation, gate refusal, claim-before-consume', async () => {
  const s = setup();
  await approve(s);
  // Concurrent same-op: one accepted, other alreadyRunning; different op refused.
  const p1 = s.orchestrator.acceptRun('op1');
  const p2 = s.orchestrator.acceptRun('op1');
  await assert.rejects(s.orchestrator.acceptRun('op-other'), /already running/);
  const [r1, r2] = await Promise.all([p1, p2]);
  assert.deepEqual([r1.alreadyRunning, r2.alreadyRunning].sort(), [false, true]);
  // Wait for the run to finish via lastResult polling on reservation.
  while (s.orchestrator.runningOperationId) await new Promise((r) => setTimeout(r, 5));
  assert.equal(s.orchestrator.lastResult.outcome, 'promoted');

  // Gate present refuses a fresh run before consuming approval.
  const s2 = setup();
  await approve(s2);
  s2.gate.writeGateFile('op-other', 'maintenance');
  await assert.rejects(s2.orchestrator.acceptRun('op1'), /gate is present/);
  assert.equal(s2.orchestrator.runningOperationId, null, 'reservation released');
  assert.ok(s2.approvals.findValid('op1', CANDIDATE), 'approval not consumed');

  // Building claim failure: approval unconsumed, reservation released.
  const s3 = setup();
  await approve(s3);
  const realSetStage = s3.engine.setStage.bind(s3.engine);
  s3.engine.setStage = async (opId, stage) => {
    if (stage === 'building') throw new Error('cannot move from verifying to building (injected)');
    return realSetStage(opId, stage);
  };
  await assert.rejects(s3.orchestrator.acceptRun('op1'), /cannot move/);
  assert.equal(s3.orchestrator.runningOperationId, null);
  assert.ok(s3.approvals.findValid('op1', CANDIDATE), 'consume only after claim');
});

test('acceptRun: approval previous/manifest mismatch refused unconsumed', async () => {
  const s = setup();
  await approve(s);
  // Live deployed commit moves after witnessing.
  const realStatus = s.engine.status.bind(s.engine);
  s.engine.status = async () => {
    const st = await realStatus();
    st.deployment.commit = 'f'.repeat(40);
    return st;
  };
  await assert.rejects(s.orchestrator.acceptRun('op1'), /previousCommit .* != live deployed/);
  assert.equal(s.orchestrator.runningOperationId, null);

  const s2 = setup();
  await approve(s2);
  s2.engine.manifest = { ...s2.engine.manifest, version: '9.9.9' };
  await assert.rejects(s2.orchestrator.acceptRun('op1'), /manifestHash/);
  assert.equal(s2.orchestrator.runningOperationId, null);
});

test('helper image missing: refused pre-gate, no build/stop', async () => {
  const s = setup();
  s.docker.images.delete(HELPER_ID);
  await approve(s);
  await s.orchestrator.acceptRun('op1', { wait: true });
  assert.equal(s.orchestrator.lastResult.outcome, 'failed');
  assert.match(s.orchestrator.lastResult.error, /trusted helper image/);
  assert.equal(s.gate.gatePresent(), false);
  assert.ok(!s.compose.calls.includes('build'));
  assert.ok(!s.compose.calls.includes('stop'));
});

test('build label/env required; reuse env-commit mismatch rebuilds', async () => {
  const s = setup();
  const realBuild = s.compose.buildCandidate.bind(s.compose);
  s.compose.buildCandidate = async (args) => {
    const r = await realBuild(args);
    s.docker.images.get(CANDIDATE_ID).Config.Labels = {};
    return r;
  };
  await approve(s);
  await s.orchestrator.acceptRun('op1', { wait: true });
  assert.equal(s.orchestrator.lastResult.outcome, 'failed');
  assert.match(s.orchestrator.lastResult.error, /revision label null != candidate/);
  assert.equal(s.gate.gatePresent(), false);

  const s2 = setup();
  s2.docker.images.set(CANDIDATE_ID, {
    Id: CANDIDATE_ID, Size: 1100,
    Config: { Labels: { 'org.opencontainers.image.revision': CANDIDATE },
      Env: [`MOLECULE_COMMIT=${'d'.repeat(40)}`] },
  });
  s2.docker.tags.set(commitTag(CANDIDATE), CANDIDATE_ID);
  await approve(s2);
  await s2.orchestrator.acceptRun('op1', { wait: true });
  assert.equal(s2.orchestrator.lastResult.outcome, 'promoted');
  assert.ok(s2.compose.calls.includes('build'), 'env mismatch must rebuild');
});

test('backup schema mismatch: gate recovery resets deployed env, health before clear', async () => {
  const s = setup();
  s.orchestrator.backupVerifyFn = async () => ({
    sha256: 'b'.repeat(64), size: 10, schemaVersion: 99,
  });
  await approve(s);
  await s.orchestrator.acceptRun('op1', { wait: true });
  assert.equal(s.orchestrator.lastResult.outcome, 'failed');
  assert.match(s.orchestrator.lastResult.error, /backup schema 99/);
  assert.equal(s.gate.gatePresent(), false, 'gate cleared after previous health');
  const managed = parseManaged(fs.readFileSync(s.envPath, 'utf8'));
  assert.equal(managed.MOLECULE_IMAGE, commitTag(DEPLOYED));
  assert.equal(managed.MOLECULE_START_MAINTENANCE, '0', 'ungated restart after clear');
  assert.equal(s.orchestrator.lastResult.ungatedRestart.ok, true);
});

test('candidate compose up throws: may-started routes to rollback, deployed tagged', async () => {
  const s = setup();
  s.docker.tags.delete(commitTag(DEPLOYED)); // adopted image: alias only
  let ups = 0;
  const realUp = s.compose.upService.bind(s.compose);
  s.compose.upService = async () => {
    if (++ups === 1) throw new Error('compose up exploded (injected)');
    return realUp();
  };
  await approve(s);
  await s.orchestrator.acceptRun('op1', { wait: true });
  assert.equal(s.orchestrator.lastResult.outcome, 'rolled_back',
    JSON.stringify(s.orchestrator.lastResult));
  assert.equal(s.docker.tags.get(commitTag(DEPLOYED)), DEPLOYED_ID,
    'rollback tags deployed image under commit tag');
  assert.equal(s.gate.gatePresent(), false);
});

test('compose drift after snapshot: decrypted compare refuses lifecycle, recovers previous', async () => {
  const s = setup();
  let renders = 0;
  const caps = '    cap_add:\n      - SETUID\n      - SETGID\n      - CHOWN\n      - FOWNER\n      - KILL\n';
  s.compose.renderConfig = async () => (++renders === 1
    ? 'services:\n  molecule-web:\n    image: molecule-web:aaaaaaaaaaaa\n' + caps
    : 'services:\n  molecule-web:\n    image: molecule-web:aaaaaaaaaaaa\n    privileged: true\n' + caps);
  await approve(s);
  await s.orchestrator.acceptRun('op1', { wait: true });
  assert.equal(s.orchestrator.lastResult.outcome, 'failed');
  assert.match(s.orchestrator.lastResult.error, /compose definition drift/);
  assert.equal(s.gate.gatePresent(), false);
  assert.equal(parseManaged(fs.readFileSync(s.envPath, 'utf8')).MOLECULE_IMAGE,
    commitTag(DEPLOYED));
});

test('pollHealth expectedState mismatch resyncs and retries', async () => {
  const s = setup();
  s.orchestrator.opState = 'rolling_back';
  let calls = 0;
  s.engine.health = async (opId, commit, expectedState) => {
    if (++calls === 1) {
      throw new Error(`maintenanceAuth.expectedState '${expectedState}' does not match current state 'maintenance'`);
    }
    assert.equal(expectedState, 'maintenance');
    return { passed: true, schemaVersion: 28, layers: [] };
  };
  const health = await s.orchestrator.pollHealth('op1', DEPLOYED,
    new Date(Date.now() + 60000));
  assert.equal(health.passed, true);
  assert.equal(s.orchestrator.opState, 'maintenance');
  assert.ok(s.journal.last((r) => r.action === 'health-expected-state-resync'));
});

test('pollHealth bound to expected container ID+image; wrong container never passes', async () => {
  const s = setup();
  s.orchestrator.opState = 'validating';
  // Engine+HTTP pass, but the app container is not the captured one.
  const bad = await s.orchestrator.pollHealth('op1', DEPLOYED,
    new Date(Date.now() + 30), { containerId: 'other-container', imageId: DEPLOYED_ID });
  assert.equal(bad.passed, false);
  assert.match(bad.reason, /container: app container app-container-1/);
  const good = await s.orchestrator.pollHealth('op1', DEPLOYED,
    new Date(Date.now() + 60000), { containerId: s.docker.containerId, imageId: DEPLOYED_ID });
  assert.equal(good.passed, true);
});

test('env preflight verdict: exact operator 0640 only, 0644/sidecar refuse', () => {
  assert.equal(envReadableVerdict({ uid: 10003, gid: 10003, mode: 0o640 }, 1000).hostReadable, false);
  assert.equal(envReadableVerdict({ uid: 1000, gid: 10003, mode: 0o644 }, 1000).hostReadable, false,
    '0644 other-readable never passes');
  assert.equal(envReadableVerdict({ uid: 1000, gid: 10003, mode: 0o640 }, 1000).hostReadable, true);
  assert.equal(envReadableVerdict({ uid: 1001, gid: 10003, mode: 0o640 }, 1000).hostReadable, false,
    'wrong operator uid refuses');
  assert.equal(envReadableVerdict({ uid: 1000, gid: 1000, mode: 0o640 }, 1000).hostReadable, false);
  assert.equal(envReadableVerdict({ uid: 1000, gid: 10003, mode: 0o640 }, null).hostReadable, false,
    'unset operator uid refuses');
  const s = setup();
  assert.equal(s.orchestrator.verifyEnvReadable('op1').hostReadable, true);
  assert.ok(s.journal.last((r) => r.action === 'env-preflight'));
});

test('backups preflight: strict 2770/gid, repair, real helper probe', async () => {
  assert.equal(backupsWritableVerdict({ uid: 10003, gid: 10003, mode: 0o755 }).helperWritable, false);
  assert.equal(backupsWritableVerdict({ uid: 10003, gid: 10003, mode: 0o2770 }).helperWritable, true);
  assert.equal(backupsWritableVerdict({ uid: 10002, gid: 10003, mode: 0o700 }).helperWritable, false,
    'helper-owner-only dir sidecar cannot traverse refuses');
  assert.equal(backupsWritableVerdict({ uid: 10003, gid: 1000, mode: 0o2770 }).helperWritable, false);
  assert.equal(backupsWritableVerdict({ uid: 10003, gid: 10003, mode: 0o2777 }).helperWritable, false);
  const s = setup();
  fs.chmodSync(s.cfg.backupsDir, 0o755);
  const verdict = await s.orchestrator.ensureBackupsWritable('op1');
  assert.equal(verdict.helperWritable, true);
  const st = fs.statSync(s.cfg.backupsDir);
  assert.equal(st.mode & 0o7777, 0o2770);
  const rec = s.journal.last((r) => r.action === 'backups-preflight');
  assert.equal(rec.repaired, true);
  assert.ok(s.journal.last((r) => r.action === 'backup-probe-verified'),
    'real helper probe created + sidecar lstat verified');
  assert.ok(s.docker.helperRuns.some((r) => r.cmd.join(' ').includes('backup-probe.mjs')));
  assert.ok(!fs.readdirSync(s.cfg.backupsDir).some((n) => n.startsWith('.backup-probe-')),
    'probe file cleaned up');
});

test('promotion tail best-effort: advanceRepo failure surfaced, post-ungate verified', async () => {
  const s = setup();
  s.orchestrator.advanceRepoVolume = async () => ({
    ok: false, candidateCommit: CANDIDATE, error: 'repo checkout failed (injected)',
  });
  await approve(s);
  await s.orchestrator.acceptRun('op1', { wait: true });
  const result = s.orchestrator.lastResult;
  assert.equal(result.outcome, 'promoted');
  assert.equal(result.repoAdvance.ok, false);
  assert.ok(result.tailErrors.some((t) => t.step === 'advance-repo'));
  assert.equal(result.postUngateHealth.passed, true);
  assert.equal(result.postUngateHealth.gatePresent, false);
  assert.equal(s.gate.gatePresent(), false);
  assert.equal(s.orchestrator.needsOperator, true, 'degraded tail sets needsOperator');
});

test('disk backup sizing via helper db-size; backups need includes backup bytes', async () => {
  const s = setup();
  fs.mkdirSync(s.cfg.dataDir, { recursive: true });
  fs.writeFileSync(path.join(s.cfg.dataDir, 'molecule.db'), Buffer.alloc(5000));
  fs.writeFileSync(path.join(s.cfg.dataDir, 'molecule.db-wal'), Buffer.alloc(1000));
  s.docker.dbBytes = 5000; s.docker.walBytes = 1000;
  assert.equal(await s.orchestrator.estimateBackupBytes('op1'), 13200);
  s.orchestrator.diskPreflight({
    currentImageSize: 0, phase: 'test', buildRequired: false, backupBytes: 13200,
  });
  const rec = s.journal.last((r) => r.action === 'disk-preflight' && r.phase === 'test');
  assert.equal(rec.checks.find((c) => c.fs === 'backups').need, 1024 + 13200);
});

test('retention: expired not breach, run-refused blocks, prune skips aliased + continues', async () => {
  const past = new Date(Date.now() - 1000).toISOString();
  const future = new Date(Date.now() + 3600e3).toISOString();
  const s = setup();
  await s.retention.recordRetained({ imageId: DEPLOYED_ID, role: 'rollback', deadlineISO: past });
  s.docker.images.delete(DEPLOYED_ID);
  assert.deepEqual(await s.retention.verifyRetained(), [],
    'expired missing image is eligible, not a breach');

  const s2 = setup();
  await s2.retention.recordRetained({ imageId: CANDIDATE_ID, role: 'staged', deadlineISO: future })
    .catch(() => {}); // image absent: recordRetained tags and throws; journal manually below
  s2.journal.append('retention', {
    operationId: null, imageId: CANDIDATE_ID, role: 'staged',
    deadline: future, retentionTag: 'molecule-web:retained-222222222222',
  });
  const breaches = await s2.retention.verifyRetained();
  assert.equal(breaches[0].consequence, 'run-refused');
  await approve(s2);
  await s2.orchestrator.acceptRun('op1', { wait: true });
  assert.equal(s2.orchestrator.lastResult.outcome, 'failed');
  assert.match(s2.orchestrator.lastResult.error, /run-refused/);

  // Prune: aliased current/staged protected; one failure does not abort rest.
  const s3 = setup();
  s3.docker.images.set(CANDIDATE_ID, { Id: CANDIDATE_ID, Size: 1, Config: { Labels: {} } });
  s3.docker.tags.set('molecule-web:staged', CANDIDATE_ID);
  await s3.retention.recordRetained({ imageId: CANDIDATE_ID, role: 'historical-retained', deadlineISO: past });
  await s3.retention.recordRetained({ imageId: DEPLOYED_ID, role: 'historical-retained', deadlineISO: past });
  const deleted = await s3.retention.pruneEligible();
  assert.deepEqual(deleted, [DEPLOYED_ID]);
  assert.ok(s3.docker.images.has(CANDIDATE_ID), 'staged-aliased image protected');
});

test('dbEvidence operation mismatch refused; confirmAppExited requires exited status', async () => {
  const s = setup();
  s.engine.status = async () => ({
    operation: { operationId: 'op-other', state: 'maintenance' },
    deployment: { schemaVersion: 28, instanceId: 'db-instance-1' },
  });
  await assert.rejects(s.orchestrator.dbEvidence('op1'), /db evidence operation op-other != requested op1/);

  const s2 = setup();
  s2.docker.findAppContainer = async () => ({
    Id: 'c1', Image: DEPLOYED_ID, State: { Running: false, Status: 'created' },
  });
  const realNow = Date.now;
  let t = realNow();
  Date.now = () => (t += 30000);
  try {
    await assert.rejects(s2.orchestrator.confirmAppExited('op1'), /did not exit/);
  } finally { Date.now = realNow; }
});

test('E2E simulation: quiesced-copy primary backup -> promotion ungated; health-fail -> rollback ungated', async () => {
  // Success path, live op13d0dfd2 shape: backup is quiesced-copy
  // from the start — no direct RO --backup-db attempt, no partial
  // destination, method journaled explicitly (never silent).
  const s = setup();
  await approve(s);
  await s.orchestrator.acceptRun('op1', { wait: true });
  assert.equal(s.orchestrator.lastResult.outcome, 'promoted', JSON.stringify(s.orchestrator.lastResult));
  const backupRuns = s.docker.helperRuns.filter((r) =>
    r.cmd.join(' ').includes('backup-fallback.mjs'));
  assert.equal(backupRuns.length, 1);
  assert.ok(!s.docker.helperRuns.some((r) => r.cmd.includes('--backup-db')),
    'no direct RO backup attempt');
  const method = s.journal.records.find((r) => r.action === 'backup-method');
  assert.equal(method?.method, 'quiesced-copy');
  assert.ok(!s.journal.records.some((r) => r.action === 'backup-fallback'));
  const verified = s.journal.records.find((r) => r.kind === 'backup-verified');
  assert.equal(verified?.method, 'quiesced-copy');
  assert.equal(verified?.schemaVersion, 28);
  assert.equal(verified?.mode, 0o640);
  assert.equal(s.gate.gatePresent(), false);
  assert.equal(s.gate.readAttestation().gateState, 'absent');
  assert.equal(s.gate.readAttestation().operationId, 'op1');
  assert.equal(parseManaged(fs.readFileSync(s.envPath, 'utf8')).MOLECULE_START_MAINTENANCE, '0');
  assert.ok(s.orchestrator.liveLog.snapshot().lines
    .some((l) => l.includes('quiesced-copy')));

  // Rollback path: candidate health fails after migration, backup
  // restored, previous serving ungated (sign-in not refused).
  const r = setup({ healthFailsForCandidate: true });
  let fakeNow = Date.now();
  r.orchestrator.clock = () => new Date(fakeNow += 1000);
  await approve(r);
  await r.orchestrator.acceptRun('op1', { wait: true });
  assert.equal(r.orchestrator.lastResult.outcome, 'rolled_back', JSON.stringify(r.orchestrator.lastResult));
  assert.equal(r.gate.gatePresent(), false);
  assert.equal(r.gate.readAttestation().gateState, 'absent');
  assert.equal(r.gate.readAttestation().operationState, 'rolled_back');
  const renv = parseManaged(fs.readFileSync(r.envPath, 'utf8'));
  assert.equal(renv.MOLECULE_IMAGE, commitTag(DEPLOYED));
  assert.equal(renv.MOLECULE_START_MAINTENANCE, '0');
  assert.equal(r.docker.running, true);
});

test('env hash: unmanaged edit during build refuses before gate; exact-hash create guard', async () => {
  const s = setup();
  const realBuild = s.compose.buildCandidate.bind(s.compose);
  s.compose.buildCandidate = async (args) => {
    const r = await realBuild(args);
    fs.appendFileSync(s.envPath, 'OPERATOR_NEW=surprise\n');
    return r;
  };
  await approve(s);
  await s.orchestrator.acceptRun('op1', { wait: true });
  assert.equal(s.orchestrator.lastResult.outcome, 'failed');
  assert.match(s.orchestrator.lastResult.error, /unmanaged content changed since preflight/);
  assert.equal(s.gate.gatePresent(), false, 'refused before gate');
  assert.ok(!s.compose.calls.includes('stop'), 'old container untouched');
  assert.ok(s.journal.last((r) => r.action === 'env-changed-since-preflight'));
  const preflight = s.journal.last((r) => r.action === 'env-preflight');
  assert.match(preflight.contentHash, /^[0-9a-f]{64}$/);
  assert.match(preflight.unmanagedHash, /^[0-9a-f]{64}$/);

  const s2 = setup();
  const baseline = s2.orchestrator.verifyEnvReadable('op1');
  s2.orchestrator.assertEnvContentHash('op1', baseline.contentHash, 'candidate');
  fs.appendFileSync(s2.envPath, 'X=1\n');
  assert.throws(
    () => s2.orchestrator.assertEnvContentHash('op1', baseline.contentHash, 'candidate'),
    /changed between managed-key write and container create/);
  assert.ok(s2.journal.last((r) => r.action === 'env-changed-before-create'));
});

test('pollHealth build identity: mismatched/missing commit never passes candidate health', async () => {
  const s = setup();
  s.orchestrator.opState = 'validating';
  s.engine.health = async () => ({
    passed: true, schemaVersion: 29, commit: 'd'.repeat(40), layers: [],
  });
  const bad = await s.orchestrator.pollHealth('op1', CANDIDATE,
    new Date(Date.now() + 30),
    { containerId: s.docker.containerId, imageId: DEPLOYED_ID, requireCommit: true });
  assert.equal(bad.passed, false);
  assert.match(bad.reason, /identity: health commit d+ != expected c+/);

  s.engine.health = async () => ({ passed: true, schemaVersion: 29, layers: [] });
  const missing = await s.orchestrator.pollHealth('op1', CANDIDATE,
    new Date(Date.now() + 30),
    { containerId: s.docker.containerId, imageId: DEPLOYED_ID, requireCommit: true });
  assert.equal(missing.passed, false);
  assert.match(missing.reason, /no build commit/);
  // Previous-release health tolerates a pre-identity engine.
  const prev = await s.orchestrator.pollHealth('op1', DEPLOYED,
    new Date(Date.now() + 60000),
    { containerId: s.docker.containerId, imageId: DEPLOYED_ID });
  assert.equal(prev.passed, true);
});

test('captureAppContainer: same-container, stale StartedAt and port-owner conflicts refused', async () => {
  const s = setup();
  await assert.rejects(
    s.orchestrator.captureAppContainer('op1', DEPLOYED_ID, 'candidate',
      { notContainerId: s.docker.containerId }),
    /is the previous container; compose did not recreate/);
  s.docker.startedAt = new Date(Date.now() - 3600e3).toISOString();
  await assert.rejects(
    s.orchestrator.captureAppContainer('op1', DEPLOYED_ID, 'candidate',
      { notBefore: new Date() }),
    /before this create .*refusing leftover/);
  s.docker.startedAt = new Date().toISOString();
  s.docker.listContainers = async () => [
    { Id: s.docker.containerId, Ports: [{ PublicPort: 7689, Type: 'tcp' }] },
    { Id: 'leftover', Ports: [{ PublicPort: 7689, Type: 'tcp' }] },
  ];
  await assert.rejects(
    s.orchestrator.captureAppContainer('op1', DEPLOYED_ID, 'candidate'),
    /also publishes it; health could be answered by the wrong container/);
});

test('retention prune: previous alias and explicit protected IDs never pruned', async () => {
  const past = new Date(Date.now() - 1000).toISOString();
  const s = setup();
  s.docker.images.set(CANDIDATE_ID, { Id: CANDIDATE_ID, Size: 1, Config: { Labels: {} } });
  s.docker.tags.set('molecule-web:previous', DEPLOYED_ID);
  await s.retention.recordRetained({ imageId: DEPLOYED_ID, role: 'rollback', deadlineISO: past });
  await s.retention.recordRetained({ imageId: CANDIDATE_ID, role: 'staged', deadlineISO: past });
  const deleted = await s.retention.pruneEligible('op1', { protectedIds: [CANDIDATE_ID] });
  assert.deepEqual(deleted, []);
  assert.ok(s.docker.images.has(DEPLOYED_ID), 'previous-aliased rollback target protected');
  assert.ok(s.docker.images.has(CANDIDATE_ID), 'explicitly protected candidate kept');
  assert.ok(s.journal.last((r) => r.action === 'image-prune-skipped-aliased'));
  assert.ok(s.journal.last((r) => r.action === 'image-prune-skipped-protected'));
});

test('backup verify: hash + integrity + schema + fsync durability record', async () => {
  const { verifyBackupFile } = await import('../lib/backup.mjs');
  const s = setup();
  const file = path.join(s.cfg.backupsDir, 'backup-op1.db');
  execFileSync('sqlite3', [file,
    'CREATE TABLE schema_migrations(version INTEGER); INSERT INTO schema_migrations VALUES (30);']);
  const verified = await verifyBackupFile(file, { sqliteBin: 'sqlite3' });
  assert.equal(verified.schemaVersion, 30);
  assert.equal(verified.integrity, 'ok');
  assert.equal(verified.fsynced, true);
  assert.match(verified.sha256, /^[0-9a-f]{64}$/);
  await assert.rejects(
    verifyBackupFile(file, { sqliteBin: 'sqlite3', expectedHash: 'f'.repeat(64) }),
    /backup hash .* != journaled/);
});

test('acceptRun claim failure terminalizes instead of stranding building row', async () => {
  const s = setup();
  await approve(s);
  s.approvals.consume = () => { throw new Error('consume boom'); };
  await assert.rejects(s.orchestrator.acceptRun('op1'), /consume boom/);
  assert.equal(s.engine.state, 'failed');
  assert.equal(s.orchestrator.runningOperationId, null);
  assert.ok(s.journal.records.some((r) => r.kind === 'terminal' && r.outcome === 'failed'));
});

test('promotion record failure after final health: recovery, never rollback healthy candidate', async () => {
  const s = setup();
  await approve(s);
  const orig = s.engine.recordOutcome.bind(s.engine);
  s.engine.recordOutcome = async (opId, outcome, ...rest) => {
    if (outcome === 'promoted') throw new Error('record promoted boom');
    return orig(opId, outcome, ...rest);
  };
  await s.orchestrator.acceptRun('op1', { wait: true });
  assert.equal(s.orchestrator.lastResult.outcome, 'recovery');
  assert.match(s.orchestrator.lastResult.error, /promotion health passed/);
  assert.equal(s.orchestrator.needsOperator, true);
  // Env still points at healthy candidate; no backup restore ran.
  assert.equal(parseManaged(fs.readFileSync(s.envPath, 'utf8')).MOLECULE_IMAGE, commitTag(CANDIDATE));
  assert.ok(!s.docker.helperRuns.some((r) => r.cmd.join(' ').includes('restore.mjs')));
});

// #80: final health expired at 60s (single 30s RPC stalls ate the
// window) and stranded a healthy promotion in operator recovery.
// Health polls now get a 180s deadline; each idempotent probe is
// capped at 30s/remaining and retried inside the window.
test('healthDeadline is 180s and pollHealth retries timed-out probes', async () => {
  const s = setup();
  const before = Date.now();
  const deadline = s.orchestrator.healthDeadline();
  assert.ok(deadline.getTime() - before >= 179000);
  assert.ok(s.orchestrator.healthDeadline(true).getTime() - before >= 179000);
  s.orchestrator.opState = 'validating';
  let calls = 0; const attemptTimeouts = [];
  s.engine.health = async (opId, commit, expectedState, opts) => {
    attemptTimeouts.push(opts?.timeoutMs);
    if (++calls <= 2) throw new Error('engine RPC timed out after 30000ms');
    return { passed: true, commit, schemaVersion: 29, layers: [] };
  };
  const health = await s.orchestrator.pollHealth('op1', CANDIDATE,
    s.orchestrator.healthDeadline(),
    { containerId: s.docker.containerId, imageId: undefined, requireCommit: true });
  // Container image binding: fake returns deployed image, so pass
  // requires imageId unset above; health itself must have retried.
  assert.equal(calls, 3);
  assert.ok(attemptTimeouts.every((ms) => ms > 0 && ms <= 30000));
  assert.equal(health.passed, true);
});
