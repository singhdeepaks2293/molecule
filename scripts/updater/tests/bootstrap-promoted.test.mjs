import { test } from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { bootstrapPromoted } from '../sidecar.mjs';
import { commitTag } from '../lib/retention.mjs';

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
    cfg: { projectName: 'molecule', service: 'molecule-web', healthTimeoutMs: 180000,
      projectDirectory: (() => {
        const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'bootstrap-env-'));
        fs.writeFileSync(path.join(dir, '.env'),
          `MOLECULE_IMAGE=${commitTag(runningCommit)}\nMOLECULE_START_MAINTENANCE=0\n`);
        return dir;
      })() },
    docker: {
      findAppContainer: async () => ({ Id: 'app1', Image: 'sha256:app',
        State: { Running: true, StartedAt: '2026-12-07T00:00:00Z' },
        Config: { Labels: { 'org.opencontainers.image.revision': runningCommit } } }),
      imageIdOf: async () => 'sha256:app',
    },
    orchestrator: {
      needsOperator: true,
      pollHealth: async (operationId, commit, deadline, expected) => {
        calls.push(['pollHealth', operationId, commit, expected]);
        return { passed: true, report: { commit, passed: true } };
      },
      finalHealthDeadline: () => new Date(Date.now() + 300000),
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
  for (const state of ['failed', 'rolled_back', 'cancelled', 'recovery']) {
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

test('bootstrapPromoted supersedes stale verifying duplicate, re-attests deployed', async () => {
  // Live #35 2026-12-07: latest op verifying (duplicate prepare
  // after conclusive failed op), gate absent inconsistent,
  // recovery refused "reattestOnly requires a promoted operation".
  const { sc, calls } = fakeSc({ runningCommit: 'prev123', state: 'verifying',
    deployedCommit: 'prev123',
    journalRecords: [{ kind: 'terminal', operationId: 'opPrev', outcome: 'failed', reason: 'backup collision' }] });
  const res = await bootstrapPromoted(sc, { acknowledge: true, reattestOnly: true });
  assert.equal(res.promoted, false);
  assert.equal(res.reattestedTerminalDeployed, true);
  assert.equal(res.operationState, 'cancelled');
  assert.equal(res.supersededStaleOperation.state, 'verifying');
  assert.equal(res.supersededStaleOperation.priorTerminalOperationId, 'opPrev');
  assert.equal(res.supersededStaleOperation.priorTerminalOutcome, 'failed');
  assert.ok(calls.some((c) => c[0] === 'recordOutcome' && c[1] === 'op1' &&
    c[2] === 'cancelled' && c[3] === 'verifying'));
  const term = calls.find((c) => c[0] === 'journal' && c[1] === 'terminal')[2];
  assert.equal(term.via, 'operator-supersede-stale');
  const issue = calls.find((c) => c[0] === 'issue')[1];
  assert.equal(issue.operationId, 'op1');
  assert.equal(issue.operationState, 'cancelled');
  assert.equal(issue.gateState, 'absent');
  assert.equal(res.engineGate.decision, 'normal');
  // No conclusive prior terminal: still refuses, nothing recorded.
  const noPrev = fakeSc({ runningCommit: 'prev123', state: 'verifying', deployedCommit: 'prev123' });
  await assert.rejects(
    bootstrapPromoted(noPrev.sc, { acknowledge: true, reattestOnly: true }),
    /no conclusive prior terminal/);
  assert.ok(!noPrev.calls.some((c) => c[0] === 'recordOutcome' || c[0] === 'issue'));
  // Journal shows the verifying op executed: refuse supersede.
  const ran = fakeSc({ runningCommit: 'prev123', state: 'verifying', deployedCommit: 'prev123',
    journalRecords: [
      { kind: 'terminal', operationId: 'opPrev', outcome: 'failed' },
      { kind: 'run-accepted', operationId: 'op1' },
    ] });
  await assert.rejects(
    bootstrapPromoted(ran.sc, { acknowledge: true, reattestOnly: true }),
    /journal shows it executed/);
  assert.ok(!ran.calls.some((c) => c[0] === 'recordOutcome' || c[0] === 'issue'));
  // Running is not deployed truth: refuse.
  const wrong = fakeSc({ runningCommit: 'other999', state: 'verifying', deployedCommit: 'prev123',
    journalRecords: [{ kind: 'terminal', operationId: 'opPrev', outcome: 'failed' }] });
  await assert.rejects(
    bootstrapPromoted(wrong.sc, { acknowledge: true, reattestOnly: true }),
    /!= deployed prev123/);
  // Run in flight: refuse before anything.
  const busy = fakeSc({ runningCommit: 'prev123', state: 'verifying', deployedCommit: 'prev123',
    journalRecords: [{ kind: 'terminal', operationId: 'opPrev', outcome: 'failed' }] });
  busy.sc.orchestrator.runningOperationId = 'op1';
  await assert.rejects(
    bootstrapPromoted(busy.sc, { acknowledge: true, reattestOnly: true }),
    /still running/);
});

test('bootstrapPromoted requires acknowledgement', async () => {
  const { sc } = fakeSc();
  await assert.rejects(bootstrapPromoted(sc, {}), /acknowledgement/);
});

test('reattestOnly journals running commit as deployed + advances repo', async () => {
  const { sc, calls } = fakeSc({ runningCommit: 'newer456', state: 'promoted' });
  sc.orchestrator.advanceRepoVolume = async (op, commit) => calls.push(['advanceRepo', op, commit]);
  sc.docker = { findAppContainer: async () => ({ Id: 'app1', Image: 'sha256:img-newer',
      State: { Running: true },
      Config: { Labels: { 'org.opencontainers.image.revision': 'newer456' } } }),
    imageIdOf: async () => 'sha256:img-newer' };
  sc.cfg = { ...sc.cfg, projectName: 'molecule', service: 'molecule-web' };
  // No operationId: routes on the DB latest operation (op1 from
  // signed status), NOT the attested older operation.
  sc.gate.readAttestation = () => ({ attestationSeq: 3, gateState: 'absent', operationId: 'opOld' });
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
    cfg: { projectDirectory: dir, operatorUid: process.getuid(), expectedRpcGid: process.getgid() },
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

test('terminal branch: null deployed proof fails closed; manual-promote candidate routes above mismatch', async () => {
  // Deployed truth unknown: running alone proves nothing.
  const noDeployed = fakeSc({ runningCommit: 'prev123', state: 'failed', deployedCommit: null });
  await assert.rejects(bootstrapPromoted(noDeployed.sc, { acknowledge: true }), /!= deployed null/);
  assert.ok(!noDeployed.calls.some((c) => c[0] === 'issue'));
  // Still-gated manual promotion over a terminal operation:
  // candidateCommit = checkout HEAD = running, differing from the
  // failed candidate; branch must run before candidate mismatch.
  const manual = fakeSc({ runningCommit: 'head999', state: 'recovery', deployedCommit: 'prev123' });
  const res = await bootstrapPromoted(manual.sc,
    { acknowledge: true, reattestOnly: true, candidateCommit: 'head999' });
  assert.equal(res.manualPromoted, true);
  assert.equal(res.operationState, 'recovery');
  assert.equal(res.runningCommit, 'head999');
  const ack = manual.calls.find((c) => c[0] === 'journal' && c[1] === 'operator-acknowledge')[2];
  assert.equal(ack.action, 'bootstrap-promoted');
  assert.equal(ack.runningCommit, 'head999');
  // A candidateCommit that is neither the operation candidate nor
  // the running manual-promotion commit still refuses.
  const wrong = fakeSc({ runningCommit: 'prev123', state: 'failed', deployedCommit: 'prev123' });
  await assert.rejects(
    bootstrapPromoted(wrong.sc, { acknowledge: true, reattestOnly: true, candidateCommit: 'wrong999' }),
    /candidate mismatch/);
  assert.ok(!wrong.calls.some((c) => c[0] === 'issue'));
});

test('latest-op binding: explicit superseded operation refused; reattestOnly routes latest terminal', async () => {
  const latestFailed = {
    operation: { operationId: 'op2', state: 'failed', candidateCommit: 'cand222' },
    deployment: { commit: 'prev123', schemaVersion: 30, instanceId: 'instance-uuid',
      gate: { decision: 'gated-inconsistent', gated: true, gatePresent: false, reasons: [] } },
  };
  // Explicit older operation, promoted branch: refused.
  const old = fakeSc({ runningCommit: 'cand123', state: 'promoted' });
  const origStatus = old.sc.engine.status;
  old.sc.engine.status = async (id, hint) => (id === null ? latestFailed : origStatus(id, hint));
  await assert.rejects(
    bootstrapPromoted(old.sc, { acknowledge: true, operationId: 'op1', reattestOnly: true }),
    /not the latest operation op2/);
  assert.ok(!old.calls.some((c) => c[0] === 'issue'));
  // reattestOnly without operationId routes the latest terminal
  // (failed op2), not the attested promoted op1.
  const routed = fakeSc({ runningCommit: 'prev123', state: 'failed', deployedCommit: 'prev123' });
  routed.sc.gate.readAttestation = () => ({ attestationSeq: 4, gateState: 'absent', operationId: 'op1' });
  routed.sc.engine.status = async (id, hint) => (id === 'op2'
    ? { ...latestFailed, deployment: { ...latestFailed.deployment,
        gate: { decision: 'normal', gated: false, gatePresent: false, reasons: [] } } }
    : latestFailed);
  routed.sc.orchestrator.dbEvidence = async (operationId) => ({
    operationId, operationState: 'failed', operationTerminal: true,
    schemaVersion: 30, instanceId: 'instance-uuid', source: 'signed-status',
    observedAt: '2026-12-07T00:00:00Z',
  });
  const res = await bootstrapPromoted(routed.sc, { acknowledge: true, reattestOnly: true });
  assert.equal(res.operationId, 'op2');
  assert.equal(res.operationState, 'failed');
  assert.equal(res.reattestedTerminalDeployed, true);
});

test('bootstrap gate-absent attState set: ambiguous without clear proof, proven clear proceeds; in-flight guard', async () => {
  const amb = fakeSc({ runningCommit: 'cand123', state: 'promoted' });
  amb.sc.gate.readAttestation = () => ({ attestationSeq: 5, gateState: 'set',
    operationId: 'op1', operationState: 'promoted', operationTerminal: true });
  const recoveries = [];
  amb.sc.gate.enterRecovery = async (opId, reason) => recoveries.push([opId, reason]);
  await assert.rejects(bootstrapPromoted(amb.sc, { acknowledge: true }), /ambiguous gate loss/);
  assert.equal(recoveries.length, 1);
  assert.equal(amb.sc.needsOperator, true);
  assert.ok(!amb.calls.some((c) => c[0] === 'issue'));

  const proven = fakeSc({ runningCommit: 'cand123', state: 'promoted',
    journalRecords: [
      { kind: 'intent', action: 'gate-clear', operationId: 'op1', attestationSeqA: 5, seq: 10 },
      { kind: 'outcome', action: 'gate-cleared', intentSeq: 10, seq: 11 },
    ] });
  proven.sc.gate.readAttestation = () => ({ attestationSeq: 5, gateState: 'set',
    operationId: 'op1', operationState: 'promoted', operationTerminal: true });
  const res = await bootstrapPromoted(proven.sc, { acknowledge: true, operationId: 'op1' });
  assert.equal(res.promoted, true);

  const inflight = fakeSc({ runningCommit: 'prev123', state: 'failed', deployedCommit: 'prev123' });
  inflight.sc.orchestrator.runningOperationId = 'opRunning';
  await assert.rejects(bootstrapPromoted(inflight.sc, { acknowledge: true }), /still running/);
  assert.ok(!inflight.calls.some((c) => c[0] === 'issue'));
});

test('reconcileTerminalGate: gateState absent allowed after proofs; null proof and superseded op fail closed', async () => {
  const { reconcileTerminalGate } = await import('../sidecar.mjs');
  const mk = ({ attGateState = 'absent', runningCommit = 'prev123', deployedCommit = 'prev123' } = {}) => {
    const calls = [];
    return { calls, sc: {
      journalError: null, needsOperator: true, cfg: {},
      journal: { records: [
        { kind: 'terminal', operationId: 'op1', outcome: 'rolled_back', reason: 'health' },
      ], append: (k, r) => calls.push(['journal', k, r]), observation: () => {} },
      gate: { gatePresent: () => true,
        readAttestation: () => ({ attestationSeq: 9, gateState: attGateState, operationId: 'op0' }),
        operatorReconcileClear: async (a) => { calls.push(['clear', a]); return { attestationB: { attestationSeq: 12 } }; } },
      engine: { status: async () => ({
        operation: { operationId: 'op1', state: 'rolled_back', candidateCommit: 'cand123' },
        deployment: { commit: runningCommit },
      }) },
      orchestrator: { runningOperationId: null, latestDeployedCommit: () => deployedCommit,
        dbEvidence: async () => ({}) },
    } };
  };
  // Attestation lags (op0) and gateState absent: latest-op proofs
  // still clear, attested state journaled.
  const ok = mk();
  const res = await reconcileTerminalGate(ok.sc, { acknowledge: true });
  assert.equal(res.cleared, true);
  assert.equal(res.operationId, 'op1');
  const ack = ok.calls.find((c) => c[0] === 'journal')[2];
  assert.equal(ack.attestedGateState, 'absent');
  assert.equal(ack.attestedOperationId, 'op0');
  // Null deployed / null running proof fails closed, no clear.
  for (const opts of [{ deployedCommit: null }, { runningCommit: null }]) {
    const bad = mk(opts);
    await assert.rejects(reconcileTerminalGate(bad.sc, { acknowledge: true }),
      /refusing to clear the gate/);
    assert.ok(!bad.calls.some((c) => c[0] === 'clear'));
  }
  // Explicit superseded operation refused.
  const sup = mk({ attGateState: 'set' });
  await assert.rejects(
    reconcileTerminalGate(sup.sc, { acknowledge: true, operationId: 'op0' }),
    /not the latest operation op1/);
});

function fakeStartupSc({ action, att, ev, runningCommit = 'prev123', deployedCommit = 'prev123',
    candidateCommit = 'cand123', helperError = null, journalRecords = [],
    freshEv = null } = {}) {
  const calls = [];
  const sc = {
    journalError: null, needsOperator: false, reconciled: false, reconcileReport: null,
    helperError,
    cfg: { journalWarnBytes: Number.MAX_SAFE_INTEGER, helperImageId: 'img' },
    adoption: { deployedCommit, baselineUnverified: false },
    identity: { deploymentId: 'dep1', adoptionRecordHash: 'hash1', controlVolumeId: 'vol1' },
    marker: { deploymentId: 'dep1', adoptionRecordHash: 'hash1', controlVolumeId: 'vol1',
      publicKeyFingerprint: 'fp1' },
    keys: { fingerprint: 'fp1' },
    journal: { records: journalRecords, byteSize: 0, seq: 1,
      stats: () => ({ records: 1 }), danglingIntents: () => [],
      find: () => [], head: () => ({ seq: 1, headHash: 'h' }), last: () => null,
      observation: (a, d) => calls.push(['observation', a, d]),
      append: (k, r) => calls.push(['journal', k, r]) },
    gate: { gatePresent: () => action === 'consistent-gated',
      readAttestation: () => att,
      reconcileGate: async () => ({ action, attestation: att,
        requiresOperator: action === 'recovery' }),
      issue: (a) => { calls.push(['issue', a]); return { attestationSeq: 7, ...a }; },
      enterRecovery: async () => { calls.push(['enterRecovery']); } },
    engine: { status: async () => ({
      operation: { operationId: ev.operationId, state: ev.operationState, candidateCommit },
      deployment: { commit: runningCommit },
    }), recordOutcome: async (...a) => calls.push(['recordOutcome', ...a]) },
    orchestrator: { runningOperationId: null, needsOperator: false,
      latestDeployedCommit: () => deployedCommit,
      dbEvidence: async (opId) => (opId && freshEv ? freshEv : ev) },
    retention: { verifyRetained: async () => [] },
  };
  return { sc, calls };
}

test('startup reconcile: latest-op lag heal, unproven lag and consistent-gated terminal need operator', async () => {
  const { reconcileOnStartup } = await import('../sidecar.mjs');
  const att = { attestationSeq: 3, gateState: 'absent', operationId: 'opOld',
    operationState: 'promoted', operationTerminal: true, journalSeq: 1 };
  const ev = { operationId: 'opNew', operationState: 'failed', operationTerminal: true,
    schemaVersion: 30, instanceId: 'instance-uuid', source: 'signed-status',
    observedAt: '2026-12-07T00:00:00Z' };
  const healed = fakeStartupSc({ action: 'consistent-ungated', att, ev });
  const report = await reconcileOnStartup(healed.sc);
  assert.equal(report.needsOperator, false);
  assert.equal(healed.sc.needsOperator, false);
  const issue = healed.calls.find((c) => c[0] === 'issue')[1];
  assert.equal(issue.operationId, 'opNew');
  assert.equal(issue.operationState, 'failed');
  assert.ok(report.steps.some((x) => x.step === 'attestation-lag-heal' && x.ok));

  const unproven = fakeStartupSc({ action: 'consistent-ungated', att, ev, runningCommit: 'other999' });
  const report2 = await reconcileOnStartup(unproven.sc);
  assert.equal(report2.needsOperator, true);
  assert.ok(!unproven.calls.some((c) => c[0] === 'issue'));

  const gated = fakeStartupSc({ action: 'consistent-gated',
    att: { ...att, gateState: 'set', operationId: 'opNew', operationState: 'failed' }, ev });
  const report3 = await reconcileOnStartup(gated.sc);
  assert.equal(report3.needsOperator, true);
  assert.ok(report3.steps.some((x) => x.step === 'consistent-gated-terminal'));

  // Helper failure survives reconciliation as needsOperator.
  const helper = fakeStartupSc({ action: 'consistent-ungated',
    att: { ...att, operationId: 'opNew', operationState: 'failed' }, ev,
    helperError: 'bundled helper tar absent' });
  const report4 = await reconcileOnStartup(helper.sc);
  assert.equal(report4.needsOperator, true);
  assert.equal(report4.helperError, 'bundled helper tar absent');
});

test('ensureHelperImage: tar absent with expected mismatch fails closed, status surfaces helperError', async () => {
  const { ensureHelperImage, statusReport } = await import('../sidecar.mjs');
  const fs = await import('node:fs');
  const os = await import('node:os');
  const path = await import('node:path');
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'helper-absent-'));
  try {
    const meta = path.join(dir, 'helper.json');
    const bundled = 'sha256:' + 'b'.repeat(64);
    const stale = 'sha256:' + 'a'.repeat(64);
    fs.writeFileSync(meta, JSON.stringify({ imageId: bundled }));
    const sc = {
      cfg: { helperImageId: stale, helperTar: path.join(dir, 'missing.tar'), helperMeta: meta },
      docker: { inspectImage: async (id) => ({ Id: id }) },
      journal: { records: [], stats: () => ({}), observation: () => {} },
      journalError: null, adoption: {}, reconciled: true, needsOperator: false,
      reconcileReport: null, keys: null, gate: null, approvals: null, orchestrator: null,
    };
    await assert.rejects(ensureHelperImage(sc), /refusing stale helper pin/);
    assert.equal(sc.needsOperator, true);
    assert.match(sc.helperError, /stale helper pin/);
    const status = statusReport(sc);
    assert.match(status.helperError, /stale helper pin/);
    assert.equal(status.needsOperator, true);
  } finally {
    fs.rmSync(dir, { recursive: true, force: true });
  }
});

test('statusReport: lastExecuteFailure and approval scoped to latest/max seq', async () => {
  const { statusReport } = await import('../sidecar.mjs');
  const base = {
    adoption: {}, reconciled: true, needsOperator: false, journalError: null,
    cfg: { helperImageId: 'img' }, keys: null, gate: null, approvals: null,
    orchestrator: { runningOperationId: null, lastResult: null, latestDeployedCommit: () => 'prev123' },
  };
  const future = new Date(Date.now() + 600_000).toISOString();
  const past = new Date(Date.now() - 600_000).toISOString();
  // Later promotion (higher seq, earlier in array) supersedes failure.
  let r = statusReport({ ...base, journal: { stats: () => ({}), records: [
    { kind: 'terminal', operationId: 'op2', outcome: 'promoted', seq: 5 },
    { kind: 'observation', action: 'execute-failure', operationId: 'op1', error: 'old', seq: 3 },
    { kind: 'approval', approvalId: 'a1', operationId: 'op1', candidateCommit: 'c1', approver: 'admin', issuedAt: past, expiresAt: future, seq: 2 },
    { kind: 'approval-consumed', approvalId: 'a1', operationId: 'op1', seq: 4 },
  ] } });
  assert.equal(r.lastExecuteFailure, null);
  assert.equal(r.approval, null);
  // Failure detail after its terminal record wins; live approval shows.
  r = statusReport({ ...base, journal: { stats: () => ({}), records: [
    { kind: 'terminal', operationId: 'op1', outcome: 'failed', reason: 'bare', seq: 3 },
    { kind: 'observation', action: 'execute-failure', operationId: 'op1', phase: 'build', error: 'detail', seq: 4 },
    { kind: 'approval', approvalId: 'a2', operationId: 'op3', candidateCommit: 'c3', approver: 'admin', issuedAt: past, expiresAt: future, seq: 5 },
  ] } });
  assert.equal(r.lastExecuteFailure.error, 'detail');
  assert.equal(r.approval.operationId, 'op3');
  // Expired approval is not current state.
  r = statusReport({ ...base, journal: { stats: () => ({}), records: [
    { kind: 'approval', approvalId: 'a3', operationId: 'op4', candidateCommit: 'c4', approver: 'admin', issuedAt: past, expiresAt: past, seq: 1 },
  ] } });
  assert.equal(r.approval, null);
});

test('adopt gated recovery: manual-promote decision is head != running; login polls after restart', async () => {
  const { gatedRecoveryDecision, loginWithRestartPoll } = await import('../../adopt/lib.mjs');
  const head = 'a'.repeat(40);
  const running = 'b'.repeat(40);
  const gated = 'MAINTENANCE_MODE: gated for a self-update';
  // Terminal reconcile: candidate differs, running is deployed prev.
  assert.equal(gatedRecoveryDecision({ loginError: gated, headCommit: head,
    runningCommit: running, promotedCandidate: 'c'.repeat(40) }).action, 'manual-promote');
  // Head is the running commit: nothing newer, even though the
  // failed candidate differs.
  const no = gatedRecoveryDecision({ loginError: gated, headCommit: head,
    runningCommit: head, promotedCandidate: 'c'.repeat(40) });
  assert.equal(no.action, 'error');
  assert.match(no.reason, /HEAD is the running commit/);

  let attempts = 0;
  const login = await loginWithRestartPoll(async () => {
    attempts++;
    if (attempts === 1) throw new Error('fetch failed');
    if (attempts === 2) throw new Error(gated);
    return { sessionId: 's1' };
  }, { timeoutMs: 10_000, intervalMs: 1, restartExpected: true, sleep: async () => {} });
  assert.equal(login.sessionId, 's1');
  assert.equal(attempts, 3);
  // Credential failures are never polled.
  let credAttempts = 0;
  await assert.rejects(loginWithRestartPoll(async () => {
    credAttempts++;
    throw new Error('invalid credentials');
  }, { timeoutMs: 10_000, intervalMs: 1, restartExpected: true, sleep: async () => {} }),
  /invalid credentials/);
  assert.equal(credAttempts, 1);
  // Gated without an expected restart surfaces immediately.
  let gatedAttempts = 0;
  await assert.rejects(loginWithRestartPoll(async () => {
    gatedAttempts++;
    throw new Error(gated);
  }, { timeoutMs: 10_000, intervalMs: 1, sleep: async () => {} }), /MAINTENANCE_MODE/);
  assert.equal(gatedAttempts, 1);
});

test('operator recovery is idempotent: second run re-attests, never re-records outcome', async () => {
  const { sc, calls } = fakeSc({ runningCommit: 'prev123', state: 'failed', deployedCommit: 'prev123',
    journalRecords: [{ kind: 'terminal', operationId: 'op1', outcome: 'failed', reason: 'x' }] });
  const first = await bootstrapPromoted(sc, { acknowledge: true });
  const second = await bootstrapPromoted(sc, { acknowledge: true });
  assert.equal(first.cleared, true);
  assert.equal(second.cleared, true);
  assert.equal(second.reattestedTerminalDeployed, true);
  assert.equal(second.engineGate.gated, false);
  assert.ok(!calls.some((c) => c[0] === 'recordOutcome'));
});

test('startup crash-stage: building crash failed closed, gated migrating needs operator, fresh verifying normal', async () => {
  const { reconcileOnStartup } = await import('../sidecar.mjs');
  const att = { attestationSeq: 3, gateState: 'absent', operationId: 'opOld',
    operationState: 'promoted', operationTerminal: true, journalSeq: 1 };
  const baseEv = { operationId: 'opNew', schemaVersion: 30,
    instanceId: 'instance-uuid', source: 'signed-status',
    observedAt: '2026-12-07T00:00:00Z' };

  // Crash during building (pre-gate, run accepted, deployed still
  // running): recorded failed + fresh attestation, no operator.
  const building = fakeStartupSc({ action: 'consistent-ungated', att,
    ev: { ...baseEv, operationState: 'building', operationTerminal: false },
    freshEv: { ...baseEv, operationState: 'failed', operationTerminal: true },
    journalRecords: [{ kind: 'run-accepted', operationId: 'opNew' }] });
  const r1 = await reconcileOnStartup(building.sc);
  assert.equal(r1.needsOperator, false, JSON.stringify(r1.steps));
  assert.ok(building.calls.some((c) => c[0] === 'recordOutcome' && c[2] === 'failed'));
  assert.ok(building.calls.some((c) => c[0] === 'issue' && c[1].operationState === 'failed'));
  assert.ok(r1.steps.some((x) => x.step === 'crash-stage-recovery' && x.ok));

  // Same crash but running != deployed: proof fails, operator.
  const unproven = fakeStartupSc({ action: 'consistent-ungated', att,
    ev: { ...baseEv, operationState: 'building', operationTerminal: false },
    runningCommit: 'other999',
    journalRecords: [{ kind: 'run-accepted', operationId: 'opNew' }] });
  const r2 = await reconcileOnStartup(unproven.sc);
  assert.equal(r2.needsOperator, true);
  assert.ok(!unproven.calls.some((c) => c[0] === 'recordOutcome'));

  // Crash during migrating (gate consistent-gated): stays gated,
  // operator flagged with stage recovery, never auto-advanced.
  const migrating = fakeStartupSc({ action: 'consistent-gated',
    att: { ...att, gateState: 'set', operationId: 'opNew', operationState: 'migrating',
      operationTerminal: false },
    ev: { ...baseEv, operationState: 'migrating', operationTerminal: false },
    journalRecords: [{ kind: 'run-accepted', operationId: 'opNew' }] });
  const r3 = await reconcileOnStartup(migrating.sc);
  assert.equal(r3.needsOperator, true);
  const crashStep = r3.steps.find((x) => x.step === 'crash-stage-recovery');
  assert.equal(crashStep.operationState, 'migrating');
  assert.match(crashStep.recovery.action, /resume-health-gate/);

  // Fresh verifying (GUI check, never accepted): normal, no operator.
  const fresh = fakeStartupSc({ action: 'consistent-ungated', att,
    ev: { ...baseEv, operationState: 'verifying', operationTerminal: false } });
  const r4 = await reconcileOnStartup(fresh.sc);
  assert.equal(r4.needsOperator, false, JSON.stringify(r4.steps));
  assert.ok(r4.steps.some((x) => x.step === 'crash-stage-check' && x.ok));

  // Same verifying row bound to a stuck self-swap rollback (live
  // #80): NOT a fresh prepared check — needs operator, never the
  // "never accepted; normal" note.
  const fs = await import('node:fs');
  const os = await import('node:os');
  const path = await import('node:path');
  const { writeSelfSwapState } = await import('../lib/selfswap.mjs');
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'crash-swap-'));
  writeSelfSwapState(dir, { operationId: 'opNew', phase: 'rollback',
    needsOperator: false, error: 'retag previous 404', logTail: [] });
  const stuck = fakeStartupSc({ action: 'consistent-ungated', att,
    ev: { ...baseEv, operationState: 'verifying', operationTerminal: false } });
  stuck.sc.cfg.journalDir = dir;
  const r5 = await reconcileOnStartup(stuck.sc);
  assert.equal(r5.needsOperator, true, JSON.stringify(r5.steps));
  assert.ok(!r5.steps.some((x) => x.note?.includes('never accepted')),
    JSON.stringify(r5.steps));
});

test('reconcileTerminalGate terminalizes execute-failed maintenance op on full proof; refusals fail closed', async () => {
  const { reconcileTerminalGate } = await import('../sidecar.mjs');
  const fs = await import('node:fs');
  const os = await import('node:os');
  const path = await import('node:path');
  const prev = '7b384d29e2e6662ec8e3550405170cedd5472701';
  const cand = '48ef24f7046089adb17dfc203608d3a9496ae51a';
  const prevImg = 'sha256:' + 'a'.repeat(64);
  const candImg = 'sha256:' + 'b'.repeat(64);
  const mk = ({ envImage = `molecule-web:${prev.slice(0, 12)}`, maintenance = '0',
      runningCommit = prev, containerImage = prevImg, healthPassed = true,
      healthCommit = prev, withFailure = true, candidateRunning = false } = {}) => {
    const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'termize-'));
    fs.writeFileSync(path.join(dir, '.env'),
      `MOLECULE_IMAGE=${envImage}\nMOLECULE_START_MAINTENANCE=${maintenance}\n`);
    const calls = [];
    let opState = 'maintenance';
    const records = withFailure ? [
      { kind: 'observation', action: 'execute-failure', operationId: 'op1', seq: 695,
        phase: 'candidate-start', error: 'cannot chown .env temp (EPERM)' },
      { kind: 'observation', action: 'gate-clear-failed', operationId: 'op1', seq: 701,
        error: 'cannot chown .env temp (EPERM)' },
    ] : [];
    const sc = {
      journalError: null, needsOperator: true,
      cfg: { projectDirectory: dir, projectName: 'molecule', service: 'molecule-web',
        dataVolumeName: 'molecule_molecule-data',
        operatorUid: process.getuid(), expectedRpcGid: process.getgid() },
      journal: { records,
        append: (kind, rec) => { calls.push(['journal', kind, rec]); records.push({ kind, ...rec }); },
        intent: (a, rec) => ({ seq: 1, action: a, ...rec }),
        outcome: (a, rec) => calls.push(['outcome', a, rec]),
        observation: (a, rec) => calls.push(['obs', a, rec]) },
      gate: { gatePresent: () => true,
        readGateFile: () => ({ operationId: 'op1', cause: 'maintenance' }),
        // Live e0168488 shape: gate-set attestation is the composite
        // maintenance/preflight pair (phase attested before
        // beginMaintenance transitioned the DB row).
        readAttestation: () => ({ attestationSeq: 33, gateState: 'set', operationId: 'op1',
          operationState: 'maintenance', operationTerminal: false,
          dbOperationEvidence: { operationId: 'op1', operationState: 'preflight',
            operationTerminal: false } }),
        operatorReconcileClear: async (a) => {
          calls.push(['clear', a]);
          const ev = await a.dbEvidenceProvider();
          assert.equal(ev.operationState, 'failed');
          assert.equal(ev.operationTerminal, true);
          return { attestationB: { attestationSeq: 35 } };
        } },
      engine: {
        status: async () => ({
          operation: { operationId: 'op1', state: opState, candidateCommit: cand },
          deployment: { commit: runningCommit,
            gate: { decision: opState === 'failed' ? 'normal' : 'gated',
              gated: opState !== 'failed', gatePresent: opState !== 'failed', reasons: [] } },
        }),
        recordOutcome: async (id, outcome, expected, reason) => {
          calls.push(['recordOutcome', id, outcome, expected, reason]);
          assert.equal(expected, 'maintenance');
          opState = outcome;
        },
      },
      docker: {
        imageIdOf: async (ref) => ref === `molecule-web:${cand.slice(0, 12)}` ? candImg
          : ref === `molecule-web:${prev.slice(0, 12)}` ? prevImg : null,
        findAppContainer: async () => ({ Id: 'app1', Image: containerImage,
          State: { Running: true, StartedAt: '2026-12-07T20:53:00Z' },
          Config: { Labels: { 'org.opencontainers.image.revision':
            containerImage === candImg ? cand : prev } } }),
        assertSoleDataWriter: async (vol, allowed) => {
          assert.equal(allowed, 'app1'); return ['app1'];
        },
        listContainers: async () => candidateRunning
          ? [{ Id: 'app1', ImageID: containerImage },
             { Id: 'cand1', ImageID: candImg, Labels: {} }]
          : [{ Id: 'app1', ImageID: containerImage }],
      },
      orchestrator: { runningOperationId: null, needsOperator: true, opState: null,
        latestDeployedCommit: () => prev,
        latestDeployedImageId: () => prevImg,
        pollHealth: async (opId, commit, deadline, expected) => {
          calls.push(['pollHealth', opId, commit, expected]);
          assert.equal(commit, prev);
          assert.equal(expected.containerId, 'app1');
          return healthPassed
            ? { passed: true, report: { passed: true, commit: healthCommit } }
            : { passed: false, reason: 'health commit mismatch', report: { commit: healthCommit } };
        },
        dbEvidence: async (operationId) => ({ operationId, operationState: opState,
          operationTerminal: opState === 'failed' }) },
      compose: { upService: async () => calls.push(['up']) },
    };
    return { sc, calls, dir };
  };

  const ok = mk();
  const res = await reconcileTerminalGate(ok.sc, { acknowledge: true });
  assert.equal(res.cleared, true);
  assert.equal(res.operationState, 'failed');
  assert.equal(res.terminalizedExecuteFailure, true);
  assert.match(res.reason, /EPERM/);
  assert.equal(res.attestationSeq, 35);
  assert.equal(res.engineGate.gated, false);
  assert.equal(ok.sc.needsOperator, false);
  assert.equal(ok.sc.orchestrator.needsOperator, false);
  assert.ok(ok.calls.some((c) => c[0] === 'recordOutcome' && c[2] === 'failed'));
  const term = ok.calls.find((c) => c[0] === 'journal' && c[1] === 'terminal')[2];
  assert.equal(term.via, 'operator-terminalize-execute-failure');
  assert.equal(term.executeFailureSeq, 695);
  assert.equal(term.gateClearFailedSeq, 701);
  const ack = ok.calls.find((c) => c[0] === 'journal' && c[1] === 'operator-acknowledge')[2];
  assert.equal(ack.terminalizedExecuteFailure, true);
  assert.ok(ok.calls.some((c) => c[0] === 'clear' && c[1].operationState === 'failed'));
  assert.ok(ok.calls.some((c) => c[0] === 'up'));
  fs.rmSync(ok.dir, { recursive: true, force: true });

  // Every proof failure refuses before recording/clearing.
  const refusals = [
    [{ withFailure: false }, /no journal execute-failure record and no run-accepted/],
    [{ candidateRunning: true }, /candidate container cand1 is still running/],
    [{ containerImage: candImg, runningCommit: cand }, /refusing to finalize.*run-accepted/],
    [{ envImage: `molecule-web:${cand.slice(0, 12)}` }, /points at the candidate/],
    [{ maintenance: '1' }, /MOLECULE_START_MAINTENANCE=1/],
    [{ healthPassed: false }, /previous release health failed/],
    [{ healthCommit: cand }, /health commit .* != deployed/],
  ];
  for (const [opts, pattern] of refusals) {
    const bad = mk(opts);
    await assert.rejects(reconcileTerminalGate(bad.sc, { acknowledge: true }), pattern);
    assert.ok(!bad.calls.some((c) => c[0] === 'recordOutcome' || c[0] === 'clear'),
      JSON.stringify(opts));
    assert.equal(bad.sc.needsOperator, true);
    fs.rmSync(bad.dir, { recursive: true, force: true });
  }
});

test('reconcileTerminalGate finalizes candidate-started rollback healthy (no host port)', async () => {
  const { reconcileTerminalGate } = await import('../sidecar.mjs');
  const fs = await import('node:fs'); const os = await import('node:os'); const path = await import('node:path');
  const prev = 'b4138db05674ca687853ddb6edea0612648604b1';
  const cand = 'b4d5d80a954ec7f917eba21ed02c2c0b7e6f3f61';
  const prevImg = 'sha256:' + 'a'.repeat(64); const candImg = 'sha256:' + 'b'.repeat(64);
  const mk = ({ schema = 51, withBackup = true } = {}) => {
    const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'rollback-finalize-'));
    fs.writeFileSync(path.join(dir, '.env'),
      `MOLECULE_IMAGE=molecule-web:${prev.slice(0, 12)}\nMOLECULE_START_MAINTENANCE=1\n`);
    const calls = []; let opState = 'rolling_back';
    const records = [
      { kind: 'intent', action: 'compose-up-candidate', operationId: 'op1', seq: 10 },
      ...(withBackup ? [{ kind: 'backup-verified', operationId: 'op1', seq: 9, schemaVersion: 51 }] : []),
      { kind: 'observation', action: 'rollback-start', operationId: 'op1', seq: 11,
        reason: 'candidate container x publishes no host port; port ownership unproven, refusing health' },
      { kind: 'observation', action: 'execute-failure', operationId: 'op1', seq: 12,
        phase: 'candidate-start', error: 'previous container y publishes no host port' },
    ];
    const sc = { journalError: null, needsOperator: true,
      cfg: { projectDirectory: dir, projectName: 'molecule', service: 'molecule-web',
        dataVolumeName: 'molecule_molecule-data', operatorUid: process.getuid(), expectedRpcGid: process.getgid() },
      journal: { records, append: (kind, rec) => { calls.push(['journal', kind, rec]); records.push({ kind, ...rec }); },
        intent: (a, rec) => ({ seq: 1, action: a, ...rec }), outcome: (a, rec) => calls.push(['outcome', a, rec]),
        observation: (a, rec) => calls.push(['obs', a, rec]) },
      gate: { gatePresent: () => true, readGateFile: () => ({ operationId: 'op1', cause: 'maintenance' }),
        readAttestation: () => ({ attestationSeq: 33, gateState: 'set', operationId: 'op1',
          operationState: 'maintenance', operationTerminal: false,
          dbOperationEvidence: { operationId: 'op1', operationState: 'verifying', operationTerminal: false } }),
        operatorReconcileClear: async (a) => { calls.push(['clear', a]);
          assert.equal(a.operationState, 'rolled_back');
          const ev = await a.dbEvidenceProvider(); assert.equal(ev.operationTerminal, true);
          return { attestationB: { attestationSeq: 35 } }; } },
      engine: { status: async () => ({ operation: { operationId: 'op1', state: opState, candidateCommit: cand },
          deployment: { commit: prev, gate: { decision: opState === 'rolled_back' ? 'normal' : 'gated',
            gated: opState !== 'rolled_back', gatePresent: opState !== 'rolled_back', reasons: [] } } }),
        recordOutcome: async (id, outcome, expected) => { calls.push(['recordOutcome', id, outcome, expected]);
          assert.equal(expected, 'rolling_back'); opState = outcome; } },
      docker: { imageIdOf: async (ref) => ref.includes(cand.slice(0, 12)) ? candImg : prevImg,
        findAppContainer: async () => ({ Id: 'app1', Image: prevImg, State: { Running: true },
          Config: { Labels: { 'org.opencontainers.image.revision': prev } } }),
        assertSoleDataWriter: async () => ['app1'],
        listContainers: async () => [{ Id: 'app1', ImageID: prevImg }] },
      orchestrator: { runningOperationId: null, needsOperator: true, opState: null,
        latestDeployedCommit: () => prev, latestDeployedImageId: () => prevImg,
        pollHealth: async () => ({ passed: true, report: { passed: true, commit: prev, schemaVersion: schema } }),
        dbEvidence: async (operationId) => ({ operationId, operationState: opState,
          operationTerminal: opState === 'rolled_back' }) },
      compose: { upService: async () => calls.push(['up']) } };
    return { sc, calls, dir };
  };
  const ok = mk(); const res = await reconcileTerminalGate(ok.sc, { acknowledge: true });
  assert.equal(res.cleared, true); assert.equal(res.operationState, 'rolled_back');
  assert.equal(res.engineGate.gated, false); assert.equal(ok.sc.needsOperator, false);
  assert.ok(ok.calls.some((c) => c[0] === 'recordOutcome' && c[2] === 'rolled_back'));
  const term = ok.calls.find((c) => c[0] === 'journal' && c[1] === 'terminal')[2];
  assert.equal(term.via, 'operator-finalize-rollback-healthy');
  fs.rmSync(ok.dir, { recursive: true, force: true });
  for (const opts of [{ schema: 52 }, { withBackup: false }]) {
    const bad = mk(opts);
    await assert.rejects(reconcileTerminalGate(bad.sc, { acknowledge: true }), /schema|backup-verified/);
    assert.ok(!bad.calls.some((c) => c[0] === 'recordOutcome' || c[0] === 'clear'));
    fs.rmSync(bad.dir, { recursive: true, force: true });
  }
});
