// DeepSeek E2E audit (#35, HEAD 9e3874f) fixes: crash-interrupted
// terminalize (C1), healthy-candidate finalize (C2/C3), env probe
// rename semantics + pre-gate re-probe (A1/A2), candidate contract
// preflight (A8), /repo preflight + truthful groupWritable,
// needsOperator cause/retry/auto-clear, GUI operator recovery proxy.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { reconcileTerminalGate, statusReport } from '../sidecar.mjs';
import { probeEnvWrite } from '../lib/envfile.mjs';
import {
  UpdateOrchestrator, candidateContractVerdict, renderedServiceCapAdd,
} from '../lib/orchestrator.mjs';

const repo = path.join(path.dirname(fileURLToPath(import.meta.url)), '..', '..', '..');
const PREV = '7b384d29e2e6662ec8e3550405170cedd5472701';
const CAND = '48ef24f7046089adb17dfc203608d3a9496ae51a';
const PREV_IMG = 'sha256:' + 'a'.repeat(64);
const CAND_IMG = 'sha256:' + 'b'.repeat(64);
const tag = (c) => `molecule-web:${c.slice(0, 12)}`;

// Gate-present non-terminal operation fake, parametrized for the
// terminalize (deployed running) and finalize (candidate running)
// proof sets.
function mk({
  records = [], runningCommit = PREV, containerImage = PREV_IMG,
  envImage = tag(PREV), maintenance = '0', healthPassed = true,
  healthCommit = null, opState0 = 'maintenance', engineGateFailures = 0,
  resumeTail = null,
  // Live gate-set attestation shape: issued inside setGate with
  // operationState 'maintenance' (gate phase) while evidence was
  // captured before beginMaintenance, still 'preflight'.
  attOperationState = 'maintenance', attEvidenceState = 'preflight',
  attEvidenceOperationId = 'op1', attOperationTerminal = false,
} = {}) {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'deepseek-e2e-'));
  fs.writeFileSync(path.join(dir, '.env'),
    `MOLECULE_IMAGE=${envImage}\nMOLECULE_START_MAINTENANCE=${maintenance}\n`);
  const calls = [];
  let opState = opState0;
  let gateFailuresLeft = engineGateFailures;
  const sc = {
    journalError: null, needsOperator: true, needsOperatorCause: 'test',
    cfg: { projectDirectory: dir, projectName: 'molecule', service: 'molecule-web',
      dataVolumeName: 'molecule_molecule-data',
      operatorUid: process.getuid(), expectedRpcGid: process.getgid(),
      engineGateRetryMs: 1 },
    journal: { records,
      append: (kind, rec) => { calls.push(['journal', kind, rec]); records.push({ kind, ...rec }); },
      intent: (a, rec) => ({ seq: 1, action: a, ...rec }),
      outcome: (a, rec) => calls.push(['outcome', a, rec]),
      observation: (a, rec) => calls.push(['obs', a, rec]) },
    gate: { gatePresent: () => true,
      readGateFile: () => ({ operationId: 'op1', cause: 'maintenance' }),
      readAttestation: () => ({ attestationSeq: 33, gateState: 'set', operationId: 'op1',
        operationState: attOperationState, operationTerminal: attOperationTerminal,
        dbOperationEvidence: { operationId: attEvidenceOperationId,
          operationState: attEvidenceState, operationTerminal: false } }),
      operatorReconcileClear: async (a) => {
        calls.push(['clear', a]);
        const ev = await a.dbEvidenceProvider();
        assert.equal(ev.operationTerminal, true);
        return { attestationB: { attestationSeq: 35 } };
      } },
    engine: {
      status: async () => {
        // After clear, simulate transient status failures.
        if (['failed', 'promoted'].includes(opState) && gateFailuresLeft > 0) {
          gateFailuresLeft--;
          throw new Error('engine status unreachable (transient)');
        }
        return {
          operation: { operationId: 'op1', state: opState, candidateCommit: CAND },
          deployment: { commit: runningCommit,
            gate: { decision: ['failed', 'promoted'].includes(opState) ? 'normal' : 'gated',
              gated: !['failed', 'promoted'].includes(opState),
              gatePresent: !['failed', 'promoted'].includes(opState), reasons: [] } },
        };
      },
      recordOutcome: async (id, outcome, expected, reason) => {
        calls.push(['recordOutcome', id, outcome, expected, reason]);
        assert.equal(expected, opState0);
        opState = outcome;
      },
    },
    docker: {
      imageIdOf: async (ref) => ref === tag(CAND) ? CAND_IMG
        : ref === tag(PREV) ? PREV_IMG : null,
      findAppContainer: async () => ({ Id: 'app1', Image: containerImage,
        State: { Running: true, StartedAt: '2026-12-07T20:53:00Z' },
        Config: { Labels: { 'org.opencontainers.image.revision':
          containerImage === CAND_IMG ? CAND : PREV } } }),
      assertSoleDataWriter: async (vol, allowed) => {
        assert.equal(allowed, 'app1'); return ['app1'];
      },
      listContainers: async () => [{ Id: 'app1', ImageID: containerImage }],
    },
    orchestrator: { runningOperationId: null, needsOperator: true, opState: null,
      sleep: async () => {},
      latestDeployedCommit: () => PREV,
      latestDeployedImageId: () => PREV_IMG,
      pollHealth: async (opId, commit, deadline, expected) => {
        calls.push(['pollHealth', opId, commit, expected]);
        assert.equal(expected.containerId, 'app1');
        const hc = healthCommit ?? commit;
        return healthPassed
          ? { passed: true, report: { passed: true, commit: hc } }
          : { passed: false, reason: 'health layers failed', report: { commit: hc } };
      },
      dbEvidence: async (operationId) => ({ operationId, operationState: opState,
        operationTerminal: ['failed', 'promoted'].includes(opState) }),
      ...(resumeTail ? { resumePromotionTail: resumeTail } : {}) },
    compose: { upService: async () => calls.push(['up']) },
  };
  return { sc, calls, dir, cleanup: () => fs.rmSync(dir, { recursive: true, force: true }) };
}

const crashRecords = () => [
  { kind: 'run-accepted', operationId: 'op1', seq: 600, candidateCommit: CAND },
  { kind: 'intent', action: 'gate-set', operationId: 'op1', seq: 640 },
  { kind: 'outcome', action: 'gate-set', operationId: 'op1', seq: 641 },
  { kind: 'intent', action: 'compose-stop', operationId: 'op1', seq: 650 },
];

test('C1: crash-interrupted gated op (no execute-failure) terminalizes on full proof', async () => {
  const ok = mk({ records: crashRecords() });
  const res = await reconcileTerminalGate(ok.sc, { acknowledge: true });
  assert.equal(res.operationState, 'failed');
  assert.equal(res.terminalizedExecuteFailure, true);
  assert.equal(res.terminalizedCrashInterrupted, true);
  assert.match(res.reason, /crash-interrupted/);
  assert.equal(ok.sc.needsOperator, false);
  const term = ok.calls.find((c) => c[0] === 'journal' && c[1] === 'terminal')[2];
  assert.equal(term.via, 'operator-terminalize-crash-interrupted');
  assert.equal(term.crashInterrupted, true);
  assert.equal(term.lastStageAction, 'compose-stop');
  ok.cleanup();

  // No execute-failure AND no crash proof: still refuses, nothing recorded.
  const bad = mk({ records: [] });
  await assert.rejects(reconcileTerminalGate(bad.sc, { acknowledge: true }),
    /no journal execute-failure record and no run-accepted \+ gate-set crash proof/);
  assert.ok(!bad.calls.some((c) => c[0] === 'recordOutcome' || c[0] === 'clear'));
  bad.cleanup();

  // Crash proof but candidate started: refuses (migration may have run).
  const started = mk({ records: [...crashRecords(),
    { kind: 'intent', action: 'compose-up-candidate', operationId: 'op1', seq: 660 }] });
  await assert.rejects(reconcileTerminalGate(started.sc, { acknowledge: true }),
    /candidate container started/);
  assert.ok(!started.calls.some((c) => c[0] === 'recordOutcome' || c[0] === 'clear'));
  started.cleanup();
});

test('C2/C3: healthy running candidate finalizes promoted + clear + tail', async () => {
  let tailCalls = 0;
  const ok = mk({
    records: [...crashRecords(),
      { kind: 'intent', action: 'compose-up-candidate', operationId: 'op1', seq: 660 },
      { kind: 'observation', action: 'promotion-record-failed', operationId: 'op1', seq: 690,
        error: 'recordOutcome promoted RPC failed' }],
    runningCommit: CAND, containerImage: CAND_IMG, envImage: tag(CAND),
    resumeTail: async (opId) => { tailCalls++; assert.equal(opId, 'op1');
      return { resumed: true, degraded: false, tailErrors: [] }; },
  });
  const res = await reconcileTerminalGate(ok.sc, { acknowledge: true });
  assert.equal(res.operationState, 'promoted');
  assert.equal(res.finalizedHealthyCandidate, true);
  assert.equal(res.terminalizedExecuteFailure, false);
  assert.equal(tailCalls, 1, 'promotion tail resumed after finalize+clear');
  assert.equal(ok.sc.needsOperator, false);
  assert.ok(ok.calls.some((c) => c[0] === 'recordOutcome' && c[2] === 'promoted'));
  const term = ok.calls.find((c) => c[0] === 'journal' && c[1] === 'terminal')[2];
  assert.equal(term.via, 'operator-finalize-healthy-candidate');
  assert.equal(term.candidateCommit, CAND);
  assert.equal(term.candidateImageId, CAND_IMG);
  assert.equal(term.deployedCommit, PREV);
  assert.equal(term.promotionRecordFailedSeq, 690);
  ok.cleanup();

  // Provisional candidate (maintenance=1) is NOT finalized.
  const prov = mk({ records: crashRecords(), runningCommit: CAND,
    containerImage: CAND_IMG, envImage: tag(CAND), maintenance: '1' });
  await assert.rejects(reconcileTerminalGate(prov.sc, { acknowledge: true }),
    /MOLECULE_START_MAINTENANCE=1.*provisional/);
  assert.ok(!prov.calls.some((c) => c[0] === 'recordOutcome' || c[0] === 'clear'));
  prov.cleanup();

  // Unhealthy candidate is NOT finalized.
  const sick = mk({ records: crashRecords(), runningCommit: CAND,
    containerImage: CAND_IMG, envImage: tag(CAND), healthPassed: false });
  await assert.rejects(reconcileTerminalGate(sick.sc, { acknowledge: true }),
    /candidate health failed/);
  assert.ok(!sick.calls.some((c) => c[0] === 'recordOutcome' || c[0] === 'clear'));
  sick.cleanup();

  // Env pointing at previous while candidate runs: refuses.
  const envPrev = mk({ records: crashRecords(), runningCommit: CAND,
    containerImage: CAND_IMG, envImage: tag(PREV) });
  await assert.rejects(reconcileTerminalGate(envPrev.sc, { acknowledge: true }),
    /MOLECULE_IMAGE=.*!= candidate image/);
  envPrev.cleanup();
});

test('composite attestation binding: maintenance/preflight terminalizes + finalizes; other mismatches refuse', async () => {
  // Live e0168488: attested maintenance/preflight, DB maintenance,
  // deployed running -> terminalize (also covered by C1 default).
  const live = mk({ records: crashRecords() });
  const r1 = await reconcileTerminalGate(live.sc, { acknowledge: true });
  assert.equal(r1.operationState, 'failed');
  live.cleanup();

  // Crash before beginMaintenance landed: DB still at the evidence
  // state 'preflight', same composite attestation -> terminalize.
  const pre = mk({ records: crashRecords(), opState0: 'preflight' });
  const r2 = await reconcileTerminalGate(pre.sc, { acknowledge: true });
  assert.equal(r2.operationState, 'failed');
  assert.ok(pre.calls.some((c) => c[0] === 'recordOutcome' && c[3] === 'preflight'));
  pre.cleanup();

  // Finalize downstream of the gate: candidate started, DB
  // 'migrating', attestation still maintenance/preflight.
  const fin = mk({ records: crashRecords(), opState0: 'migrating',
    runningCommit: CAND, containerImage: CAND_IMG, envImage: tag(CAND) });
  const r3 = await reconcileTerminalGate(fin.sc, { acknowledge: true });
  assert.equal(r3.operationState, 'promoted');
  assert.equal(r3.finalizedHealthyCandidate, true);
  fin.cleanup();

  // Exact attested == evidence == DB binding still passes.
  const exact = mk({ records: crashRecords(),
    attOperationState: 'maintenance', attEvidenceState: 'maintenance' });
  const r4 = await reconcileTerminalGate(exact.sc, { acknowledge: true });
  assert.equal(r4.operationState, 'failed');
  exact.cleanup();

  // Every other mismatch refuses before recording/clearing.
  const refusals = [
    // Swapped pair is not the gate-set composite.
    { attOperationState: 'preflight', attEvidenceState: 'maintenance' },
    // Terminal evidence state on a non-terminal row.
    { attEvidenceState: 'failed' },
    // Recovery/unknown evidence.
    { attEvidenceState: 'recovery' },
    // DB state outside the preflight -> maintenance progression.
    { opState0: 'verifying' },
    // Evidence naming another operation.
    { attEvidenceOperationId: 'opOther' },
    // Terminal flag on the attestation.
    { attOperationTerminal: true },
    // Attested phase is not maintenance and not exact.
    { attOperationState: 'migrating', attEvidenceState: 'preflight' },
  ];
  for (const opts of refusals) {
    const bad = mk({ records: crashRecords(), ...opts });
    await assert.rejects(reconcileTerminalGate(bad.sc, { acknowledge: true }),
      /attestation state .* != DB state/, JSON.stringify(opts));
    assert.ok(!bad.calls.some((c) => c[0] === 'recordOutcome' || c[0] === 'clear'),
      JSON.stringify(opts));
    assert.equal(bad.sc.needsOperator, true);
    bad.cleanup();
  }
});

test('needsOperator: transient engine-gate unknown retried, then cleared; persistent unknown keeps cause', async () => {
  const flaky = mk({ records: crashRecords(), engineGateFailures: 2 });
  const res = await reconcileTerminalGate(flaky.sc, { acknowledge: true });
  assert.equal(res.engineGate.gated, false);
  assert.equal(flaky.sc.needsOperator, false, 'retry must not strand needsOperator');
  flaky.cleanup();

  const down = mk({ records: crashRecords(), engineGateFailures: 99 });
  const res2 = await reconcileTerminalGate(down.sc, { acknowledge: true });
  assert.equal(res2.engineGate, null);
  assert.equal(down.sc.needsOperator, true);
  assert.match(down.sc.needsOperatorCause, /engine gate decision unknown/);
  down.cleanup();
});

test('statusReport exposes needsOperatorCause', () => {
  const sc = {
    journal: { records: [], stats: () => ({}) }, journalError: null,
    cfg: { helperImageId: null }, adoption: null, keys: null,
    gate: { gatePresent: () => true }, approvals: null,
    needsOperator: true, needsOperatorCause: 'nonterminal maintenance operation op1',
    orchestrator: { needsOperator: true, needsOperatorCause: 'nonterminal maintenance operation op1' },
    helperError: null, reconciled: true, reconcileReport: null,
  };
  const st = statusReport(sc);
  assert.equal(st.needsOperator, true);
  assert.match(st.needsOperatorCause, /nonterminal maintenance/);
});

test('A2: env probe exercises rename over operator-owned target', () => {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'probe-rename-'));
  const envPath = path.join(dir, '.env');
  fs.writeFileSync(envPath, 'MOLECULE_IMAGE=x\n');
  const operatorUid = process.getuid() === 0 ? 1000 : process.getuid();
  const r = probeEnvWrite(envPath, { operatorUid, gid: process.getgid() });
  assert.equal(r.renameVerified, true);
  assert.deepEqual(fs.readdirSync(dir), ['.env'], 'probe files cleaned up');
  fs.rmSync(dir, { recursive: true, force: true });
});

test('A8: candidate contract verdict (USER/entrypoint/cap_add)', () => {
  const rendered = [
    'services:', '  molecule-web:', '    image: molecule-web:abc',
    '    cap_add:', '      - SETUID', '      - SETGID', '      - CHOWN',
    '      - FOWNER', '      - KILL', '  molecule-updater:',
    '    cap_add: [SETUID, SETGID, CHOWN]', '',
  ].join('\n');
  const good = { Config: { User: '', Entrypoint: ['node', 'scripts/entrypoint.mjs'] } };
  assert.equal(candidateContractVerdict({ image: good, rendered }).ok, true);
  assert.deepEqual(renderedServiceCapAdd(rendered, 'molecule-updater'),
    ['SETUID', 'SETGID', 'CHOWN']);
  const badUser = candidateContractVerdict({
    image: { Config: { User: '10002', Entrypoint: ['node', 'scripts/entrypoint.mjs'] } },
    rendered });
  assert.equal(badUser.ok, false);
  assert.match(badUser.problems.join(' '), /Config\.User=10002/);
  const noFowner = candidateContractVerdict({ image: good,
    rendered: rendered.replace('      - FOWNER\n', '') });
  assert.equal(noFowner.ok, false);
  assert.match(noFowner.problems.join(' '), /missing FOWNER/);
  const noCaps = candidateContractVerdict({ image: good,
    rendered: 'services:\n  molecule-web:\n    image: x\n' });
  assert.equal(noCaps.ok, false);
  assert.match(noCaps.problems.join(' '), /no cap_add/);
  const badEntry = candidateContractVerdict({
    image: { Config: { User: 'root', Entrypoint: ['/bin/sh'] } }, rendered });
  assert.equal(badEntry.ok, false);
  assert.match(badEntry.problems.join(' '), /entrypoint\.mjs/);
});

test('/repo preflight: writable passes, missing repo refuses, truthful groupWritable', async () => {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'repo-probe-'));
  fs.mkdirSync(path.join(dir, '.git'));
  fs.writeFileSync(path.join(dir, '.git', 'HEAD'), 'ref: refs/heads/main\n');
  fs.chmodSync(path.join(dir, '.git'), 0o2770);
  fs.chmodSync(path.join(dir, '.git', 'HEAD'), 0o664);
  const orch = Object.create(UpdateOrchestrator.prototype);
  const observations = [];
  orch.cfg = { repoDir: dir, expectedRpcGid: process.getgid() };
  orch.journal = { observation: (a, d) => observations.push({ a, ...d }),
    intent: (a, d) => ({ seq: 1, action: a, ...d }),
    outcome: () => {} };
  const verdict = orch.probeRepoWritable('op1');
  assert.equal(verdict.gitGroupWritable, true);
  assert.ok(observations.some((o) => o.a === 'repo-write-preflight'));
  assert.deepEqual(fs.readdirSync(dir), ['.git'], 'probe cleaned up');

  orch.cfg = { repoDir: path.join(dir, 'missing'), expectedRpcGid: 10003 };
  assert.throws(() => orch.probeRepoWritable('op1'), /\/repo preflight.*refusing before gate/);

  // advanceRepoVolume: chmod fails (non-owner .git) but already
  // group-writable -> truthful true with basis, not permanent false.
  orch.cfg = { repoDir: dir, expectedRpcGid: process.getgid() };
  orch.act = async (action, opId, params, fn) => fn();
  orch.runner = async (argv) => {
    if (argv[0] === 'chmod') return { code: 1, stderr: 'Operation not permitted' };
    if (argv.includes('rev-parse')) return { code: 0, stdout: CAND + '\n' };
    return { code: 0, stdout: '' };
  };
  const adv = await orch.advanceRepoVolume('op1', CAND);
  assert.equal(adv.ok, true);
  assert.equal(adv.groupWritable, true);
  assert.equal(adv.groupWritableBasis, 'already-group-writable');

  // Dirty /repo refused pre-gate (tail checkout would fail post-promotion).
  orch.runner = async () => ({ code: 0, stdout: ' M src/main.rs\n' });
  await assert.rejects(() => orch.probeRepoClean('op1'), /checkout is dirty.*refusing before gate/);
  orch.runner = async () => ({ code: 0, stdout: '' });
  assert.deepEqual(await orch.probeRepoClean('op1'), { clean: true });
  fs.rmSync(dir, { recursive: true, force: true });
});

test('GUI operator recovery proxy wired with update:admin (web-server + renderer)', () => {
  const web = fs.readFileSync(path.join(repo, 'scripts/web-server.mjs'), 'utf8');
  assert.match(web, /app\.operatorRecover/);
  assert.match(web, /verifyUpdateAdmin\(sessionId\)/);
  assert.match(web, /\/operator\/reconcile-terminal-gate/);
  assert.match(web, /\/operator\/bootstrap-promoted/);
  assert.match(web, /acknowledge: true/);
  const settings = fs.readFileSync(
    path.join(repo, 'src/renderer/pages/Settings.tsx'), 'utf8');
  assert.match(settings, /operatorRecover/);
  assert.match(settings, /Recover deployment/);
});
