import { test } from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { Journal } from '../lib/journal.mjs';
import { Retention } from '../lib/retention.mjs';
import { safeBackupPath, verifyBackupFile } from '../lib/backup.mjs';
import { restoreDb } from '../restore.mjs';
import { UpdateOrchestrator } from '../lib/orchestrator.mjs';

function tmpJournal() {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'ds-audit-'));
  return { dir, journal: new Journal(path.join(dir, 'j.jsonl')).load() };
}
const ID = 'sha256:' + 'a'.repeat(64);

test('retention: failed delete keeps record; dangling retention intent protects', async () => {
  const { journal } = tmpJournal();
  const docker = { async tagImage() {}, async verifyTagResolvesTo() {},
    async imageIdOf() { return null; }, async inspectImage() { return { Id: ID }; },
    async deleteImage() { throw new Error('in use'); } };
  const ret = new Retention({ journal, docker });
  await ret.recordRetained({ imageId: ID, role: 'historical-retained',
    deadlineISO: new Date(Date.now() - 1000).toISOString(), operationId: 'op1' });
  assert.deepEqual(await ret.pruneEligible('op2'), []);
  assert.equal(ret.retainedImages().length, 1, 'error outcome must not drop record');
  // Dangling intent (crash before retention record) synthesizes protection.
  const ID2 = 'sha256:' + 'b'.repeat(64);
  journal.intent('retention-record', { operationId: 'op3', imageId: ID2,
    role: 'rollback', deadline: new Date(Date.now() + 1e6).toISOString(),
    retentionTag: 'molecule-web:retained-bbbbbbbbbbbb' });
  assert.ok(ret.retainedImages().some((r) => r.imageId === ID2 && r.danglingIntentSeq));
  // moveAlias failure resolves intent with error outcome.
  docker.tagImage = async () => { throw new Error('tag boom'); };
  await assert.rejects(ret.moveAlias('staged', ID, 'op4'), /tag boom/);
  assert.equal(journal.danglingIntents().filter((d) => d.action === 'alias-move').length, 0);
});

test('backup path traversal and symlink refused', async () => {
  const { dir } = tmpJournal();
  assert.throws(() => safeBackupPath(dir, '../evil.db'), /unsafe/);
  assert.throws(() => safeBackupPath(dir, 'backup-../../evil.db'), /unsafe/);
  assert.equal(safeBackupPath(dir, 'backup-op1.db'), path.join(dir, 'backup-op1.db'));
  const target = path.join(dir, 'real.db'); fs.writeFileSync(target, 'x');
  const link = path.join(dir, 'backup-op1.db'); fs.symlinkSync(target, link);
  await assert.rejects(verifyBackupFile(link), /not a regular file/);
  assert.throws(() => restoreDb({ backup: link, dataDir: dir,
    expectedSha256: '0'.repeat(64) }), /not a regular file/);
});

test('previousImageRef: stale env snapshot never restored', async () => {
  const { journal } = tmpJournal();
  const orch = Object.create(UpdateOrchestrator.prototype);
  orch.journal = journal;
  const deployed = { commit: 'a'.repeat(40), imageId: ID };
  orch.docker = { async imageIdOf(ref) {
    return ref === 'molecule-web:custom' ? ID : 'sha256:' + 'c'.repeat(64); } };
  assert.equal(await orch.previousImageRef(deployed, 'molecule-web:custom'),
    'molecule-web:custom');
  assert.equal(await orch.previousImageRef(deployed, 'molecule-web:stale'),
    'molecule-web:' + 'a'.repeat(12));
  assert.ok(journal.records.some((r) => r.action === 'env-snapshot-stale'));
});
