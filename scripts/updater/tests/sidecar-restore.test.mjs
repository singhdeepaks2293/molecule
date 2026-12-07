import { test } from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { execFileSync } from 'node:child_process';
import { loadConfig } from '../lib/config.mjs';
import { Journal } from '../lib/journal.mjs';
import { createAdoption } from '../lib/adoption.mjs';
import { buildSidecar, reconcileOnStartup, createHttpServer } from '../sidecar.mjs';
import { restoreDb } from '../restore.mjs';
import { sha256File } from '../lib/canonical.mjs';

const CANDIDATE = 'c'.repeat(40);

test('sidecar startup reconcile + internal HTTP endpoints', async () => {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'updater-sidecar-'));
  const env = {
    MOLECULE_UPDATER_KEYS_DIR: path.join(dir, 'keys'),
    MOLECULE_UPDATER_JOURNAL_DIR: path.join(dir, 'journal'),
    MOLECULE_UPDATER_BACKUPS_DIR: path.join(dir, 'backups'),
    MOLECULE_UPDATER_CONTROL_DIR: path.join(dir, 'control'),
    MOLECULE_UPDATER_BUILD_DIR: path.join(dir, 'build'),
    MOLECULE_PROJECT_DIR: path.join(dir, 'proj'),
    COMPOSE_PROJECT_NAME: 'mol',
    MOLECULE_HELPER_IMAGE_ID: 'sha256:' + '3'.repeat(64),
  };
  for (const d of Object.values(env)) {
    if (d.startsWith('/')) fs.mkdirSync(d, { recursive: true });
  }
  const cfg = loadConfig(env);
  const journal = new Journal(path.join(cfg.journalDir, 'journal.jsonl')).load();
  const adopted = createAdoption({
    cfg, journal, deploymentId: 'instance-1',
    deployedImageId: 'sha256:' + '1'.repeat(64), deployedCommit: 'a'.repeat(40),
    helperImageId: cfg.helperImageId, composeContext: { projectName: 'mol' },
  });
  assert.equal(adopted.passphrase.length, 26);
  assert.ok(!fs.readFileSync(journal.file, 'utf8').includes(adopted.passphrase));

  const fakeDocker = {
    async inspectImage() { return null; },
    async imageIdOf() { return null; },
  };
  const fakeEngine = {
    async authMe() { return { username: 'admin', permissions: ['update:admin'] }; },
    async status() {
      return { operation: {
        operationId: 'op1', state: 'verifying', candidateCommit: CANDIDATE,
        previousCommit: 'a'.repeat(40),
        manifest: { commit: CANDIDATE, previousCommit: 'a'.repeat(40) },
      }, deployment: { schemaVersion: 28, instanceId: 'db-instance-1' } };
    },
  };
  const sc = buildSidecar(cfg, { docker: fakeDocker, engine: fakeEngine });
  const report = await reconcileOnStartup(sc);
  assert.equal(sc.reconciled, true);
  assert.equal(report.needsOperator, false);

  const server = createHttpServer(sc);
  await new Promise((r) => server.listen(0, '127.0.0.1', r));
  const base = `http://127.0.0.1:${server.address().port}`;
  try {
    const status = await (await fetch(base + '/status')).json();
    assert.equal(status.adopted, true);
    assert.equal(status.publicKeyFingerprint, adopted.keys.fingerprint);
    assert.equal(status.gatePresent, false);

    // Run without approval refused.
    let res = await fetch(base + '/run', {
      method: 'POST', headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({ operationId: 'op1' }),
    });
    assert.equal(res.status, 400);

    // Approval witnessed; session token not echoed/journaled.
    res = await fetch(base + '/approval', {
      method: 'POST', headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({ operationId: 'op1', candidateCommit: CANDIDATE, sessionToken: 'sekret-token' }),
    });
    assert.equal(res.status, 200);
    const approval = await res.json();
    assert.equal(approval.approved, true);
    assert.ok(!JSON.stringify(approval).includes('sekret-token'));
    assert.ok(!fs.readFileSync(journal.file, 'utf8').includes('sekret-token'));

    res = await fetch(base + '/operator/acknowledge-breach', {
      method: 'POST', headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({ acknowledge: true, imageId: 'sha256:' + '9'.repeat(64) }),
    });
    assert.equal(res.status, 200);
  } finally {
    server.close();
  }
});

test('restore.mjs atomic restore, stale WAL removal, hash refusal', () => {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'updater-restore-'));
  const backup = path.join(dir, 'backup-op1.db');
  execFileSync('sqlite3', [backup,
    'CREATE TABLE schema_migrations(version INTEGER); INSERT INTO schema_migrations VALUES (28);']);
  const dataDir = path.join(dir, 'data');
  fs.mkdirSync(dataDir);
  fs.writeFileSync(path.join(dataDir, 'molecule.db'), 'corrupt-candidate-db');
  fs.writeFileSync(path.join(dataDir, 'molecule.db-wal'), 'stale');
  fs.writeFileSync(path.join(dataDir, 'molecule.db-shm'), 'stale');
  fs.chmodSync(backup, 0o640);
  const hash = sha256File(backup);
  assert.throws(() => restoreDb({
    backup, dataDir, expectedSha256: 'f'.repeat(64), backupGid: process.getgid(),
  }), /live DB untouched/);
  assert.equal(fs.readFileSync(path.join(dataDir, 'molecule.db'), 'utf8'), 'corrupt-candidate-db');
  const result = restoreDb({ backup, dataDir, expectedSha256: hash, backupGid: process.getgid() });
  assert.equal(result.sha256, hash);
  assert.equal(fs.existsSync(path.join(dataDir, 'molecule.db-wal')), false);
  assert.equal(fs.existsSync(path.join(dataDir, 'molecule.db-shm')), false);
  assert.equal(fs.statSync(path.join(dataDir, 'molecule.db')).mode & 0o777, 0o600);
  // Idempotent re-run.
  assert.equal(restoreDb({ backup, dataDir, expectedSha256: hash, backupGid: process.getgid() }).sha256, hash);
});

test('restore.mjs schema-version refusal leaves live DB untouched', () => {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'updater-restore-schema-'));
  const backup = path.join(dir, 'backup-op1.db');
  execFileSync('sqlite3', [backup,
    'CREATE TABLE schema_migrations(version INTEGER); INSERT INTO schema_migrations VALUES (28);']);
  const dataDir = path.join(dir, 'data');
  fs.mkdirSync(dataDir);
  fs.writeFileSync(path.join(dataDir, 'molecule.db'), 'live-db');
  fs.chmodSync(backup, 0o640);
  const hash = sha256File(backup);
  assert.throws(() => restoreDb({
    backup, dataDir, expectedSha256: hash, expectedSchemaVersion: 30, backupGid: process.getgid(),
  }), /schema version 28 != expected 30/);
  assert.equal(fs.readFileSync(path.join(dataDir, 'molecule.db'), 'utf8'), 'live-db');
  const result = restoreDb({
    backup, dataDir, expectedSha256: hash, expectedSchemaVersion: 28, backupGid: process.getgid(),
  });
  assert.equal(result.schemaVersion, 28);
});
