import { test } from 'node:test';
import assert from 'node:assert/strict';
import { bootstrapPromoted } from '../sidecar.mjs';

// Regression (#35 live): bootstrap promotion health-passed but never
// re-attested, so the candidate engine started gated-inconsistent
// and refused auth.login. bootstrapPromoted completes the transition.
function fakeSc({ runningCommit = 'cand123', state = 'verifying', deployedCommit = null, journalRecords = [] } = {}) {
  const calls = [];
  let opState = state;
  const terminal = () => ['promoted', 'rolled_back', 'recovery', 'failed', 'cancelled'].includes(opState);
  const sc = {
    journalError: null,
    needsOperator: true,
    journal: { records: journalRecords, append: (kind, rec) => calls.push(['journal', kind, rec]) },
    gate: {
      gatePresent: () => false,
      readAttestation: () => ({ attestationSeq: 1, gateState: 'absent' }),
      issue: (a) => { calls.push(['issue', a]); return { attestationSeq: 2, ...a }; },
    },
    engine: {
      authMe: async () => ({ username: 'admin', permissions: ['update:admin'] }),
      status: async () => ({
        operation: { operationId: 'op1', state: opState, candidateCommit: 'cand123' },
        deployment: { commit: runningCommit, schemaVersion: 30, instanceId: 'instance-uuid',
          gate: { decision: terminal() ? 'normal' : 'gated-inconsistent',
            gated: !terminal(), gatePresent: false,
            reasons: terminal() ? [] : ['database instance_id does not match adoption marker deploymentId'] } },
      }),
      recordOutcome: async (id, outcome, expected) => {
        calls.push(['recordOutcome', id, outcome, expected]);
        opState = outcome;
      },
    },
    orchestrator: {
      needsOperator: true,
      latestDeployedCommit: () => deployedCommit,
      dbEvidence: async (operationId) => ({
        operationId, operationState: opState, operationTerminal: terminal(),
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
  assert.equal(res.engineGate.gated, false);
  assert.equal(res.engineGate.decision, 'normal');
});

test('bootstrapPromoted reattestOnly over newer manually-promoted engine', async () => {
  // Live 2026-12-07: promoted candidate 72aff1f predated the
  // instance-binding gate fix; attestationSeq 2 left login gated.
  // Operator manually promotes newer HEAD, then re-attests the
  // terminal operation on fresh evidence (running commit differs).
  const { sc, calls } = fakeSc({ runningCommit: 'newer456', state: 'promoted' });
  const res = await bootstrapPromoted(sc, {
    acknowledge: true, operationId: 'op1', reattestOnly: true,
  });
  assert.equal(res.promoted, true);
  assert.equal(res.candidateCommit, 'cand123');
  assert.equal(res.runningCommit, 'newer456');
  assert.ok(!calls.some((c) => c[0] === 'recordOutcome'), 'terminal outcome not re-recorded');
  const issue = calls.find((c) => c[0] === 'issue')[1];
  assert.equal(issue.gateState, 'absent');
  assert.equal(issue.operationState, 'promoted');
  // Without reattestOnly the running-commit proof still refuses.
  const { sc: sc2 } = fakeSc({ runningCommit: 'newer456', state: 'promoted' });
  await assert.rejects(
    bootstrapPromoted(sc2, { acknowledge: true, operationId: 'op1' }),
    /running deployment commit/);
  // reattestOnly never attests a non-terminal operation.
  const { sc: sc3 } = fakeSc({ runningCommit: 'newer456', state: 'verifying' });
  await assert.rejects(
    bootstrapPromoted(sc3, { acknowledge: true, operationId: 'op1', reattestOnly: true }),
    /reattestOnly requires a promoted operation/);
});

test('bootstrapPromoted refuses when running commit is not the candidate', async () => {
  const { sc } = fakeSc({ runningCommit: 'other999' });
  await assert.rejects(
    bootstrapPromoted(sc, { acknowledge: true, operationId: 'op1', candidateCommit: 'cand123' }),
    /running deployment commit/);
});

test('bootstrapPromoted gate-absent terminal failed/rolled_back re-attests deployed running', async () => {
  // Live #35 2026-12-07: gate cleared by terminal reconcile, but
  // attestation operation != DB latest (failed candidate 047175b,
  // running/deployed 7b384d2) -> gated-inconsistent, sign-in
  // refused, and recovery dead-ended on running != candidate.
  for (const state of ['failed', 'rolled_back']) {
    const { sc, calls } = fakeSc({ runningCommit: 'prev123', state, deployedCommit: 'prev123',
      journalRecords: [{ kind: 'terminal', operationId: 'op1', outcome: state, reason: 'backup destination already exists' }] });
    const res = await bootstrapPromoted(sc, { acknowledge: true });
    assert.equal(res.promoted, false, state);
    assert.equal(res.reattestedTerminalDeployed, true, state);
    assert.equal(res.operationState, state);
    assert.equal(res.candidateCommit, 'cand123');
    assert.equal(res.runningCommit, 'prev123');
    assert.equal(res.attestationSeq, 2);
    assert.equal(res.engineGate.decision, 'normal');
    assert.ok(!calls.some((c) => c[0] === 'recordOutcome'), 'terminal outcome not re-recorded');
    const issue = calls.find((c) => c[0] === 'issue')[1];
    assert.equal(issue.operationId, 'op1');
    assert.equal(issue.operationState, state);
    assert.equal(issue.operationTerminal, true);
    assert.equal(issue.gateState, 'absent');
    assert.equal(issue.dbOperationEvidence.operationState, state);
    const ack = calls.find((c) => c[0] === 'journal' && c[1] === 'operator-acknowledge')[2];
    assert.equal(ack.action, 'reattest-terminal-deployed');
    assert.equal(sc.needsOperator, false);
  }
  // Running release is not the deployed truth: refuse, no issue.
  const bad = fakeSc({ runningCommit: 'other999', state: 'failed', deployedCommit: 'prev123' });
  await assert.rejects(bootstrapPromoted(bad.sc, { acknowledge: true }), /!= deployed prev123/);
  assert.ok(!bad.calls.some((c) => c[0] === 'issue'));
  // Journal terminal disagrees with DB state: refuse.
  const disagree = fakeSc({ runningCommit: 'prev123', state: 'failed', deployedCommit: 'prev123',
    journalRecords: [{ kind: 'terminal', operationId: 'op1', outcome: 'promoted' }] });
  await assert.rejects(bootstrapPromoted(disagree.sc, { acknowledge: true }), /journal terminal promoted disagrees/);
  assert.ok(!disagree.calls.some((c) => c[0] === 'issue'));
});

test('bootstrapPromoted requires acknowledgement', async () => {
  const { sc } = fakeSc();
  await assert.rejects(bootstrapPromoted(sc, {}), /acknowledgement/);
});

test('reattestOnly journals running commit as deployed + advances repo', async () => {
  const { sc, calls } = fakeSc({ runningCommit: 'newer456', state: 'promoted' });
  sc.orchestrator.advanceRepoVolume = async (op, commit) => calls.push(['advanceRepo', op, commit]);
  sc.docker = { findAppContainer: async () => ({ Image: 'sha256:img-newer' }) };
  sc.cfg = { projectName: 'molecule', service: 'molecule-web' };
  // No operationId: defaults to the attested operation, not latest.
  sc.gate.readAttestation = () => ({ attestationSeq: 3, gateState: 'absent', operationId: 'op1' });
  const res = await bootstrapPromoted(sc, { acknowledge: true, reattestOnly: true });
  assert.equal(res.runningCommit, 'newer456');
  const ack = calls.find((c) => c[0] === 'journal' && c[1] === 'operator-acknowledge')[2];
  assert.equal(ack.runningCommit, 'newer456');
  assert.equal(ack.runningImageId, 'sha256:img-newer');
  assert.ok(calls.some((c) => c[0] === 'advanceRepo' && c[2] === 'newer456'));
});

test('latestDeployedRecord: bootstrap running commit supersedes stale terminal', async () => {
  const { UpdateOrchestrator } = await import('../lib/orchestrator.mjs');
  const orch = Object.create(UpdateOrchestrator.prototype);
  orch.adoption = { deployedCommit: 'adopted0', deployedImageId: 'img0' };
  orch.journal = { records: [
    { kind: 'terminal', outcome: 'promoted', candidateCommit: '72aff1f', candidateImageId: null },
    { kind: 'operator-acknowledge', action: 'bootstrap-promoted', runningCommit: '7b384d2', runningImageId: 'img7' },
    { kind: 'terminal', outcome: 'failed', candidateCommit: '0f30ba7' },
  ] };
  assert.equal(orch.latestDeployedCommit(), '7b384d2');
  assert.equal(orch.latestDeployedImageId(), 'img7');
  // A later orchestrator promotion wins again.
  orch.journal.records.push(
    { kind: 'terminal', outcome: 'promoted', candidateCommit: 'next999', candidateImageId: 'img9' });
  assert.equal(orch.latestDeployedCommit(), 'next999');
  assert.equal(orch.latestDeployedImageId(), 'img9');
});

test('bootstrapPromoted surfaces repoAdvance result (failure not swallowed)', async () => {
  const { sc } = fakeSc({ runningCommit: 'newer456', state: 'promoted' });
  sc.orchestrator.advanceRepoVolume = async () => ({ ok: false, candidateCommit: 'newer456', error: 'repo checkout failed (1): permission denied' });
  const res = await bootstrapPromoted(sc, { acknowledge: true, operationId: 'op1', reattestOnly: true });
  assert.equal(res.repoAdvance.ok, false);
  assert.match(res.repoAdvance.error, /permission denied/);
});

test('advanceRepoVolume verifies HEAD and returns failure instead of swallowing', async () => {
  const { UpdateOrchestrator } = await import('../lib/orchestrator.mjs');
  const mk = (runner) => {
    const orch = Object.create(UpdateOrchestrator.prototype);
    orch.cfg = { repoDir: '/repo' };
    orch.journal = { records: [], intent: (a, f) => ({ seq: 1, action: a, ...f }),
      outcome: () => {}, observation: (a, f) => orch.journal.records.push({ kind: 'observation', action: a, ...f }) };
    orch.runner = runner;
    return orch;
  };
  const target = 'b'.repeat(40);
  const okOrch = mk(async (argv) => argv.includes('rev-parse')
    ? { code: 0, stdout: target + '\n', stderr: '' } : { code: 0, stdout: '', stderr: '' });
  const ok = await okOrch.advanceRepoVolume('op1', target);
  assert.equal(ok.ok, true); assert.equal(ok.head, target); assert.equal(ok.groupWritable, true);

  const failOrch = mk(async (argv) => argv.includes('checkout')
    ? { code: 1, stdout: '', stderr: 'error: unable to unlink old file: Permission denied' }
    : { code: 0, stdout: '', stderr: '' });
  const bad = await failOrch.advanceRepoVolume('op1', target);
  assert.equal(bad.ok, false);
  assert.match(bad.error, /repo checkout .* failed \(1\): .*Permission denied/);
  assert.ok(failOrch.journal.records.some((r) => r.action === 'repo-volume-advance-failed'));
});

test('statusReport: deployed truth + execute failure + repo advance failure surfaced', async () => {
  const { statusReport } = await import('../sidecar.mjs');
  const sc = {
    adoption: { deployedCommit: '78b3a62', baselineUnverified: true },
    reconciled: true, needsOperator: false, journalError: null,
    cfg: { helperImageId: 'img' }, keys: { fingerprint: 'fp' },
    gate: { gatePresent: () => false },
    approvals: { latest: () => null },
    orchestrator: { runningOperationId: null, lastResult: { outcome: 'failed', error: 'manifest disagrees' },
      latestDeployedCommit: () => '7b384d2' },
    journal: { stats: () => ({}), records: [
      { kind: 'observation', action: 'repo-volume-advance-failed', operationId: 'op0', candidateCommit: '7b384d2', error: 'checkout denied' },
      { kind: 'observation', action: 'execute-failure', operationId: 'ad8eecd4', phase: 'verify', error: 'manifest disagrees: manifest.previousCommit' },
    ] },
  };
  const r = statusReport(sc);
  assert.equal(r.currentCommit, '7b384d2');
  assert.equal(r.deployedCommit, '7b384d2');
  assert.equal(r.lastExecuteFailure.operationId, 'ad8eecd4');
  assert.match(r.lastExecuteFailure.error, /manifest\.previousCommit/);
  assert.match(r.repoAdvanceFailure.error, /checkout denied/);
});

test('reconcileTerminalGate clears gate-present rolled_back, resets env, recreates', async () => {
  const { reconcileTerminalGate } = await import('../sidecar.mjs');
  const fs = await import('node:fs');
  const os = await import('node:os');
  const path = await import('node:path');
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'term-gate-'));
  fs.writeFileSync(path.join(dir, '.env'), 'MOLECULE_IMAGE=molecule-web:cand12345678\nMOLECULE_START_MAINTENANCE=1\n');
  const calls = [];
  const sc = {
    journalError: null, needsOperator: true,
    cfg: { projectDirectory: dir },
    journal: { records: [
      { kind: 'terminal', operationId: 'op1', outcome: 'rolled_back', reason: 'health deadline expired; last health: gate: gated-inconsistent' },
    ], append: (kind, rec) => calls.push(['journal', kind, rec]),
      intent: (a, rec) => ({ seq: 1, action: a, ...rec }),
      outcome: (a, rec) => calls.push(['outcome', a, rec]),
      observation: (a, rec) => calls.push(['obs', a, rec]) },
    gate: {
      gatePresent: () => true,
      readAttestation: () => ({ attestationSeq: 9, gateState: 'set', operationId: 'op1' }),
      operatorReconcileClear: async (a) => { calls.push(['clear', a]); return { attestationB: { attestationSeq: 11 } }; },
    },
    engine: {
      status: async () => ({
        operation: { operationId: 'op1', state: 'rolled_back', candidateCommit: 'cand1234567890' },
        deployment: { commit: 'prev1234567890', gate: { decision: 'normal', gated: false, gatePresent: false, reasons: [] } },
      }),
    },
    orchestrator: { runningOperationId: null, needsOperator: true,
      latestDeployedCommit: () => 'prev1234567890',
      dbEvidence: async () => ({ operationId: 'op1', operationState: 'rolled_back', operationTerminal: true }) },
    compose: { upService: async () => calls.push(['up']) },
  };
  const res = await reconcileTerminalGate(sc, { acknowledge: true });
  assert.equal(res.cleared, true);
  assert.equal(res.operationState, 'rolled_back');
  assert.match(res.reason, /gate: gated-inconsistent/);
  assert.equal(res.attestationSeq, 11);
  const clear = calls.find((c) => c[0] === 'clear')[1];
  assert.equal(clear.allowRecoveryState, false);
  assert.equal(res.ungatedRestart.ok, true, JSON.stringify(res.ungatedRestart));
  const env = fs.readFileSync(path.join(dir, '.env'), 'utf8');
  assert.match(env, /MOLECULE_START_MAINTENANCE=0/);
  assert.match(env, /MOLECULE_IMAGE=molecule-web:prev12345678/);
  assert.ok(calls.some((c) => c[0] === 'up'));
  assert.equal(sc.needsOperator, false);
});

test('reconcileTerminalGate recovery state clears only with running deployed proof', async () => {
  const { reconcileTerminalGate } = await import('../sidecar.mjs');
  const mk = (runningCommit) => {
    const calls = [];
    return { calls, sc: {
      journalError: null, needsOperator: true, cfg: {},
      journal: { records: [
        { kind: 'terminal', operationId: 'op1', outcome: 'recovery', reason: 'previous health failed' },
      ], append: () => {}, observation: () => {} },
      gate: { gatePresent: () => true,
        readAttestation: () => ({ attestationSeq: 9, gateState: 'set', operationId: 'op1' }),
        operatorReconcileClear: async (a) => { calls.push(a); return { attestationB: { attestationSeq: 12 } }; } },
      engine: { status: async () => ({
        operation: { operationId: 'op1', state: 'recovery', candidateCommit: 'cand1234567890' },
        deployment: { commit: runningCommit },
      }) },
      orchestrator: { runningOperationId: null, latestDeployedCommit: () => 'prev1234567890',
        dbEvidence: async () => ({}) },
    } };
  };
  const ok = mk('prev1234567890');
  const res = await reconcileTerminalGate(ok.sc, { acknowledge: true });
  assert.equal(res.operationState, 'recovery');
  assert.equal(ok.calls[0].allowRecoveryState, true);
  const bad = mk('cand1234567890');
  await assert.rejects(reconcileTerminalGate(bad.sc, { acknowledge: true }), /running deployment commit/);
});

test('reconcileTerminalGate refuses non-terminal without journal terminal; bootstrap delegates gate-present', async () => {
  const { reconcileTerminalGate, bootstrapPromoted } = await import('../sidecar.mjs');
  const sc = {
    journalError: null, cfg: {},
    journal: { records: [], append: () => {}, observation: () => {} },
    gate: { gatePresent: () => true,
      readAttestation: () => ({ attestationSeq: 9, gateState: 'set', operationId: 'op1' }),
      operatorReconcileClear: async () => { throw new Error('must not clear'); } },
    engine: { status: async () => ({
      operation: { operationId: 'op1', state: 'validating', candidateCommit: 'cand1234567890' },
      deployment: { commit: 'cand1234567890' },
    }) },
    orchestrator: { runningOperationId: null, latestDeployedCommit: () => 'prev1234567890',
      dbEvidence: async () => ({}) },
  };
  await assert.rejects(reconcileTerminalGate(sc, { acknowledge: true }), /non-terminal/);
  await assert.rejects(bootstrapPromoted(sc, { acknowledge: true }), /non-terminal/);
});
