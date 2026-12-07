// ChatGPT P1 + Qwen audit regressions (#35): backup metadata/probe,
// sole writer, no synthetic ack (orchestrator.test), exact env,
// singleton flock, attestation seq reservation, restore gid,
// reentrant rollback, frozen reconstruction, fallback mkdtemp,
// helper sizing, promotion-tail resume, null operationId, env lock
// TTL (keybundle-env.test), port fail-closed, orphan cleanup,
// reconcile-clear guard.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { spawnSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';
import { Journal } from '../lib/journal.mjs';
import { KeyMaterial } from '../lib/keybundle.mjs';
import { GateManager } from '../lib/attestation.mjs';
import { verifyBackupFile } from '../lib/backup.mjs';
import { DockerClient } from '../lib/docker.mjs';
import { acquireSingletonLock } from '../lib/singleton.mjs';
import { UpdateOrchestrator } from '../lib/orchestrator.mjs';
import { cleanupOrphanContainers, reconcileTerminalGate } from '../sidecar.mjs';

const tmp = () => fs.mkdtempSync(path.join(os.tmpdir(), 'audit-'));
const FALLBACK = fileURLToPath(new URL('../backup-fallback.mjs', import.meta.url));

test('backup verify enforces uid/gid/mode 0640', async () => {
  const dir = tmp();
  const file = path.join(dir, 'backup-op1.db');
  const { execFileSync } = await import('node:child_process');
  execFileSync('sqlite3', [file,
    'CREATE TABLE schema_migrations(version INTEGER); INSERT INTO schema_migrations VALUES (30);']);
  fs.chmodSync(file, 0o600);
  await assert.rejects(verifyBackupFile(file, {
    expectedUid: process.getuid(), expectedGid: process.getgid(), expectedMode: 0o640,
  }), /mode 600 != expected 640/);
  fs.chmodSync(file, 0o640);
  const ok = await verifyBackupFile(file, {
    expectedUid: process.getuid(), expectedGid: process.getgid(), expectedMode: 0o640,
  });
  assert.equal(ok.mode, 0o640);
  assert.equal(ok.uid, process.getuid());
  await assert.rejects(verifyBackupFile(file, { expectedGid: 424242 }), /gid .* != expected/);
});

test('attestation seq reservation burns seq across crash; null operation refused', async () => {
  const dir = tmp();
  const journal = new Journal(path.join(dir, 'journal.jsonl')).load();
  const keys = KeyMaterial.generate();
  const controlDir = path.join(dir, 'control');
  fs.mkdirSync(controlDir);
  const gate = new GateManager({ journal, keys, controlDir,
    identity: { deploymentId: 'i1', adoptionRecordHash: 'a'.repeat(64), controlVolumeId: 'c1' } });
  const evidence = { operationId: 'op1', operationState: 'maintenance',
    operationTerminal: false, schemaVersion: 30, instanceId: 'i1',
    source: 'signed-status', observedAt: '2026-12-08T00:00:00Z' };
  // Crash after reservation, before issuance: seq is burned.
  const burned = gate.reserveAttestationSeq({ operationId: 'op1' });
  const att = gate.issue({ operationId: 'op1', operationState: 'maintenance',
    operationTerminal: false, dbOperationEvidence: evidence, gateState: 'set' });
  assert.equal(att.attestationSeq, burned + 1);
  assert.ok(journal.records.some((r) => r.kind === 'attestation-reserved'));
  // Null operation for a real transition refuses everywhere.
  await assert.rejects(gate.setGate({ operationId: null, cause: 'maintenance',
    operationState: 'maintenance', operationTerminal: false,
    dbOperationEvidence: evidence }), /non-empty operationId/);
  await assert.rejects(gate.operatorReconcileClear({ acknowledge: true,
    operationId: null, operationState: 'promoted',
    dbEvidenceProvider: async () => evidence }), /non-empty operationId/);
  assert.throws(() => gate.issue({ operationId: null, operationState: 'promoted',
    operationTerminal: true,
    dbOperationEvidence: { ...evidence, operationId: null, operationState: 'promoted' },
    gateState: 'absent' }), /non-empty operationId/);
});

test('singleton flock: second sidecar refused, release allows restart', async () => {
  const dir = tmp();
  const first = await acquireSingletonLock(dir);
  await assert.rejects(acquireSingletonLock(dir), /another updater sidecar/);
  first.release();
  // Holder exits on stdin close; poll briefly for the flock.
  let second = null;
  for (let i = 0; i < 50 && !second; i++) {
    try { second = await acquireSingletonLock(dir); }
    catch { await new Promise((r) => setTimeout(r, 50)); }
  }
  assert.ok(second, 'lock reacquired after release');
  second.release();
});

test('sole writer: inspect-based, RW only, inspect failure refuses', async () => {
  const mk = (containers, inspect) => {
    const c = new DockerClient({ socketPath: '/nonexistent' });
    c.listContainers = async () => containers;
    c.inspectContainer = inspect;
    return c;
  };
  const rogue = mk([{ Id: 'a' }, { Id: 'rogue' }], async (id) => ({
    State: { Running: true },
    Mounts: [{ Name: 'molecule-data', RW: id === 'rogue' }],
  }));
  await assert.rejects(rogue.assertSoleDataWriter('molecule-data', 'a'),
    /also mounted RW by container\(s\) rogue/);
  const ro = mk([{ Id: 'a' }, { Id: 'reader' }], async (id) => ({
    State: { Running: true },
    Mounts: [{ Name: 'molecule-data', RW: id === 'a' }],
  }));
  assert.deepEqual(await ro.assertSoleDataWriter('molecule-data', 'a'), ['a']);
  const blind = mk([{ Id: 'a' }], async () => { throw new Error('inspect boom'); });
  await assert.rejects(blind.assertSoleDataWriter('molecule-data', null),
    /cannot inspect/);
});

test('port ownership fail-closed: no binding / list failure refuse', async () => {
  const orch = Object.create(UpdateOrchestrator.prototype);
  orch.docker = { listContainers: async () => { throw new Error('docker down'); } };
  const container = { Id: 'c1', NetworkSettings: { Ports: {
    '8080/tcp': [{ HostIp: '0.0.0.0', HostPort: '7689' }] } } };
  await assert.rejects(orch.assertPortOwnership(container, 'candidate'),
    /docker down/);
  orch.docker = { listContainers: async () => [] };
  await assert.rejects(orch.assertPortOwnership(
    { Id: 'c2', NetworkSettings: { Ports: {} } }, 'candidate'),
    /publishes no host port; port ownership unproven/);
});

test('reentrant rollback joins in-flight and terminal never re-enters', async () => {
  const dir = tmp();
  const journal = new Journal(path.join(dir, 'journal.jsonl')).load();
  const orch = Object.create(UpdateOrchestrator.prototype);
  orch.journal = journal;
  orch.rollbackInFlight = new Map();
  let calls = 0;
  orch.rollbackOnce = async () => {
    calls++;
    await new Promise((r) => setTimeout(r, 20));
    return { operationId: 'op1', outcome: 'rolled_back' };
  };
  const [a, b] = await Promise.all([
    orch.rollback({ operationId: 'op1' }), orch.rollback({ operationId: 'op1' })]);
  assert.equal(calls, 1, 'concurrent rollback ran once');
  assert.equal(a.outcome, 'rolled_back');
  assert.equal(b.outcome, 'rolled_back');
  journal.append('terminal', { operationId: 'op1', outcome: 'rolled_back', reason: 'done' });
  const again = await orch.rollback({ operationId: 'op1' });
  assert.equal(calls, 1, 'terminal rollback not re-entered');
  assert.equal(again.outcome, 'rolled_back');
});

test('reconstruction rangeHash frozen across retries', async () => {
  const dir = tmp();
  const journal = new Journal(path.join(dir, 'journal.jsonl')).load();
  journal.append('observation', { operationId: 'op1', action: 'x' });
  const orch = Object.create(UpdateOrchestrator.prototype);
  orch.journal = journal;
  orch.opState = 'maintenance';
  orch.dbEvidence = async () => ({ operationState: 'maintenance' });
  const keys = [];
  orch.engine = { signedCall: async (method, args) => {
    keys.push(args.journalRangeHash);
    if (keys.length === 1) throw new Error('response lost (injected)');
    return { ok: true };
  } };
  orch.act = async (action, operationId, details, fn) => {
    const intent = journal.intent(action, { operationId, ...details });
    try {
      const r = await fn();
      journal.outcome(action, { operationId, intentSeq: intent.seq });
      return r;
    } catch (e) {
      journal.outcome(action, { operationId, intentSeq: intent.seq, error: e.message });
      throw e;
    }
  };
  await assert.rejects(orch.reconstructFromJournal('op1', { sha256: 'a'.repeat(64) }),
    /response lost/);
  journal.append('observation', { operationId: 'op1', action: 'later-noise' });
  await orch.reconstructFromJournal('op1', { sha256: 'a'.repeat(64) });
  assert.equal(keys.length, 2);
  assert.equal(keys[0], keys[1], 'same idempotency rangeHash on retry');
});

test('fallback mkdtemp: stale .quiesced dir/WAL never reused, symlink dst refused', () => {
  const dir = tmp();
  const src = path.join(dir, 'molecule.db');
  const dst = path.join(dir, 'backup-op1.db');
  fs.writeFileSync(src, 'fresh-db');
  // Stale predictable workdir with a poison WAL from a crashed run.
  const stale = path.join(dir, `.quiesced-${process.pid}`);
  fs.mkdirSync(stale);
  fs.writeFileSync(path.join(stale, 'molecule.db-wal'), 'poison-wal');
  const engine = path.join(dir, 'fake-engine.mjs');
  fs.writeFileSync(engine, `#!/usr/bin/env node
import fs from 'node:fs';
const [flag, copyDb, out] = process.argv.slice(2);
if (fs.existsSync(copyDb + '-wal')) {
  console.error('stale WAL replayed'); process.exit(9);
}
fs.writeFileSync(out, fs.readFileSync(copyDb));
fs.chmodSync(out, 0o640);
try { fs.chownSync(out, -1, 10003); } catch {}
console.log(JSON.stringify({ ok: true }));
`, { mode: 0o755 });
  const r = spawnSync('node', [FALLBACK, src, dst, engine], { encoding: 'utf8' });
  assert.equal(r.status, 0, r.stdout + r.stderr);
  assert.equal(fs.readFileSync(dst, 'utf8'), 'fresh-db');
  assert.equal(fs.statSync(dst).mode & 0o777, 0o640);
  assert.ok(!fs.readdirSync(dir).some((n) => n.startsWith('.quiesced-') && n !== `.quiesced-${process.pid}`),
    'mkdtemp workdir cleaned');
  // Symlink destination refused, target untouched.
  const target = path.join(dir, 'target.db');
  fs.writeFileSync(target, 'target');
  const link = path.join(dir, 'backup-op2.db');
  fs.symlinkSync(target, link);
  const r2 = spawnSync('node', [FALLBACK, src, link, engine], { encoding: 'utf8' });
  assert.notEqual(r2.status, 0);
  assert.equal(fs.readFileSync(target, 'utf8'), 'target');
});

test('orphan cleanup: helper + exited app removed, running duplicates operator', async () => {
  const removed = [];
  const sc = {
    cfg: { projectName: 'mol', service: 'molecule-web' },
    journalError: null,
    journal: { observation: () => {} },
    orchestrator: {},
    docker: {
      listContainers: async ({ filters }) => {
        if (filters.label[0].includes('helper')) {
          return [{ Id: 'helper-old', State: 'exited' }, { Id: 'helper-run', State: 'running' }];
        }
        return [{ Id: 'app-1', State: 'running' }, { Id: 'app-old', State: 'exited' }];
      },
      stopContainer: async () => {},
      removeContainer: async (id) => { removed.push(id); },
    },
  };
  const res = await cleanupOrphanContainers(sc);
  assert.deepEqual(removed.sort(), ['app-old', 'helper-old', 'helper-run']);
  assert.deepEqual(res.problems, []);
  // Two running apps: never delete a possible writer.
  removed.length = 0;
  sc.docker.listContainers = async ({ filters }) =>
    filters.label[0].includes('helper') ? []
      : [{ Id: 'app-1', State: 'running' }, { Id: 'app-2', State: 'running' }];
  const res2 = await cleanupOrphanContainers(sc);
  assert.deepEqual(removed, []);
  assert.match(res2.problems.join(' '), /multiple running app containers/);
  assert.equal(sc.needsOperator, true);
});

test('reconcile-clear guard: fresh verifying latest refuses direct clear', async () => {
  const calls = [];
  const sc = {
    journalError: null, needsOperator: true,
    cfg: { projectDirectory: tmp(), operatorUid: process.getuid(), expectedRpcGid: process.getgid() },
    journal: { records: [], append: () => {}, observation: () => {} },
    gate: { gatePresent: () => true,
      readAttestation: () => ({ attestationSeq: 3, gateState: 'set', operationId: 'op1' }),
      operatorReconcileClear: async (a) => { calls.push(a); return { attestationB: { attestationSeq: 4 } }; } },
    engine: { status: async () => ({
      operation: { operationId: 'op1', state: 'verifying', candidateCommit: 'c'.repeat(40) },
      deployment: { commit: 'a'.repeat(40) },
    }) },
    orchestrator: { runningOperationId: null, needsOperator: true,
      latestDeployedCommit: () => 'a'.repeat(40),
      dbEvidence: async () => ({ operationId: 'op1', operationState: 'verifying', operationTerminal: false }) },
    compose: { upService: async () => {} },
  };
  await assert.rejects(reconcileTerminalGate(sc, { acknowledge: true, operationId: 'op1' }),
    /no terminal journal record|not terminal|verifying/);
  assert.equal(calls.length, 0, 'gate clear never called for fresh verifying');
});

test('promotion tail resume after crash; degraded sets needsOperator', async () => {
  const dir = tmp();
  const journal = new Journal(path.join(dir, 'journal.jsonl')).load();
  journal.append('terminal', { operationId: 'op1', outcome: 'promoted',
    candidateCommit: 'c'.repeat(40), candidateImageId: 'sha256:' + '2'.repeat(64),
    deployedImageId: 'sha256:' + '1'.repeat(64) });
  const orch = Object.create(UpdateOrchestrator.prototype);
  orch.journal = journal;
  orch.cfg = { projectName: 'mol', service: 'molecule-web' };
  orch.gate = { gatePresent: () => false };
  orch.clock = () => new Date();
  orch.needsOperator = false;
  const steps = [];
  orch.retention = {
    moveAlias: async (a) => { steps.push('alias-' + a); },
    recordRetained: async (r) => { steps.push('retention-' + r.role); },
  };
  orch.deletePriorBackup = async () => { steps.push('delete-prior'); };
  orch.advanceRepoVolume = async () => ({ ok: true });
  orch.docker = { findAppContainer: async () => ({ Id: 'app1', State: { StartedAt: 'x' } }) };
  orch.pollHealth = async () => ({ passed: true });
  const res = await orch.resumePromotionTail('op1');
  assert.equal(res.resumed, true);
  assert.equal(res.degraded, false);
  assert.deepEqual(steps, ['alias-current', 'alias-previous', 'alias-staged',
    'retention-current', 'retention-rollback', 'delete-prior']);
  assert.ok(journal.last((r) => r.action === 'final-steady-state' && r.resumed));
  // Second resume is a no-op once clean final-steady-state exists.
  assert.equal((await orch.resumePromotionTail('op1')).resumed, false);
});

test('backups recursive repair fixes existing artifact modes', async () => {
  const dir = tmp();
  const backups = path.join(dir, 'backups');
  fs.mkdirSync(backups);
  fs.writeFileSync(path.join(backups, 'backup-old.db'), 'x');
  fs.chmodSync(path.join(backups, 'backup-old.db'), 0o600);
  fs.chmodSync(backups, 0o755);
  const journal = new Journal(path.join(dir, 'journal.jsonl')).load();
  const orch = Object.create(UpdateOrchestrator.prototype);
  orch.journal = journal;
  orch.cfg = { backupsDir: backups, backupsVolumeName: 'vol',
    expectedEngineUid: process.getuid(), expectedRpcGid: process.getgid(),
    sidecarUid: process.getuid() };
  orch.probeBackupsWithHelper = async () => ({});
  await orch.ensureBackupsWritable('op1');
  assert.equal(fs.statSync(backups).mode & 0o7777, 0o2770);
  assert.equal(fs.statSync(path.join(backups, 'backup-old.db')).mode & 0o777, 0o640);
});

test('restore chown gid: rpc group lands, DB 0600 engine-owned', async () => {
  const { restoreDb } = await import('../restore.mjs');
  const { sha256File } = await import('../lib/canonical.mjs');
  const { execFileSync } = await import('node:child_process');
  const dir = tmp();
  const backup = path.join(dir, 'backup-op1.db');
  execFileSync('sqlite3', [backup,
    'CREATE TABLE schema_migrations(version INTEGER); INSERT INTO schema_migrations VALUES (30);']);
  fs.chmodSync(backup, 0o640);
  const dataDir = path.join(dir, 'data');
  fs.mkdirSync(dataDir);
  const result = restoreDb({ backup, dataDir, expectedSha256: sha256File(backup),
    ownerUid: process.getuid(), ownerGid: process.getgid(),
    backupGid: process.getgid() });
  assert.match(result.sha256, /^[0-9a-f]{64}$/);
  const st = fs.statSync(path.join(dataDir, 'molecule.db'));
  assert.equal(st.uid, process.getuid());
  assert.equal(st.mode & 0o777, 0o600);
});
