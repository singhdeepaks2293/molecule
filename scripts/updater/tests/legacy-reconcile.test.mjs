// Legacy startup reconcile (#35): dangling retention for terminal
// ea2d, null-op env-update, identity-less old promoted terminal.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { Journal } from '../lib/journal.mjs';
import { Retention } from '../lib/retention.mjs';
import { UpdateOrchestrator } from '../lib/orchestrator.mjs';
import { reconcileLegacyDanglingIntents } from '../sidecar.mjs';

const tmp = () => fs.mkdtempSync(path.join(os.tmpdir(), 'legacy-'));
const ID1 = 'sha256:' + '1'.repeat(64);
const ID2 = 'sha256:' + '2'.repeat(64);

test('legacy dangling retention + env-update resolve on proof only', async () => {
  const dir = tmp();
  fs.writeFileSync(path.join(dir, '.env'),
    'MOLECULE_IMAGE=molecule-web:abc\nMOLECULE_HELPER_IMAGE_ID=sha256:helper\n');
  const journal = new Journal(path.join(dir, 'journal.jsonl')).load();
  // ea2d-shaped: retention intents, then terminal failed.
  journal.intent('retention-record', { operationId: 'ea2d', imageId: ID1,
    role: 'staged', deadline: '2999-01-01T00:00:00Z',
    retentionTag: 'molecule-web:retained-111111111111' });
  journal.intent('retention-record', { operationId: 'ea2d', imageId: ID2,
    role: 'staged', deadline: '2999-01-01T00:00:00Z',
    retentionTag: 'molecule-web:retained-222222222222' });
  journal.append('terminal', { operationId: 'ea2d', outcome: 'failed', reason: 'EACCES' });
  // seq590-shaped: null-op env-update already applied live.
  journal.intent('env-update', { operationId: null,
    oldManaged: {}, newManaged: { MOLECULE_HELPER_IMAGE_ID: 'sha256:helper' } });
  // Unproven: current-role retention, image absent -> stays dangling.
  journal.intent('retention-record', { operationId: 'ea2d', imageId: 'sha256:' + '3'.repeat(64),
    role: 'current', deadline: '2999-01-01T00:00:00Z',
    retentionTag: 'molecule-web:retained-333333333333' });
  const docker = {
    inspectImage: async (id) => (id === ID1 ? { Id: ID1 } : null),
    imageIdOf: async (tag) => (tag.endsWith('111111111111') ? ID1 : null),
  };
  const sc = { journal, docker, cfg: { projectDirectory: dir } };
  const resolved = await reconcileLegacyDanglingIntents(sc);
  assert.equal(resolved.length, 3, JSON.stringify(resolved));
  const dangling = journal.danglingIntents();
  assert.equal(dangling.length, 1);
  assert.equal(dangling[0].role, 'current', 'unproven current retention stays dangling');
  // Resolved retention protects ID1; absent staged ID2 not synthesized.
  const ret = new Retention({ journal, docker });
  assert.ok(ret.retainedImages().some((r) => r.imageId === ID1 && !r.danglingIntentSeq));
  assert.ok(!ret.retainedImages().some((r) => r.imageId === ID2));
  // Idempotent: second pass resolves nothing new.
  assert.equal((await reconcileLegacyDanglingIntents(sc)).length, 0);
});

test('legacy env-update superseded by later outcome resolves', async () => {
  const dir = tmp();
  fs.writeFileSync(path.join(dir, '.env'), 'MOLECULE_IMAGE=molecule-web:new\n');
  const journal = new Journal(path.join(dir, 'journal.jsonl')).load();
  journal.intent('env-update', { operationId: null,
    newManaged: { MOLECULE_IMAGE: 'molecule-web:never-applied' } });
  const later = journal.intent('env-update', { operationId: 'op2',
    newManaged: { MOLECULE_IMAGE: 'molecule-web:new' } });
  journal.outcome('env-update', { operationId: 'op2', intentSeq: later.seq });
  const sc = { journal, docker: {}, cfg: { projectDirectory: dir } };
  const resolved = await reconcileLegacyDanglingIntents(sc);
  assert.equal(resolved.length, 1);
  assert.equal(journal.danglingIntents().length, 0);
});

test('identity-less superseded promoted terminal does not block', async () => {
  const dir = tmp();
  const journal = new Journal(path.join(dir, 'journal.jsonl')).load();
  journal.append('terminal', { operationId: '35ff', outcome: 'promoted' });
  journal.append('terminal', { operationId: 'ea2d', outcome: 'failed', reason: 'EACCES' });
  const orch = Object.create(UpdateOrchestrator.prototype);
  orch.journal = journal;
  orch.gate = { gatePresent: () => false };
  orch.needsOperator = false;
  const res = await orch.resumePromotionTail('35ff');
  assert.equal(res.legacySuperseded, true);
  assert.equal(res.degraded, false);
  assert.equal(orch.needsOperator, false);
  // Observation journaled once only.
  await orch.resumePromotionTail('35ff');
  assert.equal(journal.find((r) =>
    r.action === 'promotion-tail-legacy-superseded').length, 1);
});

test('identity-less latest promoted terminal still degraded', async () => {
  const dir = tmp();
  const journal = new Journal(path.join(dir, 'journal.jsonl')).load();
  journal.append('terminal', { operationId: 'op1', outcome: 'promoted' });
  const orch = Object.create(UpdateOrchestrator.prototype);
  orch.journal = journal;
  orch.gate = { gatePresent: () => false };
  orch.clock = () => new Date();
  orch.needsOperator = false;
  const res = await orch.resumePromotionTail('op1');
  assert.equal(res.degraded, true);
  assert.equal(orch.needsOperator, true);
});
