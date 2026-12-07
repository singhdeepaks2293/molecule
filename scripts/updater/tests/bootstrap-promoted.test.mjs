import { test } from 'node:test';
import assert from 'node:assert/strict';
import { bootstrapPromoted } from '../sidecar.mjs';

// Regression (#35 live): bootstrap promotion health-passed but never
// re-attested, so the candidate engine started gated-inconsistent
// and refused auth.login. bootstrapPromoted completes the transition.
function fakeSc({ runningCommit = 'cand123', state = 'verifying' } = {}) {
  const calls = [];
  let opState = state;
  const sc = {
    journalError: null,
    needsOperator: true,
    journal: { append: (kind, rec) => calls.push(['journal', kind, rec]) },
    gate: {
      gatePresent: () => false,
      readAttestation: () => ({ attestationSeq: 1, gateState: 'absent' }),
      issue: (a) => { calls.push(['issue', a]); return { attestationSeq: 2, ...a }; },
    },
    engine: {
      authMe: async () => ({ username: 'admin', permissions: ['update:admin'] }),
      status: async () => ({
        operation: { operationId: 'op1', state: opState, candidateCommit: 'cand123' },
        deployment: { commit: runningCommit, schemaVersion: 30, instanceId: 'instance-uuid' },
      }),
      recordOutcome: async (id, outcome, expected) => {
        calls.push(['recordOutcome', id, outcome, expected]);
        opState = outcome;
      },
    },
    orchestrator: {
      needsOperator: true,
      dbEvidence: async (operationId) => ({
        operationId, operationState: opState, operationTerminal: opState === 'promoted',
        schemaVersion: 30, instanceId: 'instance-uuid', source: 'signed-status',
        observedAt: '2026-12-07T00:00:00Z',
      }),
    },
  };
  return { sc, calls };
}

test('bootstrapPromoted records promoted + issues fresh absent attestation', async () => {
  const { sc, calls } = fakeSc();
  const res = await bootstrapPromoted(sc, {
    acknowledge: true, operationId: 'op1', candidateCommit: 'cand123', sessionToken: 'tok',
  });
  assert.equal(res.promoted, true);
  assert.equal(res.attestationSeq, 2);
  assert.equal(res.schemaVersion, 30);
  assert.ok(calls.some((c) => c[0] === 'recordOutcome' && c[2] === 'promoted' && c[3] === 'verifying'));
  const issue = calls.find((c) => c[0] === 'issue')[1];
  assert.equal(issue.gateState, 'absent');
  assert.equal(issue.dbOperationEvidence.instanceId, 'instance-uuid');
  assert.equal(sc.needsOperator, false);
});

test('bootstrapPromoted refuses when running commit is not the candidate', async () => {
  const { sc } = fakeSc({ runningCommit: 'other999' });
  await assert.rejects(
    bootstrapPromoted(sc, { acknowledge: true, operationId: 'op1', candidateCommit: 'cand123' }),
    /running deployment commit/);
});

test('bootstrapPromoted requires acknowledgement', async () => {
  const { sc } = fakeSc();
  await assert.rejects(bootstrapPromoted(sc, {}), /acknowledgement/);
});
