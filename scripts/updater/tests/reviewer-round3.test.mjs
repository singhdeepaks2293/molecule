// #80 reviewer round 3: fail-closed helper restart-policy arming
// (verify by inspect before start/accept, adopted + new, operator
// recovery on failure), attempts counter keyed by operation,
// bounded startup helper probe + periodic exemption re-evaluation,
// operator-env-equal-to-image-default limitation.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import {
  armHelperRestartPolicy, writeSelfSwapState, readSelfSwapState,
  recordHelperExceptionAttempt, resetHelperAttempts, helperAttemptsPath,
  configIdentity, replacementSpec, SelfSwapStarter,
} from '../lib/selfswap.mjs';
import { Journal } from '../lib/journal.mjs';
import {
  selfSwapHelperState, relaunchInterruptedSelfSwap,
  reevaluateSelfSwapHelperExemption, periodicReconcileTick,
} from '../sidecar.mjs';

const CAND = 'c'.repeat(40); const OLD = 'a'.repeat(40);
const tmp = () => fs.mkdtempSync(path.join(os.tmpdir(), 'reviewer-r3-'));
const here = path.dirname(fileURLToPath(import.meta.url));

test('armHelperRestartPolicy fail-closed: verify unless-stopped by inspect', async () => {
  // Positive: adopted helper under RestartPolicy=no is armed+verified.
  let policy = { Name: 'no' };
  const ok = { updateRestartPolicy: async (id, p) => { policy = p; },
    inspectContainer: async (id) => ({ Id: id, HostConfig: { RestartPolicy: policy } }) };
  assert.deepEqual(await armHelperRestartPolicy(ok, 'h1'),
    { armed: true, policy: 'unless-stopped' });
  // Negatives: every unproven path throws operatorRecovery.
  const negatives = [
    [{}, 'h1', /updateRestartPolicy unavailable/],
    [{ updateRestartPolicy: async () => {} }, 'h1', /inspectContainer unavailable/],
    [{ updateRestartPolicy: async () => { throw new Error('daemon 500'); },
       inspectContainer: async () => ({}) }, 'h1', /update failed: daemon 500/],
    [{ updateRestartPolicy: async () => {},
       inspectContainer: async () => { throw new Error('no such'); } }, 'h1', /inspect after update failed/],
    // Update accepted but not applied: inspect still shows 'no'.
    [{ updateRestartPolicy: async () => {},
       inspectContainer: async (id) => ({ Id: id, HostConfig: { RestartPolicy: { Name: 'no' } } }) },
     'h1', /RestartPolicy=no != unless-stopped/],
    [{ updateRestartPolicy: async () => {},
       inspectContainer: async () => ({ Id: 'other', HostConfig: { RestartPolicy: { Name: 'unless-stopped' } } }) },
     'h1', /inspect returned other != helper h1/],
    [ok, null, /helper id unknown/],
  ];
  for (const [docker, id, re] of negatives) {
    await assert.rejects(armHelperRestartPolicy(docker, id), (e) => {
      assert.match(e.message, re);
      assert.equal(e.operatorRecovery, true);
      assert.equal(e.code, 'HELPER_RESTART_POLICY_UNARMED');
      return true;
    });
  }
  // Both spawn paths arm before start with no swallow; wrapper gone.
  const selfswap = fs.readFileSync(path.join(here, '..', 'lib', 'selfswap.mjs'), 'utf8');
  const sidecar = fs.readFileSync(path.join(here, '..', 'sidecar.mjs'), 'utf8');
  assert.doesNotMatch(selfswap + sidecar, /armHelperRestartPolicy\([^)]*\)\.catch/);
  assert.doesNotMatch(sidecar, /selfSwapHelperRunning/);
  for (const src of [selfswap, sidecar]) {
    const arm = src.indexOf('await armHelperRestartPolicy(');
    const start = src.indexOf('startContainer', arm);
    assert.ok(arm > 0 && start > arm, 'arm precedes start');
  }
});

function relaunchSetup({ helperExists = true, armApplies = true } = {}) {
  const dir = tmp();
  const containers = new Map();
  const mk = (id, name, image, running, labels = {}) => ({
    Id: id, Name: `/${name}`, Image: image,
    Config: { Env: [], Labels: labels },
    HostConfig: { GroupAdd: ['992'], RestartPolicy: { Name: 'no' } },
    NetworkSettings: { Networks: { 'molecule_molecule-internal': {} } },
    State: { Running: running } });
  containers.set('new1', mk('new1', 'molecule-molecule-updater-1', 'sha256:cand', true));
  if (helperExists) {
    containers.set('helper1', mk('helper1', 'molecule-updater-selfswap-op-12345',
      'sha256:cand', false, { 'molecule.update.selfswap-helper': 'true',
        'molecule.update.selfswap-operation': 'op-12345678' }));
  }
  const started = [];
  const docker = {
    listContainers: async () => [...containers.values()].map((c) => ({
      Id: c.Id, Names: [c.Name], Image: c.Image, ImageID: c.Image,
      Labels: c.Config.Labels, State: c.State.Running ? 'running' : 'exited' })),
    inspectContainer: async (id) => structuredClone(containers.get(id)),
    inspectImage: async () => ({ Id: 'sha256:cand',
      Config: { Labels: { 'org.opencontainers.image.revision': CAND } } }),
    createContainer: async (name, spec) => {
      const c = mk('helperNew', name, spec.Image, false, spec.Labels);
      c.HostConfig.RestartPolicy = armApplies ? spec.HostConfig.RestartPolicy : { Name: 'no' }; // daemon did not apply spec
      containers.set('helperNew', c);
      return { Id: 'helperNew' };
    },
    updateRestartPolicy: async (id, p) => {
      if (armApplies) containers.get(id).HostConfig.RestartPolicy = { ...p };
    },
    startContainer: async (id) => { started.push(id); containers.get(id).State.Running = true; },
  };
  const state = { operationId: 'op-12345678', phase: 'health', needsOperator: false,
    candidateCommit: CAND, candidateImageId: 'sha256:cand', oldImageId: 'sha256:old',
    oldContainerId: 'old1', newContainerId: 'new1',
    containerName: 'molecule-molecule-updater-1',
    previousName: 'molecule-molecule-updater-1-previous-op-12345', logTail: [] };
  writeSelfSwapState(dir, state);
  const journal = new Journal(path.join(dir, 'j.jsonl')); journal.load();
  const cfg = { journalDir: dir, projectName: 'molecule', projectDirectory: dir,
    journalVolumeName: 'molecule_molecule-updater-journal' };
  const starter = new SelfSwapStarter({ cfg, journal, docker, engine: {} });
  starter.ownContainer = async () => structuredClone(containers.get('new1'));
  const sc = { cfg, journal, journalError: null, docker, selfswap: starter,
    orchestrator: { runningOperationId: null }, gate: { gatePresent: () => false },
    engine: { statusLive: async () => ({ operation: { state: 'verifying' } }) } };
  return { dir, containers, started, sc };
}

test('relaunch: arm failure (adopted + new helper) -> operator-recovery, never started', async () => {
  for (const helperExists of [true, false]) {
    const s = relaunchSetup({ helperExists, armApplies: false });
    const out = await relaunchInterruptedSelfSwap(s.sc, { via: 'periodic' });
    assert.equal(out.relaunched, false);
    assert.equal(out.operatorRecovery, true);
    assert.match(out.reason, /RestartPolicy=no != unless-stopped/);
    assert.deepEqual(s.started, [], 'helper must not start unarmed');
    const state = readSelfSwapState(s.dir);
    assert.equal(state.phase, 'operator-recovery');
    assert.equal(state.needsOperator, true);
    assert.ok(s.sc.journal.records.some((r) => r.action === 'selfswap-helper-arm-failed'));
  }
  // Positive control: arming applies -> adopted helper starts.
  const s = relaunchSetup({ helperExists: true, armApplies: true });
  const out = await relaunchInterruptedSelfSwap(s.sc, { via: 'periodic' });
  assert.equal(out.relaunched, true, out.reason);
  assert.equal(s.started.length, 1);
});

test('starter launchInner: operatorRecovery arm error settles operator-recovery', async () => {
  const dir = tmp();
  const journal = new Journal(path.join(dir, 'j.jsonl')); journal.load();
  const cfg = { journalDir: dir, projectName: 'molecule', projectDirectory: dir };
  const starter = new SelfSwapStarter({ cfg, journal, docker: {},
    engine: { statusLive: async () => ({ operation: { state: 'verifying' } }),
      recordOutcome: async () => {} } });
  const base = { operationId: 'op-12345678', phase: 'helper-started',
    needsOperator: false, logTail: [] };
  writeSelfSwapState(dir, base);
  starter.startInner = async () => {
    throw Object.assign(new Error('helper restart policy not armed: x'),
      { operatorRecovery: true });
  };
  await starter.launchInner(base, 'op-12345678');
  const state = readSelfSwapState(dir);
  assert.equal(state.phase, 'operator-recovery');
  assert.equal(state.needsOperator, true);
});

test('attempts counter keyed by operation; reset only stale/new', () => {
  const dir = tmp();
  assert.equal(recordHelperExceptionAttempt(dir, 'opA', 'boom'), 1);
  assert.equal(recordHelperExceptionAttempt(dir, 'opA', 'boom'), 2);
  // Previous operation exhausted: next operation starts at 1.
  fs.writeFileSync(helperAttemptsPath(dir),
    JSON.stringify({ operationId: 'opA', attempts: 5, error: 'x' }));
  assert.equal(recordHelperExceptionAttempt(dir, 'opB', 'boom'), 1);
  assert.equal(JSON.parse(fs.readFileSync(helperAttemptsPath(dir), 'utf8')).operationId, 'opB');
  // Legacy unkeyed counter never counts.
  fs.writeFileSync(helperAttemptsPath(dir), JSON.stringify({ attempts: 5 }));
  assert.equal(recordHelperExceptionAttempt(dir, 'opB', 'boom'), 1);
  // Reset: same-operation relaunch keeps bound, new operation clears.
  assert.equal(resetHelperAttempts(dir, 'opB'), false);
  assert.ok(fs.existsSync(helperAttemptsPath(dir)));
  assert.equal(resetHelperAttempts(dir, 'opC'), true);
  assert.ok(!fs.existsSync(helperAttemptsPath(dir)));
  // Helper entrypoint keys by state operationId.
  const src = fs.readFileSync(path.join(here, '..', 'selfswap-helper.mjs'), 'utf8');
  assert.match(src, /recordHelperExceptionAttempt\(journalDir, operationId/);
});

test('helper probe bounded retry: unknown retried, proven answer immediate', async () => {
  const state = { operationId: 'op-12345678' };
  let calls = 0;
  const flaky = { docker: { listContainers: async () => {
    calls++;
    if (calls < 3) throw new Error('daemon settling');
    return [{ Names: ['/molecule-updater-selfswap-op-12345'], State: 'running', Labels: {} }];
  } } };
  assert.equal(await selfSwapHelperState(flaky, state,
    { attempts: 3, retryMs: 0 }), 'running');
  assert.equal(calls, 3);
  calls = 0;
  const down = { docker: { listContainers: async () => { calls++; throw new Error('down'); } } };
  assert.equal(await selfSwapHelperState(down, state,
    { attempts: 3, retryMs: 0 }), 'unknown');
  assert.equal(calls, 3, 'bounded');
  calls = 0;
  const proven = { docker: { listContainers: async () => { calls++; return []; } } };
  assert.equal(await selfSwapHelperState(proven, state,
    { attempts: 3, retryMs: 0 }), 'not-running');
  assert.equal(calls, 1, 'no retry on proven answer');
});

test('periodic re-evaluate: unknown-helper exemption restored when helper proven running', async () => {
  const dir = tmp();
  writeSelfSwapState(dir, { operationId: 'op-12345678', phase: 'health',
    needsOperator: false, logTail: [] });
  const journal = new Journal(path.join(dir, 'j.jsonl')); journal.load();
  const cause = 'nonterminal verifying operation op-12345678 bound to active self-swap health but helper state unknown; operator-bootstrap-promoted required';
  const sc = { cfg: { journalDir: dir }, journal, journalError: null, helperError: null,
    needsOperator: true, needsOperatorCause: cause, needsOperatorOrigin: 'selfswap',
    orchestrator: { runningOperationId: null, needsOperator: true,
      needsOperatorCause: cause, needsOperatorOrigin: 'selfswap' },
    gate: { gatePresent: () => false },
    docker: { listContainers: async () => [{
      Id: 'helper1', Names: ['/molecule-updater-selfswap-op-12345'],
      Labels: { 'molecule.update.selfswap-operation': 'op-12345678' }, State: 'running' }] } };
  const out = await reevaluateSelfSwapHelperExemption(sc);
  assert.equal(out.cleared, true);
  assert.equal(sc.needsOperator, false);
  assert.equal(sc.orchestrator.needsOperator, false);
  // Unrelated cause is never cleared by this path.
  sc.needsOperator = true; sc.needsOperatorOrigin = 'reconcile';
  sc.needsOperatorCause = 'nonterminal verifying operation from an interrupted run';
  assert.equal((await reevaluateSelfSwapHelperExemption(sc)).cleared, false);
  assert.equal(sc.needsOperator, true);
  // Periodic tick wires it in.
  const sidecar = fs.readFileSync(path.join(here, '..', 'sidecar.mjs'), 'utf8');
  assert.match(sidecar, /out\.helperExemption = await reevaluateSelfSwapHelperExemption/);
  assert.equal(typeof periodicReconcileTick, 'function');
});

test('operator env equal to image default: documented limitation, differing preserved', () => {
  const old = { Config: { Env: ['NODE_VERSION=24', 'OPERATOR_PIN=24', 'CUSTOM=1'],
      Labels: {} }, HostConfig: {}, NetworkSettings: { Networks: {} } };
  const imageEnv = ['NODE_VERSION=24', 'OPERATOR_PIN=24'];
  // Indistinguishable from inheritance in inspect: subtracted.
  assert.deepEqual(configIdentity(old, { imageEnv }).env, ['CUSTOM=1']);
  const spec = replacementSpec(old, { candidateImageId: 'sha256:cand',
    candidateCommit: CAND, oldImageEnv: imageEnv });
  assert.ok(!spec.Env.includes('OPERATOR_PIN=24'));
  assert.ok(spec.Env.includes('CUSTOM=1'));
  // A non-default operator value survives exactly.
  const pinned = structuredClone(old);
  pinned.Config.Env = ['OPERATOR_PIN=22'];
  assert.deepEqual(configIdentity(pinned, { imageEnv }).env, ['OPERATOR_PIN=22']);
  const src = fs.readFileSync(path.join(here, '..', 'lib', 'selfswap.mjs'), 'utf8');
  assert.match(src, /Known limitation \(#80 round 3/);
});
