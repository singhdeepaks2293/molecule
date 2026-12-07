import { test } from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { Journal } from '../lib/journal.mjs';
import { KeyMaterial } from '../lib/keybundle.mjs';
import {
  GateManager, verifyAttestation, validateAttestation,
} from '../lib/attestation.mjs';
import { reconcileDecision, recoveryByStage } from '../lib/reconcile.mjs';

function setup() {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'updater-test-'));
  const journal = new Journal(path.join(dir, 'journal.jsonl')).load();
  const keys = KeyMaterial.generate();
  const controlDir = path.join(dir, 'control');
  fs.mkdirSync(controlDir, { recursive: true });
  const identity = {
    deploymentId: 'instance-1',
    adoptionRecordHash: 'a'.repeat(64),
    controlVolumeId: 'control-uuid-1',
  };
  const gate = new GateManager({ journal, keys, controlDir, identity });
  const evidence = (state = 'promoted', terminal = true) => ({
    operationId: 'op1', operationState: state, operationTerminal: terminal,
    schemaVersion: 28, instanceId: 'instance-1', source: 'signed-status',
    observedAt: '2026-12-07T00:00:00Z',
  });
  return { dir, journal, keys, gate, controlDir, evidence };
}

test('journal hash chain verifies and tampering is detected', () => {
  const { dir, journal } = setup();
  journal.append('adoption', { deploymentId: 'instance-1' });
  const intent = journal.intent('compose-stop', { operationId: 'op1' });
  journal.outcome('compose-stop', { operationId: 'op1', intentSeq: intent.seq });
  const reloaded = new Journal(journal.file).load();
  assert.equal(reloaded.seq, 3);
  assert.equal(reloaded.headHash, journal.headHash);
  assert.equal(reloaded.danglingIntents().length, 0);

  // Edit a record: chain must break.
  const lines = fs.readFileSync(journal.file, 'utf8').split('\n');
  const rec = JSON.parse(lines[1]);
  rec.action = 'compose-up-candidate';
  lines[1] = JSON.stringify(rec);
  fs.writeFileSync(journal.file, lines.join('\n'));
  assert.throws(() => new Journal(journal.file).load(), /recordHash mismatch/);

  // Truncation: also detected, never repaired.
  const { journal: j2 } = setup();
  j2.append('adoption', {});
  fs.appendFileSync(j2.file, '{"seq":2,"kind":"inte');
  assert.throws(() => new Journal(j2.file).load(), /not valid JSON/);
  assert.ok(dir);
});

test('attestation exact fields, signature, tamper refusal', async () => {
  const { gate, keys, evidence } = setup();
  await gate.setGate({
    operationId: 'op1', cause: 'maintenance', operationState: 'maintenance',
    operationTerminal: false, dbOperationEvidence: evidence('maintenance', false),
  });
  const att = gate.readAttestation();
  assert.equal(att.gateState, 'set');
  assert.equal(verifyAttestation(att, keys.rawPublic), att);
  assert.throws(() => validateAttestation({ ...att, extra: 1 }), /fields must be exactly/);
  const { signature, ...noSig } = att;
  assert.throws(() => validateAttestation(noSig), /fields must be exactly/);
  assert.throws(() => verifyAttestation({ ...att, gateState: 'absent' }, keys.rawPublic),
    /signature invalid/);
  assert.throws(() => validateAttestation({
    ...att, dbOperationEvidence: { ...att.dbOperationEvidence, extra: 1 },
  }), /fields must be exactly/);
});

test('two-phase clear happy path: A -> intent -> removal -> outcome -> B', async () => {
  const { gate, journal, evidence } = setup();
  await gate.setGate({
    operationId: 'op1', cause: 'maintenance', operationState: 'maintenance',
    operationTerminal: false, dbOperationEvidence: evidence('maintenance', false),
  });
  const { attestationA, attestationB } = await gate.clearGate({
    operationId: 'op1', operationState: 'promoted',
    dbEvidenceProvider: async () => evidence(),
  });
  assert.equal(attestationA.gateState, 'set');
  assert.equal(attestationB.gateState, 'absent');
  assert.equal(gate.gatePresent(), false);
  const kinds = journal.records.map((r) => `${r.kind}:${r.action || ''}`);
  const intentIdx = kinds.indexOf('intent:gate-clear');
  const outcomeIdx = kinds.indexOf('outcome:gate-cleared');
  assert.ok(intentIdx > 0 && outcomeIdx > intentIdx);
  const outcome = journal.records[outcomeIdx];
  assert.equal(outcome.removedBy, 'sidecar');
  assert.equal(outcome.dirFsync, true);
  // Consistent ungated reconciliation.
  const rec = await gate.reconcileGate({ dbEvidenceProvider: async () => evidence() });
  assert.equal(rec.action, 'consistent-ungated');
});

test('crash window: gate absent, intent present, outcome missing = ambiguous recovery, never B', async () => {
  const { gate, journal, evidence } = setup();
  await gate.setGate({
    operationId: 'op1', cause: 'maintenance', operationState: 'maintenance',
    operationTerminal: false, dbOperationEvidence: evidence('maintenance', false),
  });
  // Simulate crash after attestation A + intent + gate removal,
  // before the durable outcome (or external deletion: identical).
  const attA = gate.issue({
    operationId: 'op1', operationState: 'promoted', operationTerminal: true,
    dbOperationEvidence: evidence(), gateState: 'set',
  });
  journal.intent('gate-clear', { operationId: 'op1', attestationSeqA: attA.attestationSeq });
  gate.removeGateFile();
  const rec = await gate.reconcileGate({ dbEvidenceProvider: async () => evidence() });
  assert.equal(rec.action, 'recovery');
  assert.equal(rec.requiresOperator, true);
  assert.match(rec.reason, /ambiguous/);
  assert.equal(gate.gatePresent(), true, 'gate recreated');
  assert.equal(gate.readAttestation().gateState, 'set');
  assert.equal(gate.readAttestation().operationState, 'recovery');
  // No gate-cleared outcome was backfilled.
  assert.equal(journal.find((r) => r.action === 'gate-cleared').length, 0);

  // Operator path: fresh two-phase clear from the recreated gate.
  const cleared = await gate.operatorReconcileClear({
    acknowledge: true, operationId: 'op1', operationState: 'promoted',
    dbEvidenceProvider: async () => evidence(),
  });
  assert.equal(cleared.attestationB.gateState, 'absent');
  assert.equal(gate.gatePresent(), false);
});

test('crash window: durable outcome present completes clear automatically (issues B)', async () => {
  const { gate, journal, evidence } = setup();
  await gate.setGate({
    operationId: 'op1', cause: 'maintenance', operationState: 'maintenance',
    operationTerminal: false, dbOperationEvidence: evidence('maintenance', false),
  });
  const attA = gate.issue({
    operationId: 'op1', operationState: 'promoted', operationTerminal: true,
    dbOperationEvidence: evidence(), gateState: 'set',
  });
  const intent = journal.intent('gate-clear', { operationId: 'op1', attestationSeqA: attA.attestationSeq });
  gate.removeGateFile();
  journal.outcome('gate-cleared', {
    operationId: 'op1', intentSeq: intent.seq, intentHash: intent.recordHash,
    attestationSeqA: attA.attestationSeq, removedBy: 'sidecar', dirFsync: true,
  });
  // Crash before B. Reconciliation issues B on fresh evidence.
  const rec = await gate.reconcileGate({ dbEvidenceProvider: async () => evidence() });
  assert.equal(rec.action, 'completed-clear-issued-b');
  assert.equal(gate.readAttestation().gateState, 'absent');
});

test('unexplained gate loss and unexplained gate presence go to recovery', async () => {
  const { gate, evidence } = setup();
  await gate.setGate({
    operationId: 'op1', cause: 'maintenance', operationState: 'maintenance',
    operationTerminal: false, dbOperationEvidence: evidence('maintenance', false),
  });
  gate.removeGateFile(); // external deletion, no intent at all
  let rec = await gate.reconcileGate({ dbEvidenceProvider: async () => evidence() });
  assert.equal(rec.action, 'recovery');
  assert.equal(gate.gatePresent(), true);

  const s2 = setup();
  s2.gate.issue({
    operationId: 'op1', operationState: 'promoted', operationTerminal: true,
    dbOperationEvidence: s2.evidence(), gateState: 'absent',
  });
  s2.gate.writeGateFile('op1', 'planted'); // no gate-set intent
  rec = await s2.gate.reconcileGate({ dbEvidenceProvider: async () => s2.evidence() });
  assert.equal(rec.action, 'recovery');
  assert.equal(s2.gate.gatePresent(), true, 'never delete gate to match attestation');
});

test('interrupted set transition completes on intent proof', async () => {
  const { gate, journal, evidence } = setup();
  gate.issue({
    operationId: 'op1', operationState: 'promoted', operationTerminal: true,
    dbOperationEvidence: evidence(), gateState: 'absent',
  });
  journal.intent('gate-set', { operationId: 'op1', cause: 'maintenance', operationState: 'maintenance' });
  gate.writeGateFile('op1', 'maintenance');
  const rec = await gate.reconcileGate({
    dbEvidenceProvider: async () => evidence('maintenance', false),
  });
  assert.equal(rec.action, 'completed-set');
  assert.equal(gate.readAttestation().gateState, 'set');
});

test('clear refused for recovery / non-terminal states', async () => {
  const { gate, evidence } = setup();
  await gate.setGate({
    operationId: 'op1', cause: 'maintenance', operationState: 'maintenance',
    operationTerminal: false, dbOperationEvidence: evidence('maintenance', false),
  });
  await assert.rejects(gate.clearGate({
    operationId: 'op1', operationState: 'recovery',
    dbEvidenceProvider: async () => evidence('recovery'),
  }), /not a conclusive terminal/);
});

test('reconciliation table + recovery by stage', () => {
  assert.equal(reconcileDecision({ gatePresent: false, attestationGateState: 'set',
    gateClearIntent: true, gateClearedOutcome: false, operationState: 'promoted' }).action,
    'ambiguous-clear-operator-reconcile');
  assert.equal(reconcileDecision({ gatePresent: false, attestationGateState: 'set',
    gateClearIntent: true, gateClearedOutcome: true, operationState: 'promoted' }).action,
    'issue-attestation-b');
  assert.equal(reconcileDecision({ journalOk: false }).action, 'journal-unavailable-gate-recovery');
  assert.equal(reconcileDecision({ retainedImageMissingRole: 'rollback' }).consequence, 'gated-recovery');
  assert.equal(reconcileDecision({ retainedImageMissingRole: 'historical-retained' }).consequence, 'breach-ack-required');
  assert.equal(recoveryByStage('migrating', { persistedDeadline: 'x' }).deadline, 'x');
  assert.equal(recoveryByStage('building').oldContainer, 'serving');
});

test('setGate: alreadySet same-op only, beginMaintenance still runs, throw rolls back new gate', async () => {
  const { gate, evidence } = setup();
  await gate.setGate({
    operationId: 'op1', cause: 'maintenance', operationState: 'maintenance',
    operationTerminal: false, dbOperationEvidence: evidence('maintenance', false),
  });
  // Another operation cannot adopt the gate.
  await assert.rejects(gate.setGate({
    operationId: 'op2', cause: 'maintenance', operationState: 'maintenance',
    operationTerminal: false, dbOperationEvidence: evidence('maintenance', false),
  }), /gate already set for operation op1/);
  // Same-operation retry still runs beginMaintenance.
  let began = 0;
  const again = await gate.setGate({
    operationId: 'op1', cause: 'maintenance', operationState: 'maintenance',
    operationTerminal: false, dbOperationEvidence: evidence('maintenance', false),
    beginMaintenance: async () => { began++; },
  });
  assert.equal(again.alreadySet, true);
  assert.equal(began, 1);
  assert.equal(gate.gatePresent(), true);

  // beginMaintenance throw after writing a NEW gate rolls it back.
  const s2 = setup();
  await assert.rejects(s2.gate.setGate({
    operationId: 'op1', cause: 'maintenance', operationState: 'maintenance',
    operationTerminal: false, dbOperationEvidence: s2.evidence('maintenance', false),
    beginMaintenance: async () => { throw new Error('maintenance refused'); },
  }), /maintenance refused/);
  assert.equal(s2.gate.gatePresent(), false, 'new gate file rolled back');
  const outcome = s2.journal.last((r) => r.kind === 'outcome' && r.action === 'gate-set');
  assert.equal(outcome.gateRolledBack, true);
});
