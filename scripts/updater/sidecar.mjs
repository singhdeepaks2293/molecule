#!/usr/bin/env node
// Molecule updater sidecar (issue #35 Phase 2, plan D1-D6).
// Node stdlib only. Internal-network HTTP endpoint only; no published
// port. The only component with the Docker socket mounted.
//
// Endpoints (internal network):
//   POST /approval {operationId, candidateCommit, sessionToken}
//   POST /run {operationId}            idempotent acceptance
//   GET  /status
//   POST /operator/reconcile-clear {acknowledge, operationId, operationState}
//   POST /operator/bootstrap-promoted {acknowledge, operationId?, candidateCommit?, sessionToken?}
//   POST /operator/reconcile-terminal-gate {acknowledge, operationId?, sessionToken?}
//   POST /operator/acknowledge-breach {imageId}
//   POST /operator/adopt {...}         adoption primitives (D10 agent drives)
//   POST /operator/rotate-keys {}
//   POST /operator/recover-bundle {bundleText, passphrase}
// Adoption functions are also exported from lib/adoption.mjs.
import http from 'node:http';
import fs from 'node:fs';
import path from 'node:path';
import { loadConfig, journalFile, sequenceFile, volumeName, envFilePath } from './lib/config.mjs';
import { updateEnvCas, parseManaged } from './lib/envfile.mjs';
import { Journal, JournalError } from './lib/journal.mjs';
import { KeyMaterial } from './lib/keybundle.mjs';
import { GateManager, MARKER_FILE } from './lib/attestation.mjs';
import { DockerClient } from './lib/docker.mjs';
import { ComposeDriver } from './lib/compose.mjs';
import { EngineRpc, SequenceStore } from './lib/engine-rpc.mjs';
import { ApprovalStore } from './lib/approval.mjs';
import { Retention, commitTag } from './lib/retention.mjs';
import { UpdateOrchestrator } from './lib/orchestrator.mjs';
import { readAdoption, readMarker, createAdoption, rotateKeys, recoverFromBundle } from './lib/adoption.mjs';
import { reconcileDecision, recoveryByStage } from './lib/reconcile.mjs';
import { nowISO, sha256hex } from './lib/canonical.mjs';
import { acquireSingletonLock } from './lib/singleton.mjs';
import { SelfSwapStarter, selfswapStatus, readSelfSwapState, writeSelfSwapState, reconcileSelfSwapJournal, boundedPrune, terminalizeSelfSwapFailure, clearOperatorRecoveryState, SELFSWAP_ACTIVE_PHASES, createSelfSwapHelper, helperSpec, armHelperRestartPolicy } from './lib/selfswap.mjs';

export function buildSidecar(cfg, overrides = {}) {
  const journal = overrides.journal || new Journal(journalFile(cfg));
  let journalError = null;
  try { journal.load(); } catch (e) { journalError = e; }
  const adoption = readAdoption(cfg);
  // Deployments adopted before compose passed the project name:
  // adoption record's compose context is authoritative for the
  // project, hence for project-prefixed volume names.
  if (!cfg.projectName && adoption?.composeContext?.projectName) {
    cfg.projectName = adoption.composeContext.projectName;
    cfg.dataVolumeName = volumeName(cfg.env?.MOLECULE_DATA_VOLUME, cfg.projectName, 'molecule-data');
    cfg.backupsVolumeName = volumeName(cfg.env?.MOLECULE_BACKUPS_VOLUME, cfg.projectName, 'molecule-updater-backups');
  }
  const marker = readMarker(cfg.controlDir);
  const keys = overrides.keys ||
    (KeyMaterial.existsIn(cfg.keysDir) ? KeyMaterial.loadFrom(cfg.keysDir) : null);
  const identity = adoption ? {
    deploymentId: adoption.deploymentId,
    adoptionRecordHash: adoption.adoptionRecordHash,
    controlVolumeId: adoption.controlVolumeId,
  } : null;
  const docker = overrides.docker || new DockerClient({ socketPath: cfg.dockerSocket });
  const compose = overrides.compose || new ComposeDriver({
    projectName: cfg.projectName, projectDirectory: cfg.projectDirectory,
    composeFiles: cfg.composeFiles, envFiles: cfg.envFiles,
    profiles: cfg.profiles, dockerBin: cfg.dockerBin, service: cfg.service,
  });
  const engine = overrides.engine || new EngineRpc({
    socketPath: cfg.rpcSocket, expectedUid: cfg.expectedEngineUid, keys,
    sequenceStore: new SequenceStore(sequenceFile(cfg)),
    pythonBin: cfg.pythonBin, env: cfg.env,
  });
  const gate = (keys && identity) ? new GateManager({
    journal, keys, controlDir: cfg.controlDir, identity,
  }) : null;
  const approvals = keys ? new ApprovalStore({ journal, keys }) : null;
  const retention = new Retention({ journal, docker });
  const orchestrator = (gate && approvals) ? new UpdateOrchestrator({
    cfg, journal, keys, docker, compose, engine, gate, approvals, retention,
    identity, adoption,
  }) : null;
  const selfswap = new SelfSwapStarter({ cfg, journal, docker, engine, approvals });
  return {
    cfg, journal, journalError, adoption, marker, keys, identity,
    docker, compose, engine, gate, approvals, retention, orchestrator, selfswap,
    reconciled: false, needsOperator: false, reconcileReport: null, helperError: null,
  };
}

// Self-identification for the self-swap health gate: a sidecar
// created by Compose/manual bootstrap has no MOLECULE_UPDATER_
// IMAGE_ID/COMMIT env (only the self-swap replacement spec injects
// them), so /status reported null and rollback health could never
// match the previous image. Resolve the exact own container via
// Compose labels before serving HTTP; env identity wins when set.
// Failure keeps null (rollback health accepts unidentified previous
// only; candidate gate stays exact).
export async function resolveOwnIdentity(sc) {
  if (sc.cfg.updaterImageId && sc.cfg.updaterCommit) return sc.cfg;
  try {
    const own = await sc.selfswap.ownContainer();
    if (!sc.cfg.updaterImageId && own?.Image) sc.cfg.updaterImageId = own.Image;
    const revision = own?.Config?.Labels?.['org.opencontainers.image.revision'];
    // Stale revision label guard: a label is identity only when it
    // belongs to the image this process was injected as running.
    // Env identity wins; a mismatched image's label is never
    // adopted as this sidecar's commit.
    if (!sc.cfg.updaterCommit && revision &&
        (!sc.cfg.updaterImageId || own?.Image === sc.cfg.updaterImageId)) {
      sc.cfg.updaterCommit = revision;
    }
  } catch { /* keep null identity; health gates decide */ }
  return sc.cfg;
}

// Is the self-swap helper for this operation actually running?
// Discriminator for candidate/previous booting (#80 P0, Qwen): the
// replacement sidecar starts while phase is still active
// (health/retag/rollback) and the operation still verifying.
// Startup reconcile used to flag that swap-bound row needsOperator,
// so the candidate's own /status failed the helper's health gate,
// forcing rollback — whose restored previous sidecar then flagged
// itself the same way into operator-recovery. A running helper
// means the swap is controlled and booting is expected; a dead
// helper means interrupted and operator/relaunch territory.
// Three-state helper probe (#80 round 2 P1, ChatGPT): 'running'
// (controlled swap, booting sidecar is expected), 'not-running'
// (list succeeded; helper absent or exited — interrupted, relaunch
// / operator territory), 'unknown' (no Docker client or list
// failed — reality unproven). Collapsing unknown into false let
// startup flag a candidate booting under a live helper when the
// list call merely stalled, and let relaunch race a helper it
// could not see. Callers must treat unknown fail-closed: no
// health-gate exemption, no relaunch, operator-visible.
export async function selfSwapHelperState(sc, state,
    { attempts = 1, retryMs = 1000, sleepFn = null } = {}) {
  if (!state?.operationId) return 'not-running';
  if (!sc.docker?.listContainers) return 'unknown';
  // Bounded retry of the unknown outcome only (#80 round 3, Qwen):
  // at startup the daemon may still be settling and one stalled
  // list flagged a candidate booting under a live helper
  // needsOperator, failing its own health gate. A proven
  // running/not-running answer returns immediately; unknown is
  // retried a bounded number of times, then stays unknown
  // (fail-closed — never guessed).
  const sleep = sleepFn || ((ms) => new Promise((r) => setTimeout(r, ms)));
  for (let attempt = 1; attempt <= Math.max(1, attempts); attempt++) {
    try {
      const list = await sc.docker.listContainers({ all: true });
      if (Array.isArray(list)) {
        const helperName = `molecule-updater-selfswap-${state.operationId.slice(0, 8)}`;
        const helpers = list.filter((c) =>
          (c.Names || []).some((n) => n.replace(/^\//, '') === helperName) ||
          (c.Name || '').replace(/^\//, '') === helperName ||
          (c.Labels?.['molecule.update.selfswap-helper'] === 'true' &&
           c.Labels?.['molecule.update.selfswap-operation'] === state.operationId));
        return helpers.some((h) => h.State === 'running' || h.State?.Running)
          ? 'running' : 'not-running';
      }
    } catch { /* unknown: retry below */ }
    if (attempt < attempts && retryMs) await sleep(retryMs);
  }
  return 'unknown';
}

// Periodic re-evaluation of the startup helper exemption (#80
// round 3, Qwen): if startup flagged needsOperator ONLY because
// the helper probe was unknown, and a later tick proves the
// helper running under the same active swap, the exemption the
// candidate was owed at boot is restored — otherwise /status
// keeps failing the helper health gate until rollback. Narrow:
// origin selfswap + unknown-helper cause + active bound state +
// helper proven running. Anything else is untouched (relaunch /
// auto-clear own the not-running paths).
export async function reevaluateSelfSwapHelperExemption(sc, { via = 'periodic' } = {}) {
  const no = (reason) => ({ cleared: false, reason });
  try {
    if (!sc.cfg?.journalDir || sc.journalError) return no('journal unavailable');
    const unknownCause = (t) => t?.needsOperator && t.needsOperatorOrigin === 'selfswap' &&
      /helper state unknown/.test(t.needsOperatorCause || '');
    if (!unknownCause(sc) && !unknownCause(sc.orchestrator)) {
      return no('no unknown-helper needsOperator');
    }
    if (sc.helperError) return no('helper error present');
    const state = selfswapStatus(sc.cfg.journalDir);
    if (!state?.operationId || !state.active) return no('no active self-swap');
    const helperState = await selfSwapHelperState(sc, state, { attempts: 3, retryMs: 500 });
    if (helperState !== 'running') return no(`helper ${helperState}`);
    for (const t of [sc, sc.orchestrator]) {
      if (unknownCause(t)) {
        t.needsOperator = false; t.needsOperatorCause = null; t.needsOperatorOrigin = null;
      }
    }
    sc.journal.observation('selfswap-helper-exemption-restored', {
      operationId: state.operationId, phase: state.phase, via });
    return { cleared: true, operationId: state.operationId, phase: state.phase, via };
  } catch (e) { return no(e.message); }
}

// Clearing the state-file flag must also clear the in-memory
// needsOperator this process set at startup (#80 P0-2), or /status
// keeps demanding an operator and acceptRun keeps refusing until
// restart. Only clears when the recorded cause is the self-swap /
// interrupted operation itself; an unrelated cause (helper image,
// gate, tail) stays operator-visible.
function clearInMemoryNeedsOperatorAfterSelfSwapClear(sc) {
  // Origin tracking (#80 round 2 P1, ChatGPT): a null cause used to
  // count as "related", so clearing a self-swap also cleared an
  // unrelated needsOperator set without a cause (orphan cleanup,
  // retention breach, orchestrator tail). Now each side clears
  // only on positive evidence it belongs to the self-swap: origin
  // 'selfswap', or (legacy, no origin recorded) a non-null related
  // cause. Unknown origin + null cause is preserved exactly.
  const related = (cause) => !!cause &&
    /self-swap|selfswap|operator-recovery|nonterminal .* operation|interrupted run|stuck/i.test(cause);
  const clearOne = (t) => {
    if (!t) return;
    if (sc.helperError) {
      t.needsOperator = true;
      t.needsOperatorCause = `helper: ${sc.helperError}`;
      t.needsOperatorOrigin = 'helper';
      return;
    }
    if (t.needsOperatorOrigin === 'selfswap' ||
        (!t.needsOperatorOrigin && related(t.needsOperatorCause))) {
      t.needsOperator = false;
      t.needsOperatorCause = null;
      t.needsOperatorOrigin = null;
    }
  };
  clearOne(sc);
  clearOne(sc.orchestrator);
}
export { clearInMemoryNeedsOperatorAfterSelfSwapClear };

// Safe auto-clear of a self-swap operator-recovery flag (live #80:
// the deployed old renderer/web Recover flow only calls
// reconcile-terminal-gate / bootstrap-promoted — it ungated the
// deployment but never called cancel-stuck, so selfswap
// needsOperator stayed set and Check stayed disabled with no GUI
// path out). Clearing is proof-bound, never blind: the swap
// operation must be terminal in the engine, the gate absent,
// nothing executing, this sidecar's own container must be the
// canonical updater container and running (the restored previous
// updater, or a manually bootstrapped replacement, actually
// serving), no previous-name container may remain, and no helper
// for the operation may be running. Any unproven element leaves
// the flag set. Journaled as selfswap-operator-auto-cleared.
export async function maybeAutoClearSelfSwapOperatorRecovery(sc, { via = 'startup' } = {}) {
  const no = (reason) => ({ cleared: false, reason });
  try {
    if (!sc.cfg?.journalDir || sc.journalError) return no('journal unavailable');
    const state = selfswapStatus(sc.cfg.journalDir);
    if (!state?.needsOperator || state.phase !== 'operator-recovery' || !state.operationId) {
      return no('no operator-recovery self-swap');
    }
    if (sc.orchestrator?.runningOperationId) return no('operation executing');
    if (!sc.gate || sc.gate.gatePresent()) return no('gate present or unknown');
    const st = sc.engine?.statusLive
      ? await sc.engine.statusLive(state.operationId, 'verifying')
      : await sc.engine?.status?.(state.operationId);
    const opState = st?.operation?.state ?? st?.state ?? null;
    if (!['promoted', 'rolled_back', 'recovery', 'failed', 'cancelled'].includes(opState)) {
      return no(`operation not terminal (${opState})`);
    }
    const own = await sc.selfswap.ownContainer();
    const ownName = (own?.Name || '').replace(/^\//, '');
    if (!own?.State?.Running) return no('own updater container not running');
    if (state.containerName && ownName !== state.containerName) {
      return no(`own container ${ownName} != canonical ${state.containerName}`);
    }
    const list = await sc.docker.listContainers({ all: true });
    const nameOf = (c) => (c.Name || c.Names?.[0] || '').replace(/^\//, '');
    if (state.previousName && (list || []).some((c) => nameOf(c) === state.previousName)) {
      return no('previous updater container still exists');
    }
    const helperName = `molecule-updater-selfswap-${state.operationId.slice(0, 8)}`;
    const helper = (list || []).find((c) => nameOf(c) === helperName);
    if (helper && (helper.State === 'running' || helper.State?.Running)) {
      return no('self-swap helper still running');
    }
    const out = clearOperatorRecoveryState(sc.cfg.journalDir,
      { operationId: state.operationId, clearedBy: via });
    if (!out.cleared) return no('state changed underfoot');
    sc.journal.observation('selfswap-operator-auto-cleared', {
      operationId: state.operationId, via, operationState: opState,
      ownContainerId: own.Id, ownImageId: own.Image || null,
      error: state.error || null });
    clearInMemoryNeedsOperatorAfterSelfSwapClear(sc);
    return { cleared: true, operationId: state.operationId, operationState: opState, via };
  } catch (e) {
    return no(e.message);
  }
}

// Startup reconcile of a stuck rollback (live #80: helper restored
// the previous updater healthy and exited, but the state file stayed
// in the active 'rollback' phase and the operation in 'verifying' —
// terminalize only knew failed/rolled-back/operator-recovery and
// auto-clear only operator-recovery with an already-terminal op, so
// GUI stage stayed "rollback", Check disabled, no Recover offered;
// crash-stage then misread the verifying row as a fresh prepared
// operation). Proof-bound, never blind: phase rollback/rolled-back/
// operator-recovery, nothing executing, gate absent (ungated), this
// sidecar's own container is the canonical updater and running (the
// restored previous updater, or a manually bootstrapped replacement
// carrying this fix, actually serving), no previous-name container
// remains, and the swap helper is not running. On proof the
// operation is terminal-failed (if not already terminal), the phase
// settles (rolled-back, or failed for operator-recovery) and
// needsOperator auto-clears; error/log are preserved and the clear
// is journaled. Any unproven element leaves everything untouched.
export async function reconcileStuckSelfSwapAtStartup(sc, { via = 'startup' } = {}) {
  const no = (reason) => ({ cleared: false, reason });
  try {
    if (!sc.cfg?.journalDir || sc.journalError) return no('journal unavailable');
    const state = readSelfSwapState(sc.cfg.journalDir);
    if (!state?.operationId ||
        !['rollback', 'rolled-back', 'operator-recovery'].includes(state.phase)) {
      return no('no stuck rollback self-swap');
    }
    if (sc.orchestrator?.runningOperationId) return no('operation executing');
    if (!sc.gate || sc.gate.gatePresent()) return no('gate present or unknown');
    const own = await sc.selfswap.ownContainer();
    const ownName = (own?.Name || '').replace(/^\//, '');
    if (!own?.State?.Running) return no('own updater container not running');
    if (state.containerName && ownName !== state.containerName) {
      return no(`own container ${ownName} != canonical ${state.containerName}`);
    }
    const list = await sc.docker.listContainers({ all: true });
    const nameOf = (c) => (c.Name || c.Names?.[0] || '').replace(/^\//, '');
    if (state.previousName && (list || []).some((c) => nameOf(c) === state.previousName)) {
      return no('previous updater container still exists');
    }
    const helperName = `molecule-updater-selfswap-${state.operationId.slice(0, 8)}`;
    const helper = (list || []).find((c) => nameOf(c) === helperName);
    if (helper && (helper.State === 'running' || helper.State?.Running)) {
      return no('self-swap helper still running');
    }
    // Engine reachable + operation state known before terminalizing:
    // a verifying row here is the stuck swap operation, not a fresh
    // check, so it is failed with the swap error as the reason.
    const st = sc.engine?.statusLive
      ? await sc.engine.statusLive(state.operationId, 'verifying')
      : await sc.engine?.status?.(state.operationId);
    const opState = st?.operation?.state ?? st?.state ?? null;
    if (!opState) return no('operation state unknown');
    const terminalStates = ['promoted', 'rolled_back', 'recovery', 'failed', 'cancelled'];
    if (state.phase === 'rolled-back' && !state.needsOperator &&
        terminalStates.includes(opState)) {
      return no('already settled');
    }
    let terminalized = false;
    if (!terminalStates.includes(opState)) {
      const reason = `updater self-swap ${state.phase}: ${state.error || 'previous updater restored; helper exited before recording the outcome'}`;
      await sc.engine.recordOutcome(state.operationId, 'failed', opState, reason);
      sc.journal.append('terminal', { operationId: state.operationId,
        outcome: 'failed', reason, via: 'startup-selfswap-reconcile' });
      terminalized = true;
    }
    const fromPhase = state.phase;
    state.phase = fromPhase === 'operator-recovery' ? 'failed' : 'rolled-back';
    state.needsOperator = false;
    state.operatorClearedAt = nowISO();
    state.operatorClearedBy = via;
    state.logTail = [...(state.logTail || []),
      `— ${state.phase}: startup reconcile: canonical updater healthy, helper not running, gate ungated; operation terminal, needsOperator cleared`].slice(-200);
    writeSelfSwapState(sc.cfg.journalDir, state);
    sc.journal.observation('selfswap-operator-auto-cleared', {
      operationId: state.operationId, via, fromPhase,
      operationState: terminalized ? 'failed' : opState, terminalized,
      ownContainerId: own.Id, ownImageId: own.Image || null,
      error: state.error || null });
    clearInMemoryNeedsOperatorAfterSelfSwapClear(sc);
    return { cleared: true, terminalized, operationId: state.operationId,
      operationState: terminalized ? 'failed' : opState, phase: state.phase, via };
  } catch (e) {
    return no(e.message);
  }
}

// Proof-bound relaunch of an interrupted self-swap (#80 P0,
// ChatGPT: no production relaunch of interrupted helper/active
// phases — a dead helper stranded the swap until manual terminal
// bootstrap). Runs at startup and on the periodic timer in
// whichever sidecar is alive (old during pull/build, candidate
// during health/retag, restored previous during rollback).
// Proofs, all required: active phase, nothing executing, gate
// absent, helper NOT running, operation known non-terminal,
// canonical container running and matching the phase's expected
// image (old pre-swap / candidate post-start / either in
// rollback), previous container (if any) is the known old one,
// candidate image revision exact for helper phases. Pull/build
// resumes the starter (idempotent ff-pull/rebuild/helper-adopt);
// later phases recreate/adopt+start the exact helper, whose
// state machine resumes idempotently. Anything unproven: no-op.
export async function relaunchInterruptedSelfSwap(sc, { via = 'startup' } = {}) {
  const no = (reason) => ({ relaunched: false, reason });
  try {
    if (!sc.cfg?.journalDir || sc.journalError) return no('journal unavailable');
    const state = readSelfSwapState(sc.cfg.journalDir);
    if (!state?.operationId || !SELFSWAP_ACTIVE_PHASES.includes(state.phase)) {
      return no('no active self-swap');
    }
    if (sc.orchestrator?.runningOperationId) return no('operation executing');
    if (!sc.gate || sc.gate.gatePresent()) return no('gate present or unknown');
    const helperState = await selfSwapHelperState(sc, state);
    if (helperState === 'running') {
      return { relaunched: false, reason: 'helper already running', helperRunning: true };
    }
    if (helperState === 'unknown') {
      // Cannot prove the helper is dead; relaunching could race a
      // live helper. Fail closed, retry on the next tick.
      return { relaunched: false, reason: 'helper state unknown (container list unavailable); refusing relaunch', helperState };
    }
    if (sc.selfswap?.inFlight) return no('starter already in flight');
    const st = sc.engine?.statusLive
      ? await sc.engine.statusLive(state.operationId, 'verifying')
      : await sc.engine?.status?.(state.operationId);
    const opState = st?.operation?.state ?? st?.state ?? null;
    if (!opState) return no('operation state unknown');
    if (['promoted', 'rolled_back', 'recovery', 'failed', 'cancelled'].includes(opState)) {
      return no(`operation terminal (${opState})`);
    }
    const own = await sc.selfswap.ownContainer();
    const ownName = (own?.Name || '').replace(/^\//, '');
    if (!own?.State?.Running) return no('own updater container not running');
    if (state.containerName && ownName !== state.containerName) {
      return no(`own container ${ownName} != canonical ${state.containerName}`);
    }
    const list = await sc.docker.listContainers({ all: true });
    const nameOf = (c) => (c.Name || c.Names?.[0] || '').replace(/^\//, '');
    const previous = state.previousName
      ? (list || []).find((c) => nameOf(c) === state.previousName) : null;
    if (previous && previous.Id !== state.oldContainerId &&
        previous.ImageID !== state.oldImageId && previous.Image !== state.oldImageId) {
      return no('previous container is not the known old updater');
    }
    const preSwap = ['pull', 'build-updater', 'intent-prepared', 'helper-started',
      'stop-old', 'rename-old'];
    const postStart = ['health', 'retag', 'remove-old'];
    if (preSwap.includes(state.phase) && own.Image !== state.oldImageId) {
      return no(`own image ${own.Image} != old ${state.oldImageId} in phase ${state.phase}`);
    }
    if (postStart.includes(state.phase) && own.Image !== state.candidateImageId) {
      return no(`own image ${own.Image} != candidate ${state.candidateImageId} in phase ${state.phase}`);
    }
    if (state.phase === 'rollback' &&
        own.Image !== state.oldImageId && own.Image !== state.candidateImageId) {
      return no(`own image ${own.Image} matches neither old nor candidate in rollback`);
    }
    if (['create-new', 'start-new'].includes(state.phase)) {
      // No sidecar should be alive mid-create/start with a stopped
      // canonical; if one is, reality is ambiguous — do not guess.
      return no(`phase ${state.phase} with a live sidecar is ambiguous; operator recovery`);
    }
    if (['pull', 'build-updater'].includes(state.phase)) {
      if (!state.oldInspect) state.oldInspect = own;
      const out = sc.selfswap.resumeInterrupted(state);
      if (!out.resumed) return no(out.reason || 'resume refused');
      sc.journal.observation('selfswap-relaunched', {
        operationId: state.operationId, phase: state.phase, via, mode: 'starter-resume' });
      return { relaunched: true, mode: 'starter-resume', phase: state.phase,
        operationId: state.operationId };
    }
    if (!state.candidateImageId) return no('candidate image unknown');
    const img = await sc.docker.inspectImage(state.candidateImageId).catch(() => null);
    if (!img || img.Config?.Labels?.['org.opencontainers.image.revision'] !== state.candidateCommit) {
      return no('candidate updater image missing or revision label mismatch');
    }
    const journalVolume = sc.cfg.journalVolumeName ||
      `${sc.cfg.projectName}_molecule-updater-journal`;
    const networks = Object.keys(state.oldInspect?.NetworkSettings?.Networks ||
      own.NetworkSettings?.Networks || {});
    const internalNetwork = networks.find((n) => n.includes('molecule-internal')) || null;
    const helperName = `molecule-updater-selfswap-${state.operationId.slice(0, 8)}`;
    const created = await createSelfSwapHelper({
      docker: sc.docker, name: helperName, operationId: state.operationId,
      candidateImageId: state.candidateImageId,
      spec: helperSpec({
        candidateImageId: state.candidateImageId, operationId: state.operationId,
        journalVolume, projectDirectory: sc.cfg.projectDirectory,
        socketGid: (state.oldInspect?.HostConfig?.GroupAdd || [])[0] || null,
        internalNetwork }) });
    // Fail-closed arming before start/accept, adopted or new
    // (#80 round 3): unproven unless-stopped => helper not
    // started, swap settles operator-recovery (terminal, so the
    // periodic tick does not retry-loop it), operator clears via
    // the proof-bound path after fixing Docker reality.
    try {
      await armHelperRestartPolicy(sc.docker, created.Id);
    } catch (e) {
      const fresh = readSelfSwapState(sc.cfg.journalDir) || state;
      fresh.phase = 'operator-recovery';
      fresh.needsOperator = true;
      fresh.error = e.message;
      fresh.helperContainerId = created.Id;
      fresh.logTail = [...(fresh.logTail || []),
        `— operator-recovery: ${e.message}`].slice(-200);
      writeSelfSwapState(sc.cfg.journalDir, fresh);
      sc.journal.observation('selfswap-helper-arm-failed', {
        operationId: state.operationId, helperContainerId: created.Id,
        adopted: !!created.adopted, running: !!created.running, via, error: e.message });
      return { relaunched: false, operatorRecovery: true, reason: e.message,
        operationId: state.operationId, helperContainerId: created.Id };
    }
    if (!created.running) await sc.docker.startContainer(created.Id);
    const fresh = readSelfSwapState(sc.cfg.journalDir) || state;
    fresh.helperContainerId = created.Id;
    fresh.logTail = [...(fresh.logTail || []),
      `— ${fresh.phase}: helper relaunched by ${via} reconcile (${created.adopted ? 'adopted exact helper' : 'recreated helper'} ${created.Id})`].slice(-200);
    writeSelfSwapState(sc.cfg.journalDir, fresh);
    sc.journal.observation('selfswap-relaunched', {
      operationId: state.operationId, phase: state.phase, via,
      mode: 'helper-relaunch', helperContainerId: created.Id,
      adopted: !!created.adopted });
    return { relaunched: true, mode: 'helper-relaunch', phase: state.phase,
      operationId: state.operationId, helperContainerId: created.Id };
  } catch (e) {
    return no(e.message);
  }
}

// Complete a persisted self-swap continuation: swap complete/
// skipped + signed authorization unexpired + operation still
// verifying with unchanged manifest/deployment -> mint approval
// and accept the run. This is what makes GUI Update survive web
// restart/session loss (#80 P1 web continuation check/persist).
export async function completeSelfSwapContinuation(sc, { via = 'periodic' } = {}) {
  const no = (reason) => ({ completed: false, reason });
  try {
    if (!sc.cfg?.journalDir || sc.journalError || !sc.approvals || !sc.orchestrator) {
      return no('continuation unavailable');
    }
    const state = readSelfSwapState(sc.cfg.journalDir);
    if (!state?.operationId) return no('no self-swap');
    const cont = sc.approvals.findContinuation(state.operationId, state.candidateCommit);
    if (!cont) return no('no pending continuation authorization');
    if (['failed', 'rolled-back', 'operator-recovery'].includes(state.phase)) {
      sc.approvals.consumeContinuation(cont, `swap-${state.phase}`);
      return no(`swap ${state.phase}; continuation consumed`);
    }
    if (!['complete', 'skipped'].includes(state.phase)) {
      return no(`swap phase ${state.phase}`);
    }
    if (sc.orchestrator.runningOperationId === state.operationId) {
      sc.approvals.consumeContinuation(cont, 'run-accepted');
      return { completed: true, alreadyRunning: true, operationId: state.operationId };
    }
    if (sc.orchestrator.runningOperationId) return no('another operation executing');
    if (!sc.reconciled || sc.needsOperator || sc.orchestrator.needsOperator) {
      return no('sidecar not reconciled / needs operator');
    }
    if (!sc.gate || sc.gate.gatePresent()) return no('gate present or unknown');
    let approval = sc.approvals.findValid(state.operationId, state.candidateCommit);
    if (!approval) {
      approval = await sc.approvals.witnessFromContinuation(cont, { engine: sc.engine });
    }
    const out = await sc.orchestrator.acceptRun(state.operationId);
    sc.approvals.consumeContinuation(cont, 'run-accepted');
    sc.journal.observation('selfswap-continuation-completed', {
      operationId: state.operationId, via, approvalId: approval.approvalId });
    return { completed: true, operationId: state.operationId, ...out };
  } catch (e) {
    if (e.terminalState) {
      try {
        const state = readSelfSwapState(sc.cfg.journalDir);
        const cont = state && sc.approvals?.findContinuation(state.operationId, state.candidateCommit);
        if (cont) sc.approvals.consumeContinuation(cont, `terminal-${e.terminalState}`);
      } catch { /* journaled by caller */ }
    }
    return no(e.message);
  }
}

// Periodic reconcile tick (#80 P1): startup-only reconciliation
// stranded every state that became provable after boot (helper
// died, operation terminalized, continuation ready, prune due).
// One guarded tick: relaunch interrupted swap, terminalize failed
// swap, proof-bound auto-clear/stuck reconcile, complete
// continuation, bounded prune. Reentrancy-guarded; every step is
// proof-bound and idempotent, so a tick with nothing to do is a
// no-op.
export async function periodicReconcileTick(sc, { via = 'periodic' } = {}) {
  if (sc.periodicReconcileInFlight) return { skipped: true, reason: 'tick in flight' };
  sc.periodicReconcileInFlight = true;
  const out = { via };
  try {
    if (sc.journalError) return { ...out, skipped: true, reason: 'journal unavailable' };
    out.helperExemption = await reevaluateSelfSwapHelperExemption(sc, { via })
      .catch((e) => ({ cleared: false, reason: e.message }));
    out.relaunch = await relaunchInterruptedSelfSwap(sc, { via }).catch((e) => ({ relaunched: false, reason: e.message }));
    const swapState = reconcileSelfSwapJournal(sc.journal, sc.cfg.journalDir);
    out.terminalize = await terminalizeSelfSwapFailure(
      { engine: sc.engine, journal: sc.journal, state: swapState })
      .catch((e) => ({ terminalized: false, reason: e.message }));
    out.autoClear = await maybeAutoClearSelfSwapOperatorRecovery(sc, { via })
      .catch((e) => ({ cleared: false, reason: e.message }));
    out.stuckClear = await reconcileStuckSelfSwapAtStartup(sc, { via })
      .catch((e) => ({ cleared: false, reason: e.message }));
    if (out.stuckClear.cleared) reconcileSelfSwapJournal(sc.journal, sc.cfg.journalDir);
    out.continuation = await completeSelfSwapContinuation(sc, { via })
      .catch((e) => ({ completed: false, reason: e.message }));
    if (!sc.orchestrator?.runningOperationId) {
      out.prune = await pruneAfterPromotion(sc).catch((e) => ({ pruned: false, reason: e.message }));
      // #98 periodic: ungated + adopted + web gone = operator.
      if (sc.adoption && sc.gate && !sc.gate.gatePresent()) {
        out.web = await checkWebContainer(sc);
        if (!out.web.ok && sc.needsOperatorCause !== out.web.reason) {
          sc.needsOperator = true;
          sc.needsOperatorOrigin = 'reconcile';
          sc.needsOperatorCause = out.web.reason;
          if (sc.orchestrator) {
            sc.orchestrator.needsOperator = true;
            sc.orchestrator.needsOperatorOrigin = 'reconcile';
            sc.orchestrator.needsOperatorCause = out.web.reason;
          }
          sc.journal?.observation?.('web-container-missing', { reason: out.web.reason, via });
        }
      }
    }
    return out;
  } finally {
    sc.periodicReconcileInFlight = false;
  }
}

export function startPeriodicReconcile(sc, { intervalMs = 60000 } = {}) {
  const timer = setInterval(() => {
    periodicReconcileTick(sc, { via: 'periodic' }).catch((e) =>
      console.error(JSON.stringify({ msg: 'periodic reconcile failed', error: e.message })));
  }, intervalMs);
  timer.unref?.();
  return timer;
}

// Startup reconciliation (D6): verify journal chain, compare
// attestation against journal/deployment, reconcile gate transitions
// on journal proof only, verify retained images, surface dangling
// intents. No new runs until reconciled to terminal/gated state.
// Load the bundled trusted-helper tar via the Docker API and pin its
// exact ID; verify against /opt/helper.json. The helper runs scripts
// (backup-fallback, restore) baked into its image, so a pin frozen at
// adoption silently freezes those scripts too — live op 0d2bbee1 ran
// the adoption-era fallback without the partial-destination discard
// even though the sidecar had been rebuilt. The bundled tar ships in
// the updater image itself (same trust as the sidecar code), so when
// its ID differs from the pinned one, load it and advance the pin.
export async function ensureHelperImage(sc) {
  try {
    const id = await ensureHelperImageInner(sc);
    sc.helperError = null;
    return id;
  } catch (e) {
    // A helper that cannot be loaded/pinned is operator-visible
    // state, not a log line: runs would refuse or, worse, execute
    // stale helper scripts. Surface it in /status and keep
    // needsOperator set until a later ensure succeeds.
    sc.helperError = e.message;
    sc.needsOperator = true;
    sc.needsOperatorOrigin = 'helper';
    sc.needsOperatorCause = `helper: ${e.message}`;
    if (sc.orchestrator) {
      sc.orchestrator.needsOperator = true;
      sc.orchestrator.needsOperatorOrigin = 'helper';
      sc.orchestrator.needsOperatorCause = sc.needsOperatorCause;
    }
    throw e;
  }
}

async function ensureHelperImageInner(sc) {
  const meta = fs.existsSync(sc.cfg.helperMeta)
    ? JSON.parse(fs.readFileSync(sc.cfg.helperMeta, 'utf8')) : null;
  const expected = meta?.imageId || null;
  if (sc.cfg.helperImageId && (!expected || expected === sc.cfg.helperImageId)) {
    const img = await sc.docker.inspectImage(sc.cfg.helperImageId).catch(() => null);
    if (img) return sc.cfg.helperImageId;
  }
  if (!fs.existsSync(sc.cfg.helperTar)) {
    // Fail closed: a pin that disagrees with the bundled helper
    // (or names a missing image) must never silently keep running
    // stale helper scripts just because the tar is absent.
    if (expected && sc.cfg.helperImageId !== expected)
      throw new Error(`bundled helper tar absent and pinned helper ${sc.cfg.helperImageId || 'none'} != bundled ${expected}; refusing stale helper pin`);
    if (expected)
      throw new Error(`bundled helper tar absent and expected helper image ${expected} not present; refusing`);
    if (sc.cfg.helperImageId)
      throw new Error(`bundled helper tar absent and pinned helper image ${sc.cfg.helperImageId} not present; refusing`);
    throw new Error('bundled helper tar absent and no helper image pinned; refusing');
  }
  const previous = sc.cfg.helperImageId || null;
  await sc.docker.loadImageTar(fs.readFileSync(sc.cfg.helperTar));
  if (expected) {
    const img = await sc.docker.inspectImage(expected);
    if (!img) throw new Error(`loaded helper image ${expected} not found after load; refusing`);
    sc.cfg.helperImageId = expected;
  } else if (meta?.repoTag) {
    sc.cfg.helperImageId = await sc.docker.imageIdOf(meta.repoTag);
    if (!sc.cfg.helperImageId)
      throw new Error(`loaded helper image tag ${meta.repoTag} did not resolve to an image ID; refusing`);
  }
  if (!sc.cfg.helperImageId)
    throw new Error('bundled helper loaded but its image ID could not be established; refusing');
  if (sc.cfg.helperImageId !== previous) {
    // Persist the advanced pin so the next sidecar start agrees;
    // best-effort — ensure re-derives it from the bundled tar anyway.
    try {
      if (sc.cfg.projectDirectory) {
        updateEnvCas(envFilePath(sc.cfg),
          { MOLECULE_HELPER_IMAGE_ID: sc.cfg.helperImageId },
          { journal: sc.journalError ? null : sc.journal, operatorUid: sc.cfg.operatorUid ?? null, gid: sc.cfg.expectedRpcGid ?? 10003 });
      }
    } catch { /* runtime pin above still applies */ }
    if (!sc.journalError) {
      sc.journal.observation(previous ? 'helper-image-updated' : 'helper-image-loaded',
        { helperImageId: sc.cfg.helperImageId, previousHelperImageId: previous });
    }
  }
  return sc.cfg.helperImageId;
}

// Clearing needsOperator after a recovery must not mask an
// unrelated helper failure still outstanding.
function clearNeedsOperator(sc) {
  sc.needsOperator = !!sc.helperError;
  sc.needsOperatorCause = sc.helperError ? `helper: ${sc.helperError}` : null;
  sc.needsOperatorOrigin = sc.helperError ? 'helper' : null;
  if (sc.orchestrator) {
    sc.orchestrator.needsOperator = !!sc.helperError;
    sc.orchestrator.needsOperatorCause = sc.needsOperatorCause;
    sc.orchestrator.needsOperatorOrigin = sc.needsOperatorOrigin;
  }
}

function setNeedsOperator(sc, cause, origin = 'recovery') {
  sc.needsOperator = true;
  sc.needsOperatorOrigin = origin;
  if (cause) sc.needsOperatorCause = cause;
  if (sc.orchestrator) {
    sc.orchestrator.needsOperator = true;
    sc.orchestrator.needsOperatorOrigin = origin;
    if (cause) sc.orchestrator.needsOperatorCause = cause;
  }
}

// Engine gate decision with bounded retry: a transient status
// failure right after gate clear / re-attestation must not strand
// needsOperator (blocking every future run) when the deployment is
// in fact ungated. Unknown after retries stays operator-visible.
async function engineGateWithRetry(sc, operationId, operationState) {
  const attempts = sc.cfg?.engineGateRetryAttempts ?? 3;
  const delayMs = sc.cfg?.engineGateRetryMs ?? 1000;
  for (let attempt = 1; attempt <= attempts; attempt++) {
    try {
      const after = await sc.engine.status(operationId, operationState);
      const gate = after.deployment?.gate;
      if (gate) return { decision: gate.decision, gated: gate.gated,
        gatePresent: gate.gatePresent, reasons: gate.reasons };
    } catch { /* retry below */ }
    if (attempt < attempts) {
      if (typeof sc.orchestrator?.sleep === 'function') await sc.orchestrator.sleep(delayMs);
      else await new Promise((r) => setTimeout(r, delayMs));
    }
  }
  return null;
}

// Signed status for one operation (or the latest when operationId
// is null), tolerating the expectedState 'none' mismatch by
// re-evidence through the orchestrator.
async function statusForOperation(sc, operationId) {
  return (sc.engine.statusLive
    ? sc.engine.statusLive(operationId, 'none')
    : sc.engine.status(operationId, 'none')).catch(async () => {
    const ev = await sc.orchestrator.dbEvidence(operationId);
    return sc.engine.status(ev.operationId, ev.operationState);
  });
}

// Attestations bind the DB latest operation; attesting a superseded
// operation leaves the engine gated-inconsistent. Every recovery
// branch therefore proves its operation is still the latest.
async function assertLatestOperation(sc, operationId) {
  const latest = await statusForOperation(sc, null);
  const latestId = latest.operation?.operationId ?? null;
  if (!latestId) throw new Error('no update operation in database; refusing');
  if (latestId !== operationId)
    throw new Error(`operation ${operationId} is not the latest operation ${latestId}; refusing to attest a superseded operation`);
  return latest;
}

// Legacy dangling intents (live #35: retention seq541/543 for
// terminal-failed ea2d, env-update seq590 null operation) must not
// strand startup forever, but are only resolved on proof — never
// assumed done: retention converts to a real record only if the
// image and its retention tag still resolve, or closes as absent
// only for a terminal failed/cancelled/rolled_back operation in a
// non-serving role; env-update closes only if live .env already
// carries the intended managed values/hash, or a later env-update
// outcome superseded it. Anything unproven stays dangling.
export async function reconcileLegacyDanglingIntents(sc) {
  const resolved = [];
  for (const d of sc.journal.danglingIntents()) {
    const records = sc.journal.records || [];
    const terminal = d.operationId
      ? [...records].reverse().find((r) => r.kind === 'terminal' &&
          r.operationId === d.operationId && r.seq > d.seq) || null
      : null;
    try {
      if (d.action === 'retention-record' && d.imageId) {
        const img = await sc.docker.inspectImage(d.imageId).catch(() => null);
        const tagId = d.retentionTag
          ? await sc.docker.imageIdOf(d.retentionTag).catch(() => null) : null;
        if (img && tagId === d.imageId) {
          sc.journal.append('retention', {
            operationId: d.operationId, intentSeq: d.seq, imageId: d.imageId,
            role: d.role, deadline: d.deadline, retentionTag: d.retentionTag,
            legacyReconciled: true,
          });
          resolved.push({ seq: d.seq, action: d.action, proof: 'image+tag resolve' });
        } else if (!img && terminal &&
            ['failed', 'cancelled', 'rolled_back'].includes(terminal.outcome) &&
            !['current', 'rollback'].includes(d.role)) {
          sc.journal.outcome('retention-record', {
            operationId: d.operationId, intentSeq: d.seq, imageId: d.imageId,
            role: d.role, legacyReconciled: true,
            error: `legacy retention image absent; operation terminal ${terminal.outcome}, non-serving role`,
          });
          resolved.push({ seq: d.seq, action: d.action, proof: 'image absent, terminal non-serving' });
        }
      } else if (d.action === 'env-update') {
        let applied = false;
        if (sc.cfg.projectDirectory) {
          const envPath = envFilePath(sc.cfg);
          if (fs.existsSync(envPath)) {
            const content = fs.readFileSync(envPath, 'utf8');
            const managed = parseManaged(content);
            applied = (!!d.newContentHash && sha256hex(content) === d.newContentHash) ||
              (!!d.newManaged && Object.entries(d.newManaged)
                .every(([k, v]) => managed[k] === v));
            if (applied) {
              sc.journal.outcome('env-update', {
                operationId: d.operationId, intentSeq: d.seq,
                managed, contentHash: sha256hex(content), legacyReconciled: true,
              });
              resolved.push({ seq: d.seq, action: d.action, proof: 'live .env carries intended values' });
            }
          }
        }
        if (!applied) {
          const superseded = records.some((r) => r.seq > d.seq &&
            r.kind === 'outcome' && r.action === 'env-update' && !r.error);
          if (superseded) {
            sc.journal.observation('legacy-dangling-intent-reconciled', {
              operationId: d.operationId, intentSeq: d.seq, action: d.action,
              proof: 'superseded by later env-update outcome',
            });
            resolved.push({ seq: d.seq, action: d.action, proof: 'superseded by later env-update' });
          }
        }
      } else if (d.action === 'alias-move' && d.imageId && d.ref) {
        const tagId = await sc.docker.imageIdOf(d.ref).catch(() => null);
        if (tagId === d.imageId) {
          sc.journal.outcome('alias-move', {
            operationId: d.operationId, intentSeq: d.seq, alias: d.alias,
            imageId: d.imageId, legacyReconciled: true,
          });
          resolved.push({ seq: d.seq, action: d.action, proof: 'alias resolves to image' });
        }
      }
    } catch { /* unproven: stays dangling, reported below */ }
  }
  return resolved;
}


// #98: gate/attestation agreement is not app liveness. On
// 2026-12-16 reconcile reported consistent-ungated while
// molecule-web was completely absent. Verify the app container
// exists, is running, and is not health-unhealthy; anything else
// (including unproven) is needsOperator, never consistent.
export async function checkWebContainer(sc) {
  if (!sc.docker?.findAppContainer) return { ok: true, skipped: 'docker unavailable in this context' };
  const service = sc.cfg?.service || 'molecule-web';
  try {
    const c = await sc.docker.findAppContainer(sc.cfg?.projectName ?? null, service);
    if (!c) return { ok: false, reason: `web container missing: no ${service} container for project ${sc.cfg?.projectName ?? '(none)'} while state is promoted/ungated` };
    const running = c.State?.Running === true || c.State === 'running';
    if (!running) return { ok: false, containerId: c.Id ?? null, reason: `web container ${service} exists but is not running (state ${c.State?.Status ?? c.State ?? 'unknown'})` };
    const health = c.State?.Health?.Status;
    if (health && health !== 'healthy' && health !== 'starting')
      return { ok: false, containerId: c.Id ?? null, reason: `web container ${service} health is ${health}` };
    return { ok: true, containerId: c.Id ?? null, health: health ?? null };
  } catch (e) {
    return { ok: false, reason: `web container check unproven: ${e.message}` };
  }
}

export async function reconcileOnStartup(sc) {
  const report = { at: nowISO(), steps: [] };
  const done = (needsOperator) => {
    // A helper-ensure failure (main runs it before reconcile)
    // stays operator-visible across reconciliation.
    needsOperator = needsOperator || !!sc.helperError;
    report.needsOperator = needsOperator;
    if (sc.helperError) report.helperError = sc.helperError;
    sc.reconciled = true;
    sc.needsOperator = needsOperator;
    // Origin tracking: preserve a specific origin set during
    // reconcile (selfswap crash-stage, helper); any other
    // needsOperator from reconcile is origin 'reconcile' so a
    // later self-swap clear cannot mask it. Cleared state drops
    // origin/cause so stale evidence cannot clear a future flag.
    if (!needsOperator) {
      sc.needsOperatorOrigin = null;
      sc.needsOperatorCause = null;
    } else if (sc.helperError) {
      sc.needsOperatorOrigin = 'helper';
      sc.needsOperatorCause = `helper: ${sc.helperError}`;
    } else if (!sc.needsOperatorOrigin) {
      sc.needsOperatorOrigin = 'reconcile';
    }
    sc.reconcileReport = report;
    if (sc.orchestrator) {
      sc.orchestrator.reconciled = true;
      sc.orchestrator.needsOperator = needsOperator;
      sc.orchestrator.needsOperatorOrigin = sc.needsOperatorOrigin;
      if (sc.needsOperatorCause || !needsOperator) sc.orchestrator.needsOperatorCause = sc.needsOperatorCause ?? null;
      sc.orchestrator.reconcileReport = report;
    }
    return report;
  };
  if (sc.journalError) {
    // Journal unavailable/chain-broken: set the gate if we can write
    // the control volume; never rewrite journal/attestation to match
    // an unverified state; operator reconciliation required.
    report.steps.push({ step: 'journal-verify', ok: false, error: sc.journalError.message });
    try {
      if (sc.gate && !sc.gate.gatePresent()) sc.gate.writeGateFile(null, 'recovery-journal-unavailable');
      report.steps.push({ step: 'gate-set', ok: true });
    } catch (e) {
      report.steps.push({ step: 'gate-set', ok: false, error: e.message });
    }
    return done(true);
  }
  report.steps.push({ step: 'journal-verify', ok: true, ...sc.journal.stats() });
  if (sc.journal.byteSize > sc.cfg.journalWarnBytes) {
    sc.journal.observation('journal-size-warning', {
      byteSize: sc.journal.byteSize, records: sc.journal.seq,
      verifiedMs: sc.journal.verifiedMs, warnBytes: sc.cfg.journalWarnBytes,
    });
    report.steps.push({ step: 'journal-size-warning', byteSize: sc.journal.byteSize });
  }
  if (!sc.adoption || !sc.keys || !sc.gate) {
    report.steps.push({ step: 'adoption', ok: false, error: 'not adopted (no adoption record/keys); updates unavailable' });
    return done(false);
  }
  // Marker/identity comparison duties.
  if (!sc.marker || sc.marker.deploymentId !== sc.identity.deploymentId ||
      sc.marker.adoptionRecordHash !== sc.identity.adoptionRecordHash ||
      sc.marker.controlVolumeId !== sc.identity.controlVolumeId ||
      sc.marker.publicKeyFingerprint !== sc.keys.fingerprint) {
    report.steps.push({ step: 'marker-compare', ok: false, error: 'marker disagrees with adoption record/keys' });
    const decision = reconcileDecision({ journalOk: true, attestationAgrees: false });
    report.decision = decision;
    await sc.gate.enterRecovery(null, 'marker/identity mismatch at startup',
      () => sc.orchestrator.dbEvidence(null)).catch(() => {});
    return done(true);
  }
  report.steps.push({ step: 'marker-compare', ok: true });

  const legacyResolved = await reconcileLegacyDanglingIntents(sc).catch(() => []);
  if (legacyResolved.length) {
    report.steps.push({ step: 'legacy-dangling-reconciled', ok: true, resolved: legacyResolved });
  }
  const dangling = sc.journal.danglingIntents();
  if (dangling.length) {
    report.steps.push({ step: 'dangling-intents', count: dangling.length,
      actions: dangling.map((d) => ({ seq: d.seq, action: d.action, operationId: d.operationId })) });
    for (const d of dangling) {
      // Observe each dangling intent once: re-observing on every
      // startup grows the journal unboundedly across restarts and
      // the observation itself resolves nothing.
      const alreadyObserved = (sc.journal.records || []).some((r) =>
        r.kind === 'observation' && r.action === 'dangling-intent-observed' &&
        r.intentSeq === d.seq);
      if (alreadyObserved) continue;
      sc.journal.observation('dangling-intent-observed', {
        operationId: d.operationId, intentSeq: d.seq, action: d.action,
        note: 'reconcile by inspection; not assumed done or not done',
      });
    }
  }

  // Attestation vs journal head positions (D6 comparison duties):
  // head == bound seq (issuance record pending) or bound+1 where the
  // head record is this attestation's issuance record.
  let att = null;
  try { att = sc.gate.readAttestation(); } catch (e) {
    report.steps.push({ step: 'attestation-read', ok: false, error: e.message });
  }
  if (att) {
    const head = sc.journal.head();
    const issuance = sc.journal.last((r) => r.kind === 'attestation-issued' &&
      r.attestationSeq === att.attestationSeq);
    const headOk = head.seq === att.journalSeq ||
      (issuance && head.seq === att.journalSeq + 1 && issuance.seq === head.seq) ||
      (issuance && head.seq > att.journalSeq + 1);
    report.steps.push({ step: 'attestation-journal-compare', ok: !!headOk,
      attestationSeq: att.attestationSeq, boundJournalSeq: att.journalSeq, headSeq: head.seq });
    if (head.seq < att.journalSeq) {
      await sc.gate.enterRecovery(att.operationId,
        'journal head behind attestation bound sequence (rolled-back journal?)',
        () => sc.orchestrator.dbEvidence(att.operationId)).catch(() => {});
      return done(true);
    }
  }

  // First boot after adoption: no attestation was ever issued
  // (journal proof), gate absent, marker verified above. Issue the
  // initial attestation on fresh DB evidence. Later attestation
  // loss is NOT masked by this path (issuance records would exist).
  if (!att && !sc.gate.gatePresent() &&
      sc.journal.find((r) => r.kind === 'attestation-issued' || r.kind === 'attestation-reserved').length === 0) {
    try {
      const ev = await sc.orchestrator.dbEvidence(null);
      const issued = sc.gate.issue({
        operationId: ev.operationId, operationState: ev.operationState,
        operationTerminal: ev.operationTerminal, dbOperationEvidence: ev,
        gateState: 'absent',
      });
      report.steps.push({ step: 'initial-attestation', ok: true, attestationSeq: issued.attestationSeq });
      att = issued;
    } catch (e) {
      report.steps.push({ step: 'initial-attestation', ok: false, error: e.message });
    }
  }

  const gateResult = await sc.gate.reconcileGate({
    dbEvidenceProvider: () => sc.orchestrator.dbEvidence(att?.operationId ?? null),
  });
  report.steps.push({ step: 'gate-reconcile', ...gateResult, attestation: undefined });
  let needsOperator = !!gateResult.requiresOperator;

  // Latest-operation lag / consistent-gated terminal: the gate
  // file and attestation can agree with each other while both lag
  // the DB latest operation (live #35: gate cleared for an older
  // operation, latest failed, engine gated-inconsistent, sign-in
  // refused, status claiming no operator needed). A terminal
  // latest operation the attestation does not bind is healed on
  // the same running-release proof the operator paths require;
  // anything unproven flags needsOperator instead of passing
  // silently. A non-terminal latest (fresh GUI check) is normal.
  const attNow = gateResult.attestation || att;
  const ungatedActions = ['consistent-ungated', 'completed-clear-issued-b'];
  if (attNow && (ungatedActions.includes(gateResult.action) ||
      gateResult.action === 'consistent-gated' ||
      gateResult.action === 'completed-set')) {
    try {
      const ev = await sc.orchestrator.dbEvidence(null);
      if (ev?.operationId && !ev.operationTerminal) {
        // Crash-step invariants (Sonnet round-2): a nonterminal
        // latest operation at sidecar startup means the previous
        // sidecar died mid-run (or a fresh GUI check prepared one).
        // Fresh pre-building with no run-accepted journal record is
        // the normal check state. Anything else is classified by
        // stage: gated stages stay gated + operator; a pre-gate
        // building/preflight crash is failed closed ONLY on proof
        // the deployed release is still running ungated.
        const records = sc.journal.records || [];
        const runAccepted = records.some((r) => r.kind === 'run-accepted' &&
          r.operationId === ev.operationId);
        const journalTerminal = records.some((r) => r.kind === 'terminal' &&
          r.operationId === ev.operationId);
        const preBuilding = ['requested', 'fetching', 'verifying'].includes(ev.operationState);
        // A row bound to a self-swap state (e.g. phase 'rollback'
        // after the helper restored the previous updater and exited)
        // is an interrupted update, never a fresh prepared check —
        // even though no run was accepted yet (self-swap precedes
        // run acceptance). Startup self-swap reconcile terminalizes
        // it on proof before this runs; unproven, it needs operator.
        const swapState = sc.cfg?.journalDir ? selfswapStatus(sc.cfg.journalDir) : null;
        const swapBound = !!swapState && swapState.operationId === ev.operationId &&
          (swapState.active || swapState.needsOperator ||
           ['rollback', 'rolled-back', 'operator-recovery', 'failed'].includes(swapState.phase));
        // Candidate/previous booting under a RUNNING helper is the
        // swap working as designed, not an interrupted run (#80 P0
        // Qwen): flagging needsOperator here makes this sidecar's
        // own /status fail the helper health gate, forcing rollback
        // into the same trap. Helper dead/absent keeps the guard.
        const helperState = swapBound && swapState.active
          ? await selfSwapHelperState(sc, swapState,
              { attempts: sc.cfg?.helperProbeAttempts ?? 3,
                retryMs: sc.cfg?.helperProbeRetryMs ?? 1000 }) : 'not-running';
        const helperRunning = helperState === 'running';
        if (helperRunning) {
          report.steps.push({ step: 'crash-stage-check', ok: true,
            operationId: ev.operationId, operationState: ev.operationState,
            swapPhase: swapState.phase,
            note: 'sidecar booting under running self-swap helper; health gate decides, not operator' });
        } else if (helperState === 'unknown') {
          // Unproven helper reality: no exemption (a live helper's
          // candidate would fail health on needsOperator, but
          // guessing 'running' could mask an interrupted swap) —
          // operator-visible with the exact reason, origin selfswap
          // so a later proof-bound clear can clear it.
          report.steps.push({ step: 'crash-stage-check', ok: false,
            operationId: ev.operationId, operationState: ev.operationState,
            swapPhase: swapState.phase, helperState,
            error: 'self-swap helper state unknown (container list unavailable); refusing to assume controlled swap' });
        }
        let freshPreBuilding = preBuilding && !runAccepted && !swapBound && !sc.gate.gatePresent();
        if (freshPreBuilding) {
          // Fresh means fresh: a verifying row older than the
          // engine's stale threshold is not a normal check state.
          try {
            const st = await statusForOperation(sc, ev.operationId);
            const requestedAt = st.operation?.requestedAt || st.operation?.createdAt || null;
            const ageMs = requestedAt ? Date.now() - Date.parse(requestedAt) : null;
            if (ageMs !== null && Number.isFinite(ageMs) && ageMs > 2 * 3600 * 1000) {
              freshPreBuilding = false;
              needsOperator = true;
              report.steps.push({ step: 'crash-stage-check', ok: false,
                operationId: ev.operationId, operationState: ev.operationState,
                error: `stale ${ev.operationState} operation age ${Math.round(ageMs / 1000)}s exceeds fresh threshold; operator/supersede required` });
            }
          } catch { /* age unproven: gate/terminal guards below still apply */ }
        }
        if (helperRunning) {
          // Controlled swap in progress: no operator flag, no
          // terminalize; helper health/rollback decides outcome.
        } else if (freshPreBuilding) {
          report.steps.push({ step: 'crash-stage-check', ok: true,
            operationId: ev.operationId, operationState: ev.operationState,
            note: 'fresh prepared operation, never accepted; normal' });
        } else if (['building', 'preflight'].includes(ev.operationState) &&
            runAccepted && !journalTerminal && !sc.gate.gatePresent()) {
          try {
            const status = await statusForOperation(sc, null);
            const runningCommit = status.deployment?.commit || null;
            const deployedCommit = sc.orchestrator.latestDeployedCommit?.()
              ?? sc.adoption?.deployedCommit ?? null;
            if (!runningCommit || !deployedCommit || runningCommit !== deployedCommit)
              throw new Error(`running ${runningCommit} != deployed ${deployedCommit}; cannot prove pre-gate crash`);
            const reason = `sidecar restarted during ${ev.operationState} before the gate was set; deployed release still running, operation failed by startup reconciliation`;
            await sc.engine.recordOutcome(ev.operationId, 'failed', ev.operationState, reason);
            sc.journal.append('terminal', { operationId: ev.operationId,
              outcome: 'failed', reason, via: 'startup-crash-recovery' });
            const freshEv = await sc.orchestrator.dbEvidence(ev.operationId);
            if (freshEv.operationState !== 'failed' || !freshEv.operationTerminal)
              throw new Error(`fresh evidence ${freshEv.operationState} after recording failed; attestation deferred to next reconciliation`);
            const issued = sc.gate.issue({
              operationId: ev.operationId, operationState: 'failed',
              operationTerminal: true, dbOperationEvidence: freshEv, gateState: 'absent',
            });
            sc.journal.observation('startup-crash-recovered', {
              operationId: ev.operationId, fromState: ev.operationState,
              attestationSeq: issued.attestationSeq, runningCommit,
            });
            report.steps.push({ step: 'crash-stage-recovery', ok: true,
              operationId: ev.operationId, fromState: ev.operationState,
              outcome: 'failed', attestationSeq: issued.attestationSeq });
          } catch (e) {
            needsOperator = true;
            report.steps.push({ step: 'crash-stage-recovery', ok: false,
              operationId: ev.operationId, operationState: ev.operationState,
              error: e.message });
          }
        } else {
          // Gated/candidate stages are never auto-advanced at
          // startup: terminalize/finalize require explicit operator
          // acknowledgement (GUI Recover / adopt CLI), which runs
          // the evidence-bound proof. Startup executes only the
          // safe pre-gate recovery above; here it journals the
          // exact recovery plan + operator action so the GUI can
          // offer it instead of a dead end.
          needsOperator = true;
          const recovery = recoveryByStage(ev.operationState);
          const operatorAction = sc.gate.gatePresent()
            ? 'operator-reconcile-terminal-gate'
            : 'operator-bootstrap-promoted';
          sc.needsOperatorCause = helperState === 'unknown'
            ? `nonterminal ${ev.operationState} operation ${ev.operationId} bound to active self-swap ${swapState.phase} but helper state unknown; ${operatorAction} required`
            : `nonterminal ${ev.operationState} operation ${ev.operationId} from an interrupted run; ${operatorAction} required`;
          sc.needsOperatorOrigin = swapBound ? 'selfswap' : 'reconcile';
          if (sc.orchestrator) {
            sc.orchestrator.needsOperatorCause = sc.needsOperatorCause;
            sc.orchestrator.needsOperatorOrigin = sc.needsOperatorOrigin;
          }
          sc.journal.observation('startup-crash-stage', {
            operationId: ev.operationId, operationState: ev.operationState,
            gatePresent: sc.gate.gatePresent(), runAccepted, recovery, operatorAction,
          });
          report.steps.push({ step: 'crash-stage-recovery', ok: false,
            operationId: ev.operationId, operationState: ev.operationState,
            gatePresent: sc.gate.gatePresent(), recovery, operatorAction,
            error: 'nonterminal operation from an interrupted run; gated/operator recovery required, never auto-advanced' });
        }
      }
      if (ev?.operationId && ev.operationTerminal) {
        if (gateResult.action === 'consistent-gated') {
          // Gate held for a terminal operation: only the operator
          // terminal-gate reconcile may clear it.
          needsOperator = true;
          report.steps.push({ step: 'consistent-gated-terminal', ok: false,
            operationId: ev.operationId, operationState: ev.operationState,
            error: 'gate present for terminal latest operation; operator terminal-gate reconcile required' });
        } else if (ev.operationId !== attNow.operationId ||
            ev.operationState !== attNow.operationState || !attNow.operationTerminal) {
          try {
            const status = await statusForOperation(sc, null);
            const op = status.operation;
            if (!op || op.operationId !== ev.operationId || op.state !== ev.operationState)
              throw new Error(`latest status ${op?.operationId}/${op?.state} != evidence ${ev.operationId}/${ev.operationState}`);
            const runningCommit = status.deployment?.commit || null;
            const deployedCommit = sc.orchestrator.latestDeployedCommit?.()
              ?? sc.adoption?.deployedCommit ?? null;
            const proofOk = ev.operationState === 'promoted'
              ? !!runningCommit && !!op.candidateCommit && runningCommit === op.candidateCommit
              : !!runningCommit && !!deployedCommit && runningCommit === deployedCommit;
            if (!proofOk)
              throw new Error(`running ${runningCommit} does not prove ${ev.operationState} (candidate ${op.candidateCommit ?? null}, deployed ${deployedCommit})`);
            const journalTerminal = [...(sc.journal.records || [])].reverse().find(
              (r) => r.kind === 'terminal' && r.operationId === ev.operationId) || null;
            if (journalTerminal && journalTerminal.outcome !== ev.operationState)
              throw new Error(`journal terminal ${journalTerminal.outcome} disagrees with database state ${ev.operationState}`);
            const issued = sc.gate.issue({
              operationId: ev.operationId, operationState: ev.operationState,
              operationTerminal: true, dbOperationEvidence: ev, gateState: 'absent',
            });
            sc.journal.observation('attestation-lag-healed', {
              operationId: ev.operationId, operationState: ev.operationState,
              previousOperationId: attNow.operationId ?? null,
              attestationSeq: issued.attestationSeq, runningCommit, deployedCommit,
            });
            att = issued;
            report.steps.push({ step: 'attestation-lag-heal', ok: true,
              operationId: ev.operationId, operationState: ev.operationState,
              attestationSeq: issued.attestationSeq });
          } catch (e) {
            needsOperator = true;
            report.steps.push({ step: 'attestation-lag-heal', ok: false,
              operationId: ev.operationId, operationState: ev.operationState, error: e.message });
          }
        }
      }
    } catch (e) {
      needsOperator = true;
      report.steps.push({ step: 'latest-operation-check', ok: false, error: e.message });
    }
  }

  // #98: ungated/consistent must also mean the web container is
  // actually there and healthy.
  if (['consistent-ungated', 'completed-clear-issued-b'].includes(gateResult.action)) {
    const web = await checkWebContainer(sc);
    report.steps.push({ step: 'web-container-check', ...web });
    if (!web.ok) {
      needsOperator = true;
      sc.needsOperatorCause = web.reason;
      sc.needsOperatorOrigin = 'reconcile';
      sc.journal.observation('web-container-missing', { reason: web.reason });
    }
  }

  // Promotion tail resume: terminal promoted without a clean
  // final-steady-state means the sidecar died mid-tail.
  try {
    const promotedTerminal = [...(sc.journal.records || [])].reverse().find(
      (r) => r.kind === 'terminal' && r.outcome === 'promoted');
    if (promotedTerminal && typeof sc.orchestrator.resumePromotionTail === 'function') {
      const resumed = await sc.orchestrator.resumePromotionTail(promotedTerminal.operationId);
      if (resumed.resumed) {
        report.steps.push({ step: 'promotion-tail-resume', ok: !resumed.degraded,
          operationId: promotedTerminal.operationId, tailErrors: resumed.tailErrors });
        if (resumed.degraded) needsOperator = true;
      } else if (resumed.legacySuperseded) {
        report.steps.push({ step: 'promotion-tail-resume', ok: true,
          operationId: promotedTerminal.operationId, legacySuperseded: true });
      }
    }
  } catch (e) {
    needsOperator = true;
    report.steps.push({ step: 'promotion-tail-resume', ok: false, error: e.message });
  }

  const breaches = await sc.retention.verifyRetained().catch((e) => {
    report.steps.push({ step: 'retention-verify', ok: false, error: e.message });
    return [];
  });
  if (breaches.length) {
    await sc.retention.journalBreaches(breaches);
    report.steps.push({ step: 'retention-breaches', breaches });
    if (breaches.some((b) => b.consequence === 'gated-recovery')) needsOperator = true;
    if (breaches.some((b) => b.consequence === 'breach-ack-required' &&
        !sc.retention.breachAcknowledged(b.imageId))) needsOperator = true;
  }
  sc.journal.observation('reconciliation-complete', { needsOperator });
  report.needsOperator = needsOperator;
  return done(needsOperator);
}

// Attestation state binding for a gate-present NON-terminal
// operation. The gate-set attestation is a COMPOSITE pair, not a
// single state: setGate issues it with operationState
// 'maintenance' (the gate phase being entered) while its
// dbOperationEvidence is captured BEFORE beginMaintenance runs,
// so the evidence still shows the pre-transition DB state
// ('preflight' on the normal path; 'verifying'/'building' if a
// tolerant stage move was refused). Live #35 e0168488 attested
// exactly maintenance/preflight with the DB row since advanced to
// 'maintenance', and demanding attested == evidence == DB
// dead-ended recovery. Normalize only that pair: attested phase
// 'maintenance', evidence a legitimate pre-maintenance state, and
// the current DB row at the evidence state (beginMaintenance
// never landed), at 'maintenance', or downstream gated
// 'migrating'/'validating' (candidate started). The exact
// attested == evidence == DB binding (other issuance paths) also
// passes. Everything else — swapped pair, terminal/recovery/
// unknown evidence, DB state outside that progression, evidence
// naming another operation, terminal flags on a non-terminal
// row — refuses fail-closed. A lagging attestation naming a
// different operation is the caller's gateState check (set:
// refuse; absent: proofs below decide), unchanged here.
function assertAttestationStateBinding(att, op, refuse) {
  if (att.operationId !== op.operationId) return;
  const ev = att.dbOperationEvidence;
  const attState = att.operationState;
  const evState = ev?.operationState;
  const dbState = op.state;
  const exact = attState === dbState && evState === dbState;
  const gateComposite = attState === 'maintenance' &&
    ['verifying', 'building', 'preflight'].includes(evState) &&
    [evState, 'maintenance', 'migrating', 'validating', 'rolling_back'].includes(dbState);
  if (ev?.operationId !== op.operationId ||
      att.operationTerminal === true || ev?.operationTerminal === true ||
      (!exact && !gateComposite))
    refuse(`attestation state ${attState}/${evState} != DB state ${dbState}`);
}

// Evidence-bound terminalize for a gate-present NON-terminal
// operation whose run already failed conclusively in the journal
// (live #35 e0168488: execute-failure at candidate-start on .env
// chown EPERM, then gate-clear-failed; DB row stuck 'maintenance',
// gate present, deployed previous release manually restarted
// healthy, env back on previous + maintenance=0). The orchestrator
// never recorded a terminal because its recovery clear threw, and
// terminal-gate reconcile dead-ended on "non-terminal". This path
// records terminal 'failed' ONLY on the full proof set, checked
// before anything is recorded:
//   - journal execute-failure for this operation, OR (crash-
//     interrupted: SIGKILL/OOM/host reboot after gate set, before
//     the orchestrator catch could journal execute-failure —
//     DeepSeek E2E audit C1) journal run-accepted + gate-set
//     intent/outcome for this operation; and in both cases no
//     journal proof the candidate container ever started (no
//     compose-up-candidate / candidate-container record);
//   - gate file + gateState:set attestation bind this operation
//     (composite maintenance/<pre-transition> state pair, see
//     assertAttestationStateBinding);
//   - running commit == deployed truth, != candidate;
//   - .env MOLECULE_IMAGE resolves to the deployed image (never
//     the candidate), MOLECULE_START_MAINTENANCE=0;
//   - app container running the deployed image, sole RW data
//     writer, and no running candidate container anywhere;
//   - previous-release health passes bound to that exact
//     container/image/commit.
// Any mismatch refuses with the gate untouched.
async function terminalizeExecuteFailedOperation(sc, { op, att, records, runningCommit, deployedCommit }) {
  const operationId = op.operationId;
  const candidateCommit = op.candidateCommit || null;
  const refuse = (why) => {
    throw new Error(`operation ${operationId} is ${op.state} (non-terminal); refusing to terminalize/clear the gate: ${why}`);
  };
  const failure = [...records].reverse().find((r) =>
    r.kind === 'observation' && r.action === 'execute-failure' &&
    r.operationId === operationId) || null;
  // Crash-interrupted sub-case: no execute-failure was ever
  // journaled because the sidecar died. Require positive journal
  // proof the run was accepted AND the gate was set for THIS
  // operation; the full deployed-release proof below is unchanged.
  let crashInterrupted = false;
  let lastStageRecord = null;
  if (!failure) {
    const runAccepted = records.some((r) => r.kind === 'run-accepted' &&
      r.operationId === operationId);
    const gateSetProof = records.some((r) => r.operationId === operationId &&
      ((r.kind === 'intent' && r.action === 'gate-set') ||
       (r.kind === 'outcome' && r.action === 'gate-set') ||
       (r.kind === 'intent' && r.action === 'gate-set-maintenance')));
    if (!runAccepted || !gateSetProof)
      refuse('no journal execute-failure record and no run-accepted + gate-set crash proof for this operation');
    crashInterrupted = true;
    lastStageRecord = [...records].reverse().find(
      (r) => r.operationId === operationId) || null;
  }
  const candidateStarted = records.some((r) => r.operationId === operationId &&
    ((r.kind === 'intent' && r.action === 'compose-up-candidate') ||
     (r.kind === 'observation' && r.action === 'candidate-container')));
  // Candidate-started rollback finalize (live b4d5d80: candidate
  // capture refused 'publishes no host port', rollback restored
  // previous healthy, but rollback capture/finalize threw the same
  // way — gate set, row maintenance/verifying/rolling_back, env
  // maintenance=1, bootstrap sign-in gated, no exit). Finalize
  // 'rolled_back' only on rollback journal proof + verified backup
  // + full deployed proof below incl. health schema == backup.
  const rollbackStart = [...records].reverse().find((r) =>
    r.kind === 'observation' && r.action === 'rollback-start' &&
    r.operationId === operationId) || null;
  const backupVerified = [...records].reverse().find((r) =>
    r.kind === 'backup-verified' && r.operationId === operationId) || null;
  const rollbackFinalize = candidateStarted && !!rollbackStart;
  if (candidateStarted && !rollbackFinalize)
    refuse('journal shows the candidate container started; rollback/recovery proof required, not terminalize');
  if (rollbackFinalize && !backupVerified)
    refuse('candidate started and rollback began but no backup-verified journal record; schema proof unavailable');
  const gateClearFailed = [...records].reverse().find((r) =>
    r.kind === 'observation' && r.action === 'gate-clear-failed' &&
    r.operationId === operationId) || null;
  // Gate/attestation binding: the gate being cleared must be this
  // operation's gate, attested in its current DB state.
  if (typeof sc.gate.readGateFile === 'function') {
    const gateFile = sc.gate.readGateFile();
    if (!gateFile || gateFile.operationId !== operationId)
      refuse(`gate file names operation ${gateFile?.operationId ?? null}, not ${operationId}`);
  }
  if (att.gateState === 'set' && att.operationId !== operationId)
    refuse(`gateState:set attestation binds operation ${att.operationId}, not ${operationId}`);
  assertAttestationStateBinding(att, op, refuse);
  if (!deployedCommit || !candidateCommit || deployedCommit === candidateCommit)
    refuse(`deployed ${deployedCommit} / candidate ${candidateCommit} identity unproven`);
  if (!runningCommit || runningCommit !== deployedCommit || runningCommit === candidateCommit)
    refuse(`running deployment commit ${runningCommit} != deployed ${deployedCommit} (candidate ${candidateCommit})`);
  const deployedImageId = sc.orchestrator.latestDeployedImageId?.()
    ?? sc.adoption?.deployedImageId ?? null;
  // Env proof: managed image is the deployed release, maintenance
  // off. An env still pointing at the candidate refuses outright.
  if (!sc.cfg?.projectDirectory) refuse('project directory unknown; .env proof unavailable');
  const envPath = envFilePath(sc.cfg);
  if (!fs.existsSync(envPath)) refuse('.env absent; env proof unavailable');
  const managed = parseManaged(fs.readFileSync(envPath, 'utf8'));
  if (managed.MOLECULE_START_MAINTENANCE !== '0' &&
      !(rollbackFinalize && managed.MOLECULE_START_MAINTENANCE === '1'))
    refuse(`.env MOLECULE_START_MAINTENANCE=${managed.MOLECULE_START_MAINTENANCE ?? null} != 0`);
  if (!managed.MOLECULE_IMAGE) refuse('.env MOLECULE_IMAGE unset');
  if (managed.MOLECULE_IMAGE === commitTag(candidateCommit))
    refuse(`.env MOLECULE_IMAGE=${managed.MOLECULE_IMAGE} points at the candidate`);
  const envImageId = typeof sc.docker?.imageIdOf === 'function'
    ? await sc.docker.imageIdOf(managed.MOLECULE_IMAGE).catch(() => null) : null;
  const candidateImageId = typeof sc.docker?.imageIdOf === 'function'
    ? await sc.docker.imageIdOf(commitTag(candidateCommit)).catch(() => null) : null;
  if (candidateImageId && envImageId === candidateImageId)
    refuse(`.env MOLECULE_IMAGE=${managed.MOLECULE_IMAGE} resolves to the candidate image`);
  if (deployedImageId && envImageId !== deployedImageId &&
      managed.MOLECULE_IMAGE !== commitTag(deployedCommit))
    refuse(`.env MOLECULE_IMAGE=${managed.MOLECULE_IMAGE} (${envImageId}) != deployed image ${deployedImageId}`);
  if (!deployedImageId && managed.MOLECULE_IMAGE !== commitTag(deployedCommit))
    refuse(`.env MOLECULE_IMAGE=${managed.MOLECULE_IMAGE} != deployed tag ${commitTag(deployedCommit)}`);
  // Container proof: app container is the deployed image, sole RW
  // data writer; no running candidate container anywhere.
  if (typeof sc.docker?.findAppContainer !== 'function' ||
      typeof sc.docker?.assertSoleDataWriter !== 'function' ||
      typeof sc.docker?.listContainers !== 'function')
    refuse('docker container proof unavailable');
  const container = await sc.docker.findAppContainer(
    sc.cfg.projectName, sc.cfg.service || 'molecule-web').catch((e) => refuse(e.message));
  if (!container) refuse('app container not found');
  if (container.State && container.State.Running === false)
    refuse(`app container ${container.Id} is not running`);
  const expectedImageId = deployedImageId || envImageId;
  if (expectedImageId && container.Image !== expectedImageId)
    refuse(`app container image ${container.Image} != deployed image ${expectedImageId}`);
  if (candidateImageId && container.Image === candidateImageId)
    refuse('app container is running the candidate image');
  const revision = container.Config?.Labels?.['org.opencontainers.image.revision'] || null;
  if (revision && revision !== deployedCommit)
    refuse(`app container revision label ${revision} != deployed ${deployedCommit}`);
  const writers = await sc.docker.assertSoleDataWriter(
    sc.cfg.dataVolumeName, container.Id).catch((e) => refuse(e.message));
  if (!Array.isArray(writers) || writers.length !== 1 || writers[0] !== container.Id)
    refuse(`sole data writer proof failed: writers=${JSON.stringify(writers)} app=${container.Id}`);
  const running = await sc.docker.listContainers({ all: false }).catch((e) => refuse(e.message));
  if (!Array.isArray(running)) refuse('running container list unavailable');
  for (const other of running) {
    if (other.Id === container.Id) continue;
    const otherRevision = other.Labels?.['org.opencontainers.image.revision'] || null;
    if ((candidateImageId && other.ImageID === candidateImageId) ||
        (candidateImageId && other.Image === candidateImageId) ||
        otherRevision === candidateCommit)
      refuse(`candidate container ${other.Id} is still running`);
  }
  // Health proof bound to the exact deployed container/image.
  if (typeof sc.orchestrator.pollHealth !== 'function')
    refuse('previous-release health proof unavailable');
  sc.orchestrator.opState = op.state;
  const health = await sc.orchestrator.pollHealth(operationId, deployedCommit,
    new Date(Date.now() + (sc.cfg.healthTimeoutMs ?? 180000)),
    { containerId: container.Id, imageId: container.Image,
      startedAt: container.State?.StartedAt || null });
  if (!health?.passed)
    refuse(`previous release health failed: ${health?.reason || 'no health report'}`);
  if (health.report?.commit && health.report.commit !== deployedCommit)
    refuse(`health commit ${health.report.commit} != deployed ${deployedCommit}`);
  if (rollbackFinalize &&
      health.report?.schemaVersion !== backupVerified.schemaVersion)
    refuse(`health schema ${health.report?.schemaVersion ?? null} != verified backup schema ${backupVerified.schemaVersion}; candidate migration unproven`);
  const outcome = rollbackFinalize ? 'rolled_back' : 'failed';
  const reason = rollbackFinalize
    ? `candidate failed (${rollbackStart.reason || failure?.error || 'unknown'}); previous release restored healthy, rollback finalized by operator recovery on full deployed proof`
    : failure?.error || (crashInterrupted
    ? `crash-interrupted gated operation terminalized by operator recovery: sidecar died after gate set (last journal record ${lastStageRecord?.kind ?? '?'}/${lastStageRecord?.action ?? '?'} seq ${lastStageRecord?.seq ?? '?'}), candidate never started, deployed release sole writer and healthy`
    : 'execute-failure without error detail; terminalized by operator recovery on full deployed-release proof');
  await sc.engine.recordOutcome(operationId, outcome, op.state, reason);
  sc.orchestrator.opState = outcome;
  sc.journal.append('terminal', {
    operationId, outcome, reason,
    phase: failure?.phase ?? null,
    via: rollbackFinalize
      ? 'operator-finalize-rollback-healthy'
      : crashInterrupted
        ? 'operator-terminalize-crash-interrupted'
        : 'operator-terminalize-execute-failure',
    rollbackFinalize,
    crashInterrupted,
    lastStageSeq: lastStageRecord?.seq ?? null,
    lastStageAction: lastStageRecord?.action ?? lastStageRecord?.kind ?? null,
    executeFailureSeq: failure?.seq ?? null,
    gateClearFailedSeq: gateClearFailed?.seq ?? null,
    candidateCommit, deployedCommit, deployedImageId: expectedImageId,
    runningCommit, containerId: container.Id,
    envImage: managed.MOLECULE_IMAGE,
  });
  return { reason, outcome, rollbackFinalize, phase: failure?.phase ?? null, crashInterrupted,
    containerId: container.Id,
    deployedImageId: expectedImageId, healthReport: health.report ?? null };
}


// Success-side finalize for a healthy running candidate with the
// gate still set and the DB row non-terminal (DeepSeek E2E audit
// C2/C3: candidate started, final health passed, then
// recordOutcome('promoted') failed or the sidecar crashed before
// the terminal record — previously no evidence-bound exit existed
// and a healthy promoted container stayed gated forever). Records
// 'promoted' ONLY on the full proof set, checked before anything
// is recorded:
//   - gate file + gateState:set attestation bind this operation
//     (composite maintenance/<pre-transition> state pair, see
//     assertAttestationStateBinding); journal run-accepted;
//   - running commit == candidate, != deployed truth;
//   - .env MOLECULE_IMAGE resolves to the candidate image and
//     MOLECULE_START_MAINTENANCE=0 (final, not provisional: a
//     maintenance=1 candidate is not finalized here);
//   - app container running the candidate image (revision label
//     checked), sole RW data writer;
//   - candidate health passes bound to that exact
//     container/image/commit.
// Any mismatch refuses with the gate untouched. The caller then
// runs the same two-phase clear + ungated restart + promotion
// tail as a normal promoted terminal.
async function finalizeHealthyCandidate(sc, { op, att, records, runningCommit, deployedCommit }) {
  const operationId = op.operationId;
  const candidateCommit = op.candidateCommit || null;
  const refuse = (why) => {
    throw new Error(`operation ${operationId} is ${op.state} (non-terminal); refusing to finalize/clear the gate: ${why}`);
  };
  if (!candidateCommit || !deployedCommit || candidateCommit === deployedCommit)
    refuse(`candidate ${candidateCommit} / deployed ${deployedCommit} identity unproven`);
  if (!runningCommit || runningCommit !== candidateCommit)
    refuse(`running deployment commit ${runningCommit} != candidate ${candidateCommit}`);
  if (!records.some((r) => r.kind === 'run-accepted' && r.operationId === operationId))
    refuse('no journal run-accepted record for this operation');
  if (typeof sc.gate.readGateFile === 'function') {
    const gateFile = sc.gate.readGateFile();
    if (!gateFile || gateFile.operationId !== operationId)
      refuse(`gate file names operation ${gateFile?.operationId ?? null}, not ${operationId}`);
  }
  if (att.gateState === 'set' && att.operationId !== operationId)
    refuse(`gateState:set attestation binds operation ${att.operationId}, not ${operationId}`);
  assertAttestationStateBinding(att, op, refuse);
  if (!sc.cfg?.projectDirectory) refuse('project directory unknown; .env proof unavailable');
  const envPath = envFilePath(sc.cfg);
  if (!fs.existsSync(envPath)) refuse('.env absent; env proof unavailable');
  const managed = parseManaged(fs.readFileSync(envPath, 'utf8'));
  if (managed.MOLECULE_START_MAINTENANCE !== '0')
    refuse(`.env MOLECULE_START_MAINTENANCE=${managed.MOLECULE_START_MAINTENANCE ?? null} != 0 (provisional candidate is not finalized)`);
  if (!managed.MOLECULE_IMAGE) refuse('.env MOLECULE_IMAGE unset');
  const candidateImageId = typeof sc.docker?.imageIdOf === 'function'
    ? await sc.docker.imageIdOf(commitTag(candidateCommit)).catch(() => null) : null;
  if (!candidateImageId) refuse(`candidate image ${commitTag(candidateCommit)} does not resolve`);
  const envImageId = await sc.docker.imageIdOf(managed.MOLECULE_IMAGE).catch(() => null);
  if (envImageId !== candidateImageId && managed.MOLECULE_IMAGE !== commitTag(candidateCommit))
    refuse(`.env MOLECULE_IMAGE=${managed.MOLECULE_IMAGE} (${envImageId}) != candidate image ${candidateImageId}`);
  if (typeof sc.docker?.findAppContainer !== 'function' ||
      typeof sc.docker?.assertSoleDataWriter !== 'function')
    refuse('docker container proof unavailable');
  const container = await sc.docker.findAppContainer(
    sc.cfg.projectName, sc.cfg.service || 'molecule-web').catch((e) => refuse(e.message));
  if (!container) refuse('app container not found');
  if (container.State && container.State.Running === false)
    refuse(`app container ${container.Id} is not running`);
  if (container.Image !== candidateImageId)
    refuse(`app container image ${container.Image} != candidate image ${candidateImageId}`);
  const revision = container.Config?.Labels?.['org.opencontainers.image.revision'] || null;
  if (revision && revision !== candidateCommit)
    refuse(`app container revision label ${revision} != candidate ${candidateCommit}`);
  const writers = await sc.docker.assertSoleDataWriter(
    sc.cfg.dataVolumeName, container.Id).catch((e) => refuse(e.message));
  if (!Array.isArray(writers) || writers.length !== 1 || writers[0] !== container.Id)
    refuse(`sole data writer proof failed: writers=${JSON.stringify(writers)} app=${container.Id}`);
  if (typeof sc.orchestrator.pollHealth !== 'function')
    refuse('candidate health proof unavailable');
  sc.orchestrator.opState = op.state;
  const health = await sc.orchestrator.pollHealth(operationId, candidateCommit,
    new Date(Date.now() + (sc.cfg.healthTimeoutMs ?? 180000)),
    { containerId: container.Id, imageId: container.Image,
      startedAt: container.State?.StartedAt || null, requireCommit: true });
  if (!health?.passed)
    refuse(`candidate health failed: ${health?.reason || 'no health report'}`);
  if (health.report?.commit && health.report.commit !== candidateCommit)
    refuse(`health commit ${health.report.commit} != candidate ${candidateCommit}`);
  const deployedImageId = sc.orchestrator.latestDeployedImageId?.()
    ?? sc.adoption?.deployedImageId ?? null;
  const recordFailed = [...records].reverse().find((r) =>
    r.kind === 'observation' && r.action === 'promotion-record-failed' &&
    r.operationId === operationId) || null;
  await sc.engine.recordOutcome(operationId, 'promoted', op.state);
  sc.orchestrator.opState = 'promoted';
  sc.journal.append('terminal', {
    operationId, outcome: 'promoted',
    via: 'operator-finalize-healthy-candidate',
    candidateCommit, candidateImageId, deployedCommit, deployedImageId,
    runningCommit, containerId: container.Id,
    envImage: managed.MOLECULE_IMAGE,
    promotionRecordFailedSeq: recordFailed?.seq ?? null,
    healthEvidence: health.report ?? null,
  });
  return { candidateImageId, deployedImageId, containerId: container.Id,
    healthReport: health.report ?? null };
}

// Operator reconcile for a gate-present TERMINAL operation (live
// #35 e33781b: candidate rolled back, previous release healthy, but
// the gate file remained consistent-gated, sign-in refused, and
// bootstrap-promoted dead-ended on "gate file present"). The exit
// is evidence-bound, never a gate deletion:
//   - attestation valid (gateState 'set', or 'absent' clearing
//     only after every proof below passes), no run in flight;
//   - operation is the DB latest operation;
//   - fresh DB evidence for the attested/latest operation;
//   - journal terminal record and/or DB terminal state agree on a
//     conclusive outcome (promoted/rolled_back/failed/cancelled),
//     recording the journal outcome first if the DB row lagged;
//   - DB 'recovery' (rollback health/record failure) clears only
//     with operator ack + running commit == deployed/previous
//     truth, attesting operationState 'recovery' as the DB shows;
//   - non-terminal with a journal execute-failure before candidate
//     start terminalizes 'failed' on the full proof in
//     terminalizeExecuteFailedOperation (deployed container sole
//     writer + healthy, env on deployed/maintenance=0, no running
//     candidate), then clears the same way;
//   - running deployment commit matches the outcome (candidate for
//     promoted, deployed truth otherwise).
// Then the documented fresh two-phase clear runs, managed env is
// reset ungated (MOLECULE_START_MAINTENANCE=0, image = running
// commit) and the app is recreated so sign-in works.
export async function reconcileTerminalGate(sc, body = {}) {
  if (body.acknowledge !== true) throw new Error('operator acknowledgement required');
  if (!sc.gate || !sc.orchestrator || sc.journalError) throw new Error('not adopted / journal unavailable');
  if (!sc.gate.gatePresent()) throw new Error('gate file absent; nothing to reconcile (bootstrap-promoted handles gate-absent recovery)');
  if (sc.orchestrator.runningOperationId) throw new Error(`operation ${sc.orchestrator.runningOperationId} still running; refusing terminal-gate reconcile`);
  const att = sc.gate.readAttestation();
  if (!att) throw new Error('no valid attestation; refusing');
  // gateState 'absent' with the gate present (interrupted set /
  // recovery gate written over an absent attestation) is not a
  // dead end: it clears below only after every proof passes
  // (latest operation, terminal agreement, running-release proof).
  // The attested gateState is journaled with the acknowledgement.
  if (body.sessionToken) {
    const me = await sc.engine.authMe(body.sessionToken);
    if (!(me.permissions || []).includes('update:admin'))
      throw new Error(`approver ${me.username} lacks update:admin`);
  }
  // Bind the DB latest operation: clearing against the attested
  // (possibly lagging) operation would leave the engine
  // gated-inconsistent. An explicit operationId must be latest.
  const status = await statusForOperation(sc, null);
  const op = status.operation;
  if (!op?.operationId) throw new Error('no update operation in database; refusing');
  const operationId = op.operationId;
  if (body.operationId && body.operationId !== operationId)
    throw new Error(`operation ${body.operationId} is not the latest operation ${operationId}; refusing to attest a superseded operation`);
  const records = sc.journal.records || [];
  const journalTerminal = [...records].reverse().find(
    (r) => r.kind === 'terminal' && r.operationId === operationId) || null;
  const runningCommit = status.deployment?.commit || null;
  const deployedCommit = sc.orchestrator.latestDeployedCommit?.() ?? sc.adoption?.deployedCommit ?? null;
  const conclusive = ['promoted', 'rolled_back', 'failed', 'cancelled'];
  let operationState = op.state;
  let terminalized = null;
  let finalized = null;
  if (!conclusive.includes(operationState) && operationState !== 'recovery') {
    // DB row lagged the journal terminal (recordOutcome failed):
    // record the journaled conclusive outcome, then re-evidence.
    if (journalTerminal && conclusive.includes(journalTerminal.outcome)) {
      await sc.engine.recordOutcome(operationId, journalTerminal.outcome, operationState,
        journalTerminal.reason || null);
      operationState = journalTerminal.outcome;
    } else if (journalTerminal) {
      throw new Error(`operation ${operationId} is ${operationState} (non-terminal) with journal terminal ${journalTerminal.outcome}; refusing to clear the gate`);
    } else if (runningCommit && op.candidateCommit &&
        runningCommit === op.candidateCommit) {
      // Candidate is the running release but the row never
      // terminalized (recordOutcome('promoted') failed after final
      // health, or crash after candidate start): finalize
      // 'promoted' on the full healthy-candidate proof, then
      // clear + tail below. Never roll back a healthy candidate
      // from here, and never terminalize it 'failed'.
      finalized = await finalizeHealthyCandidate(sc, {
        op, att, records, runningCommit, deployedCommit });
      operationState = 'promoted';
    } else {
      // No terminal anywhere, but the run may have failed
      // conclusively before candidate start with its recovery
      // clear throwing (live e0168488), or crashed after gate set
      // with no execute-failure journaled: terminalize 'failed'
      // on the full evidence proof, then clear below.
      terminalized = await terminalizeExecuteFailedOperation(sc, {
        op, att, records, runningCommit, deployedCommit });
      operationState = terminalized.outcome || 'failed';
    }
  }
  if (journalTerminal && conclusive.includes(operationState) &&
      journalTerminal.outcome !== operationState) {
    throw new Error(`journal terminal ${journalTerminal.outcome} disagrees with database state ${operationState}; refusing`);
  }
  // Running-release proof for the outcome being attested. Null
  // proof fails closed: an unknown running/deployed/candidate
  // commit proves nothing about which release is serving.
  const expectedRunning = operationState === 'promoted' ? (op.candidateCommit || null) : deployedCommit;
  if (!runningCommit || !expectedRunning || runningCommit !== expectedRunning) {
    throw new Error(`running deployment commit ${runningCommit} != expected ${expectedRunning} for ${operationState}; refusing to clear the gate`);
  }
  sc.journal.append('operator-acknowledge', {
    action: 'reconcile-terminal-gate', operationId, operationState,
    attestedGateState: att.gateState, attestedOperationId: att.operationId ?? null,
    runningCommit, deployedCommit,
    journalOutcome: journalTerminal?.outcome ??
      (finalized ? 'promoted' : terminalized ? operationState : null),
    reason: journalTerminal?.reason ?? terminalized?.reason ?? null,
    terminalizedExecuteFailure: !!terminalized,
    terminalizedCrashInterrupted: !!terminalized?.crashInterrupted,
    terminalizedPhase: terminalized?.phase ?? null,
    finalizedHealthyCandidate: !!finalized,
  });
  const cleared = await sc.gate.operatorReconcileClear({
    acknowledge: true, operationId, operationState,
    allowRecoveryState: operationState === 'recovery', alreadyAcknowledged: true,
    dbEvidenceProvider: () => sc.orchestrator.dbEvidence(operationId),
    healthEvidence: { runningCommit, deployedCommit, via: 'operator-reconcile-terminal-gate' },
  });
  // Reset managed env ungated + recreate app: a previous release
  // started MOLECULE_START_MAINTENANCE=1 keeps refusing sign-in
  // after gate clear until recreated with =0. Best-effort after
  // the clear; failure is returned, never re-gates.
  let ungatedRestart = { ok: true };
  try {
    if (sc.cfg?.projectDirectory && runningCommit) {
      updateEnvCas(envFilePath(sc.cfg), {
        MOLECULE_IMAGE: commitTag(runningCommit), MOLECULE_START_MAINTENANCE: '0',
      }, { journal: sc.journal, operationId, operatorUid: sc.cfg.operatorUid ?? null, gid: sc.cfg.expectedRpcGid ?? 10003 });
    }
    if (sc.compose?.upService) await sc.compose.upService();
  } catch (e) {
    ungatedRestart = { ok: false, reason: e.message };
    sc.journal.observation('terminal-gate-ungated-restart-failed', { operationId, error: e.message });
  }
  const engineGate = await engineGateWithRetry(sc, operationId, operationState);
  // Finalized promotion still owes the post-promotion tail
  // (aliases/retention/repo/health); resume it now the gate is
  // clear. Degraded tail keeps needsOperator with its cause.
  let promotionTail = null;
  if (finalized && typeof sc.orchestrator.resumePromotionTail === 'function') {
    promotionTail = await sc.orchestrator.resumePromotionTail(operationId)
      .catch((e) => ({ resumed: false, degraded: true, tailErrors: [{ step: 'resume', error: e.message }] }));
  }
  // Clear needsOperator only once the ungated restart succeeded
  // and the engine gate is known ungated; degraded/unknown stays
  // operator-visible with a recorded cause.
  const tailDegraded = !!(promotionTail && promotionTail.degraded);
  if (ungatedRestart.ok && engineGate && !engineGate.gated && !tailDegraded) {
    clearNeedsOperator(sc);
  } else {
    setNeedsOperator(sc, !ungatedRestart.ok
      ? `ungated restart failed: ${ungatedRestart.reason || 'unknown'}`
      : tailDegraded
        ? `promotion tail degraded: ${(promotionTail.tailErrors || []).map((t) => t.step).join(', ')}`
        : !engineGate
          ? 'engine gate decision unknown after gate clear (status unreachable)'
          : `engine still gated after clear: ${(engineGate.reasons || []).join('; ') || engineGate.decision}`);
  }
  return { cleared: true, reconciledTerminalGate: true, operationId, operationState,
    candidateCommit: op.candidateCommit ?? null, runningCommit,
    terminalizedExecuteFailure: !!terminalized,
    terminalizedCrashInterrupted: !!terminalized?.crashInterrupted,
    finalizedHealthyCandidate: !!finalized,
    promotionTail,
    reason: journalTerminal?.reason ?? terminalized?.reason ?? null,
    attestationSeq: cleared.attestationB.attestationSeq,
    ungatedRestart, engineGate };
}

// Final health proof before bootstrapPromoted records anything
// (#80 P0, ChatGPT: bootstrapPromoted could record promoted on
// running-commit equality alone). The app container must be the
// exact running release (revision label, candidate image when the
// candidate is running, sole data writer when provable) and final
// health must pass bound to that container/image/commit within
// the 300s final-health budget. Unavailable proof refuses.
async function proveBootstrapFinalHealth(sc, { op, runningCommit, candidateCommit }) {
  const refuse = (why) => {
    throw new Error(`bootstrap final health proof failed for ${runningCommit}: ${why}; refusing to record promotion`);
  };
  // Fail-closed on every element (#80 round 2 P0, ChatGPT): a
  // missing revision label, unresolvable candidate/running image,
  // or missing/wrong .env MOLECULE_IMAGE / maintenance!=0 used to
  // pass by absence. Recording promoted/deployed truth requires
  // positive proof of each; unavailable proof refuses.
  if (!runningCommit) refuse('running commit unknown');
  if (typeof sc.docker?.findAppContainer !== 'function' ||
      typeof sc.docker?.imageIdOf !== 'function' ||
      typeof sc.orchestrator?.pollHealth !== 'function' || !sc.cfg) {
    refuse('container/health proof unavailable');
  }
  const container = await sc.docker.findAppContainer(
    sc.cfg.projectName, sc.cfg.service || 'molecule-web').catch((e) => refuse(e.message));
  if (!container) refuse('app container not found');
  if (!container.Id) refuse('app container ID unknown');
  if (!container.Image) refuse(`app container ${container.Id} image unknown`);
  if (container.State && container.State.Running === false) {
    refuse(`app container ${container.Id} is not running`);
  }
  const revision = container.Config?.Labels?.['org.opencontainers.image.revision'] || null;
  if (!revision) refuse(`app container ${container.Id} has no revision label`);
  if (revision !== runningCommit) {
    refuse(`app container revision label ${revision} != running ${runningCommit}`);
  }
  // Candidate image (when the candidate is the running release)
  // and running-release image must both resolve and be exactly
  // the app container's image. Manual promotion over a terminal
  // operation: candidateCommit is the old operation candidate, so
  // the binding image is commitTag(runningCommit).
  const runningImageId = await sc.docker.imageIdOf(commitTag(runningCommit)).catch(() => null);
  if (!runningImageId) refuse(`running release image ${commitTag(runningCommit)} does not resolve`);
  if (container.Image !== runningImageId) {
    refuse(`app container image ${container.Image} != running release image ${runningImageId}`);
  }
  if (candidateCommit && runningCommit === candidateCommit) {
    const candidateImageId = await sc.docker.imageIdOf(commitTag(candidateCommit)).catch(() => null);
    if (!candidateImageId) refuse(`candidate image ${commitTag(candidateCommit)} does not resolve`);
    if (container.Image !== candidateImageId) {
      refuse(`app container image ${container.Image} != candidate image ${candidateImageId}`);
    }
  }
  // .env proof: MOLECULE_IMAGE present, resolving to exactly the
  // running container image, and maintenance exactly 0 (a
  // provisional maintenance=1 candidate is not finalized, and a
  // missing key proves nothing about the next recreate).
  if (!sc.cfg.projectDirectory) refuse('project directory unknown; .env proof unavailable');
  const envPath = envFilePath(sc.cfg);
  if (!fs.existsSync(envPath)) refuse(`.env not found at ${envPath}`);
  const managed = parseManaged(fs.readFileSync(envPath, 'utf8'));
  if (!managed.MOLECULE_IMAGE) refuse('.env MOLECULE_IMAGE unset');
  if (managed.MOLECULE_START_MAINTENANCE !== '0') {
    refuse(`.env MOLECULE_START_MAINTENANCE=${managed.MOLECULE_START_MAINTENANCE ?? null} != 0`);
  }
  const envImageId = await sc.docker.imageIdOf(managed.MOLECULE_IMAGE).catch(() => null);
  if (!envImageId) refuse(`.env MOLECULE_IMAGE=${managed.MOLECULE_IMAGE} does not resolve`);
  if (envImageId !== container.Image) {
    refuse(`.env MOLECULE_IMAGE=${managed.MOLECULE_IMAGE} (${envImageId}) != app container image ${container.Image}`);
  }
  if (sc.cfg.dataVolumeName && typeof sc.docker.assertSoleDataWriter !== 'function') {
    refuse('sole data writer proof unavailable');
  }
  if (typeof sc.docker.assertSoleDataWriter === 'function' && sc.cfg.dataVolumeName) {
    const writers = await sc.docker.assertSoleDataWriter(
      sc.cfg.dataVolumeName, container.Id).catch((e) => refuse(e.message));
    if (!Array.isArray(writers) || writers.length !== 1 || writers[0] !== container.Id) {
      refuse(`sole data writer proof failed: writers=${JSON.stringify(writers)} app=${container.Id}`);
    }
  }
  sc.orchestrator.opState = op.state;
  const deadline = typeof sc.orchestrator.finalHealthDeadline === 'function'
    ? sc.orchestrator.finalHealthDeadline()
    : new Date(Date.now() + Math.max(sc.cfg.healthTimeoutMs ?? 180000, 300000));
  const health = await sc.orchestrator.pollHealth(op.operationId, runningCommit,
    deadline, { containerId: container.Id, imageId: container.Image,
      startedAt: container.State?.StartedAt || null, requireCommit: true });
  if (!health?.passed) refuse(health?.reason || 'no health report');
  if (!health.report?.commit) refuse('health report commit missing');
  if (health.report.commit !== runningCommit) {
    refuse(`health commit ${health.report.commit} != running ${runningCommit}`);
  }
  return { containerId: container.Id, imageId: container.Image,
    envImage: managed.MOLECULE_IMAGE, healthReport: health.report ?? null };
}

// Bootstrap/manual promotion completion (#35): the operator promoted
// a candidate outside the orchestrator (pre-adapter engine could not
// be witnessed), so no gate clear / re-attestation ever ran and the
// candidate engine starts gated-inconsistent (attestation schema /
// operation lag the database; auth.login is a write and is refused).
// This operator path completes the transition with the same evidence
// the orchestrator's promotion would: signed engine status must show
// the operation's candidate == the running deployment commit, gate
// absent, marker/journal intact. It records the promoted outcome
// (signed maintenance RPC) if non-terminal, journals the terminal
// record, and issues a fresh gateState:absent attestation on fresh
// DB evidence. Internal endpoint only (docker exec / internal net),
// explicit acknowledge required; a live Admin session, when supplied,
// is additionally witnessed for update:admin.
export async function bootstrapPromoted(sc, body = {}) {
  if (body.acknowledge !== true) throw new Error('operator acknowledgement required');
  if (!sc.gate || !sc.orchestrator || sc.journalError) throw new Error('not adopted / journal unavailable');
  // Gate present + terminal operation (rolled-back/recovery/failed
  // with the previous release serving) is the terminal-gate
  // reconcile, not a dead end: same operator ack, evidence-bound.
  if (sc.gate.gatePresent()) {
    const reconciled = await reconcileTerminalGate(sc, body);
    return { promoted: false, ...reconciled };
  }
  // In-flight guard for every gate-absent branch: a run executing
  // in this sidecar owns the transition; re-attesting under it
  // would bind a state the run is about to supersede.
  if (sc.orchestrator.runningOperationId)
    throw new Error(`operation ${sc.orchestrator.runningOperationId} still running; refusing bootstrap re-attestation`);
  const att = sc.gate.readAttestation();
  if (!att) throw new Error('no valid attestation; refusing');
  if (att.gateState === 'set') {
    // Gate absent but attestation says set: interrupted clear or
    // unexplained gate loss. Only a durable gate-cleared outcome
    // for this attestation proves an authorized removal; anything
    // else is ambiguous and goes to gated recovery (gate recreated,
    // operator terminal-gate reconcile exits it) — never papered
    // over by issuing a fresh absent attestation here.
    const records = sc.journal.records || [];
    const intent = [...records].reverse().find((r) => r.kind === 'intent' &&
      r.action === 'gate-clear' && r.operationId === att.operationId &&
      r.attestationSeqA === att.attestationSeq) || null;
    const outcome = intent && [...records].reverse().find((r) => r.kind === 'outcome' &&
      r.action === 'gate-cleared' && r.intentSeq === intent.seq);
    const proven = !!(intent && outcome && att.operationTerminal &&
      att.operationState !== 'recovery');
    if (!proven) {
      sc.needsOperator = true;
      sc.needsOperatorOrigin = 'gate';
      sc.needsOperatorCause = 'ambiguous gate loss; operator terminal-gate reconcile required';
      if (sc.orchestrator) {
        sc.orchestrator.needsOperator = true;
        sc.orchestrator.needsOperatorOrigin = 'gate';
        sc.orchestrator.needsOperatorCause = sc.needsOperatorCause;
      }
      if (sc.gate.enterRecovery) {
        await sc.gate.enterRecovery(att.operationId,
          'gate absent with gateState:set attestation and no durable gate-cleared proof (ambiguous gate loss)',
          () => sc.orchestrator.dbEvidence(att.operationId)).catch(() => {});
      }
      throw new Error('ambiguous gate loss: gate absent with gateState:set attestation and no durable gate-cleared proof; entered gated recovery, operator terminal-gate reconcile required');
    }
  }
  if (body.sessionToken) {
    const me = await sc.engine.authMe(body.sessionToken);
    if (!(me.permissions || []).includes('update:admin'))
      throw new Error(`approver ${me.username} lacks update:admin`);
  }
  // Route on the DB latest operation in every branch, reattestOnly
  // included: attesting the attested (older) operation while a
  // later terminal operation exists leaves the engine
  // gated-inconsistent. An explicit operationId must be latest.
  const targetOperationId = body.operationId || null;
  const status = await statusForOperation(sc, targetOperationId);
  const op = status.operation;
  if (!op?.operationId) throw new Error('no update operation in database');
  if (targetOperationId && op.operationId !== targetOperationId)
    throw new Error(`operation mismatch: ${op.operationId} != ${targetOperationId}`);
  if (targetOperationId) await assertLatestOperation(sc, op.operationId);
  const candidateCommit = op.candidateCommit || null;
  const runningCommit = status.deployment?.commit || null;
  if (!runningCommit) throw new Error('no running deployment commit in signed status; refusing');
  // Stale duplicate prepare (live #35 2026-12-07): latest op is
  // pre-building 'verifying' (a duplicate check/prepare after the
  // conclusive failed op), gate absent but attestation binds the
  // older terminal op -> gated-inconsistent, and reattestOnly
  // dead-ended on "requires a promoted operation". Operator
  // recovery supersedes the stale op — evidence-bound, never a
  // blind cancel: no run in flight (guarded above), journal's
  // latest terminal is conclusive for a DIFFERENT operation, the
  // stale op never executed (no run-accepted / approval-consumed /
  // intent / terminal journal record), and the running release is
  // exactly the deployed truth (candidate never deployed). Then
  // fall through to the terminal re-attest-deployed branch.
  let supersededStaleOperation = null;
  if (body.reattestOnly && ['requested', 'fetching', 'verifying'].includes(op.state)) {
    const records = sc.journal.records || [];
    const prevTerminal = [...records].reverse().find((r) => r.kind === 'terminal') || null;
    const executed = records.some((r) => r.operationId === op.operationId &&
      ['run-accepted', 'approval-consumed', 'intent', 'terminal'].includes(r.kind));
    const deployedCommit = sc.orchestrator.latestDeployedCommit?.()
      ?? sc.adoption?.deployedCommit ?? null;
    if (!prevTerminal || prevTerminal.operationId === op.operationId ||
        !['promoted', 'rolled_back', 'failed', 'cancelled'].includes(prevTerminal.outcome))
      throw new Error(`reattestOnly requires a promoted operation; operation is ${op.state} and journal has no conclusive prior terminal to supersede it against; refusing`);
    if (executed)
      throw new Error(`operation ${op.operationId} is ${op.state} but journal shows it executed; refusing to supersede`);
    if (!deployedCommit || runningCommit !== deployedCommit || runningCommit === candidateCommit)
      throw new Error(`running deployment commit ${runningCommit} != deployed ${deployedCommit} for stale ${op.state}; refusing to supersede`);
    if (body.candidateCommit && body.candidateCommit !== candidateCommit)
      throw new Error(`candidate mismatch: operation candidate ${candidateCommit} != ${body.candidateCommit}; refusing to supersede`);
    const staleState = op.state;
    const reason = `superseded stale ${staleState} operation by operator recovery; prior journal terminal ${prevTerminal.outcome} (${prevTerminal.operationId}), deployed ${deployedCommit} still running`;
    await sc.engine.recordOutcome(op.operationId, 'cancelled', staleState, reason);
    sc.journal.append('terminal', {
      operationId: op.operationId, outcome: 'cancelled', candidateCommit,
      via: 'operator-supersede-stale', reason,
      priorTerminalOperationId: prevTerminal.operationId,
      priorTerminalOutcome: prevTerminal.outcome,
    });
    supersededStaleOperation = { operationId: op.operationId, state: staleState,
      priorTerminalOperationId: prevTerminal.operationId,
      priorTerminalOutcome: prevTerminal.outcome };
    op.state = 'cancelled';
  }
  // Gate-absent terminal failed/rolled_back/cancelled/recovery
  // (live #35 2026-12-07 op 0d2bbee1 candidate 047175b, running
  // 7b384d2): the gate was already cleared, but the attestation
  // binds an older operation than the DB latest, so the engine
  // stays gated-inconsistent and refuses sign-in. This is NOT a
  // promotion to attest — the candidate never deployed. Re-attest
  // the deployed running release against the latest terminal
  // operation on fresh DB evidence. This branch runs BEFORE the
  // candidateCommit mismatch check: a still-gated manual promotion
  // passes candidateCommit = checkout HEAD (the manually promoted
  // running commit), which legitimately differs from the failed
  // operation's candidate.
  if (['failed', 'rolled_back', 'cancelled', 'recovery'].includes(op.state)) {
    const deployedCommit = sc.orchestrator.latestDeployedCommit?.()
      ?? sc.adoption?.deployedCommit ?? null;
    // Manual-promote-over-terminal: operator promoted checkout
    // HEAD over a still-gated deployed release and passes it as
    // candidateCommit; running must be exactly that commit (and
    // not the terminal operation's own candidate). The journal
    // then records running as deployed truth (bootstrap-promoted
    // acknowledgement), as in the promoted reattestOnly branch.
    const manualPromoted = !!body.reattestOnly && !!body.candidateCommit &&
      body.candidateCommit === runningCommit && runningCommit !== candidateCommit;
    if (body.candidateCommit && body.candidateCommit !== candidateCommit && !manualPromoted)
      throw new Error(`candidate mismatch: operation candidate ${candidateCommit} != ${body.candidateCommit} and running ${runningCommit} does not prove a manual promotion of it; refusing`);
    if (!manualPromoted && (!deployedCommit || runningCommit !== deployedCommit))
      throw new Error(`running deployment commit ${runningCommit} != deployed ${deployedCommit} for ${op.state}; refusing to re-attest deployed`);
    const journalTerminal = [...(sc.journal.records || [])].reverse().find(
      (r) => r.kind === 'terminal' && r.operationId === op.operationId) || null;
    if (journalTerminal && journalTerminal.outcome !== op.state)
      throw new Error(`journal terminal ${journalTerminal.outcome} disagrees with database state ${op.state}; refusing`);
    const ev = await sc.orchestrator.dbEvidence(op.operationId);
    if (ev.operationId !== op.operationId || ev.operationState !== op.state || !ev.operationTerminal)
      throw new Error(`fresh DB evidence is not terminal ${op.state}: ${JSON.stringify(ev)}`);
    // Manual promotion records running as deployed truth: prove
    // final health first, same as recording promoted below.
    const manualHealth = manualPromoted
      ? await proveBootstrapFinalHealth(sc, { op, runningCommit, candidateCommit }) : null;
    sc.journal.append('operator-acknowledge', {
      action: manualPromoted ? 'bootstrap-promoted' : 'reattest-terminal-deployed',
      ...(manualHealth ? { healthEvidence: manualHealth.healthReport,
        containerId: manualHealth.containerId } : {}),
      operationId: op.operationId, operationState: op.state,
      candidateCommit, runningCommit, deployedCommit,
      reason: journalTerminal?.reason ?? null,
      supersededStaleOperation,
    });
    let repoAdvance = null;
    if (sc.orchestrator.advanceRepoVolume)
      repoAdvance = await sc.orchestrator.advanceRepoVolume(op.operationId, runningCommit);
    const issued = sc.gate.issue({
      operationId: op.operationId, operationState: op.state,
      operationTerminal: true, dbOperationEvidence: ev, gateState: 'absent',
    });
    const engineGate = await engineGateWithRetry(sc, op.operationId, op.state);
    // Clear needsOperator only on a known-ungated engine decision;
    // unknown/still-gated stays operator-visible with cause (a
    // transient status failure is retried above, not stranded).
    if (engineGate && !engineGate.gated) clearNeedsOperator(sc);
    else setNeedsOperator(sc, !engineGate
      ? 'engine gate decision unknown after re-attestation (status unreachable)'
      : `engine still gated after re-attestation: ${(engineGate.reasons || []).join('; ') || engineGate.decision}`);
    return { promoted: false, cleared: true, reconciledTerminalGate: true,
      reattestedTerminalDeployed: true, manualPromoted, supersededStaleOperation,
      operationId: op.operationId, operationState: op.state,
      candidateCommit, runningCommit, deployedCommit,
      reason: journalTerminal?.reason ?? null,
      attestationSeq: issued.attestationSeq, schemaVersion: ev.schemaVersion,
      repoAdvance, engineGate };
  }
  // Promoted / non-terminal branch. candidateCommit, when supplied,
  // must be the operation candidate — except reattestOnly manual
  // promotion, where it names the manually promoted running commit.
  const manualTarget = !!body.reattestOnly && !!body.candidateCommit &&
    body.candidateCommit === runningCommit;
  if (!candidateCommit ||
      (body.candidateCommit && body.candidateCommit !== candidateCommit && !manualTarget))
    throw new Error(`candidate mismatch: operation candidate ${candidateCommit} != ${body.candidateCommit || candidateCommit}`);
  // reattestOnly: the terminal promoted operation is already recorded
  // and a newer engine image was manually promoted over it (the
  // running engine predated a gate-evaluate fix, so re-attestation
  // alone could not ungate it — live 2026-12-07, candidate 72aff1f).
  // Fresh attestation binds the latest terminal operation + fresh
  // DB evidence (schema/instance/latest); running-commit equality
  // with the candidate is the one check that cannot hold here, and
  // evaluate() never required it. Every other proof (gate absent,
  // marker, journal, terminal evidence below) still applies.
  if (!body.reattestOnly && runningCommit !== candidateCommit)
    throw new Error(`running deployment commit ${runningCommit} != candidate ${candidateCommit}; refusing to attest a promotion that is not running`);
  if (body.reattestOnly && op.state !== 'promoted')
    throw new Error(`reattestOnly requires a promoted operation; operation is ${op.state}`);
  let state = op.state;
  // Final health proof BEFORE recording promoted (or re-attesting
  // a manual promotion as deployed truth): running-commit
  // equality alone never records a promotion.
  const finalHealth = await proveBootstrapFinalHealth(sc,
    { op, runningCommit, candidateCommit });
  if (state !== 'promoted') {
    await sc.engine.recordOutcome(op.operationId, 'promoted', state);
    state = 'promoted';
    sc.journal.append('terminal', {
      operationId: op.operationId, outcome: 'promoted', candidateCommit,
      via: 'operator-bootstrap-promoted',
    });
  }
  // Journal the RUNNING deployment as deployed truth: a manually
  // promoted newer engine (reattestOnly) otherwise leaves the
  // journal's latest promoted candidate stale, and the next GUI
  // run's provenance refuses the image-label disagreement.
  let runningImageId = body.runningImageId || null;
  if (!runningImageId && sc.docker?.findAppContainer && sc.cfg) {
    try {
      const c = await sc.docker.findAppContainer(sc.cfg.projectName, sc.cfg.service);
      runningImageId = c?.Image || null;
    } catch { /* image id is cross-check evidence, not the proof */ }
  }
  sc.journal.append('operator-acknowledge', {
    action: 'bootstrap-promoted', operationId: op.operationId, candidateCommit,
    runningCommit, runningImageId: runningImageId || finalHealth.imageId,
    containerId: finalHealth.containerId, healthEvidence: finalHealth.healthReport,
  });
  // Advance the repo volume to the running commit so the next
  // update.prepare manifests previousCommit == deployed (a stale
  // repo HEAD made manifest.previousCommit disagree with the
  // independently verified deployed commit at provenance).
  let repoAdvance = null;
  if (sc.orchestrator.advanceRepoVolume) {
    repoAdvance = await sc.orchestrator.advanceRepoVolume(op.operationId, runningCommit);
  }
  const ev = await sc.orchestrator.dbEvidence(op.operationId);
  if (ev.operationId !== op.operationId || ev.operationState !== 'promoted' || !ev.operationTerminal)
    throw new Error(`fresh DB evidence is not terminal promoted: ${JSON.stringify(ev)}`);
  const issued = sc.gate.issue({
    operationId: op.operationId, operationState: 'promoted',
    operationTerminal: true, dbOperationEvidence: ev, gateState: 'absent',
  });
  // Report the engine's own gate decision after issuance: a running
  // engine predating a gate-evaluate fix stays gated-inconsistent
  // despite a valid absent attestation, and the operator tool must
  // see the reasons instead of declaring recovery complete.
  const engineGate = await engineGateWithRetry(sc, op.operationId, 'promoted');
  if (engineGate && !engineGate.gated) clearNeedsOperator(sc);
  else setNeedsOperator(sc, !engineGate
    ? 'engine gate decision unknown after bootstrap promotion (status unreachable)'
    : `engine still gated after bootstrap promotion: ${(engineGate.reasons || []).join('; ') || engineGate.decision}`);
  return { promoted: true, operationId: op.operationId, candidateCommit,
    runningCommit,
    attestationSeq: issued.attestationSeq, schemaVersion: ev.schemaVersion,
    repoAdvance, engineGate };
}

export function statusReport(sc) {
  const selfswap = sc.cfg?.journalDir ? selfswapStatus(sc.cfg.journalDir) : null;
  const records = sc.journal?.records || [];
  const lastOf = (pred) => [...records].reverse().find(pred) || null;
  // Scope lastExecuteFailure to the latest operation outcome by
  // journal seq: an execute-failure for a superseded operation
  // must not surface after a later promotion (or a newer run
  // acceptance), and a failure detail recorded after its terminal
  // record still wins over the bare terminal outcome.
  const seqOf = (r, i) => (Number.isSafeInteger(r.seq) ? r.seq : i);
  let executeFailure = null;
  let outcomeSeq = -1;
  records.forEach((r, i) => {
    const seq = seqOf(r, i);
    if (seq < outcomeSeq) return;
    if (r.kind === 'terminal') {
      outcomeSeq = seq;
      executeFailure = ['failed', 'rolled_back', 'recovery'].includes(r.outcome) ? r : null;
    } else if (r.kind === 'observation' && r.action === 'execute-failure') {
      outcomeSeq = seq;
      executeFailure = r;
    } else if (r.kind === 'run-accepted' &&
        executeFailure && r.operationId !== executeFailure.operationId) {
      outcomeSeq = seq;
      executeFailure = null;
    }
  });
  const repoAdvanceFailed = lastOf((r) => r.kind === 'observation' && r.action === 'repo-volume-advance-failed');
  // Scope approval to the actionable one: highest-seq approval
  // record, only while unconsumed, unexpired, and its operation
  // has not reached a terminal record. A consumed/expired approval
  // for a superseded operation is not current state.
  let approval = null;
  const approvalRecs = records.map((r, i) => ({ r, seq: seqOf(r, i) }))
    .filter(({ r }) => r.kind === 'approval');
  if (approvalRecs.length) {
    const { r } = approvalRecs.reduce((a, b) => (b.seq >= a.seq ? b : a));
    const consumed = records.some((x) => x.kind === 'approval-consumed' && x.approvalId === r.approvalId);
    const expired = !(Date.parse(r.expiresAt) > Date.now());
    const terminal = records.some((x) => x.kind === 'terminal' && x.operationId === r.operationId);
    if (!consumed && !expired && !terminal) {
      approval = { operationId: r.operationId, candidateCommit: r.candidateCommit,
        approver: r.approver, issuedAt: r.issuedAt, expiresAt: r.expiresAt,
        consumed: false, expired: false };
    }
  } else {
    const latest = sc.approvals?.latest?.() ?? null;
    approval = latest && !latest.consumed && !latest.expired ? latest : null;
  }
  const deployedCommit = sc.orchestrator?.latestDeployedCommit?.()
    ?? sc.adoption?.deployedCommit ?? null;
  return {
    adopted: !!sc.adoption,
    reconciled: sc.reconciled,
    needsOperator: !!(sc.needsOperator || sc.orchestrator?.needsOperator || sc.helperError || selfswap?.needsOperator),
    needsOperatorCause: selfswap?.needsOperator && !(sc.needsOperator || sc.orchestrator?.needsOperator || sc.helperError)
      ? `self-swap operator-recovery: ${selfswap.error || 'see updater journal'}`
      : (sc.needsOperator || sc.orchestrator?.needsOperator || sc.helperError)
      ? (sc.helperError ? `helper: ${sc.helperError}`
        : sc.needsOperatorCause || sc.orchestrator?.needsOperatorCause ||
          (sc.gate?.gatePresent?.()
            ? 'update gate present; operator recovery required (GUI Recover button or adopt.mjs update-run --bootstrap --reattest-deployed)'
            : 'operator reconciliation required; see reconcileReport'))
      : null,
    runningOperationId: sc.orchestrator?.runningOperationId ?? null,
    lastResult: sc.orchestrator?.lastResult ?? null,
    gatePresent: sc.gate ? sc.gate.gatePresent() : null,
    publicKeyFingerprint: sc.keys?.fingerprint ?? null,
    helperImageId: sc.cfg.helperImageId,
    baselineUnverified: sc.adoption?.baselineUnverified ?? sc.adoption?.tier === 3,
    // Deployed truth = latest journal record (bootstrap running
    // commit supersedes the adoption anchor), not the stale
    // adoption deployedCommit (live 2026-12-07: 78b3a62 vs 7b384d2).
    currentCommit: deployedCommit,
    deployedCommit,
    lastExecuteFailure: executeFailure
      ? { operationId: executeFailure.operationId ?? null,
          phase: executeFailure.phase ?? null,
          error: executeFailure.error ?? executeFailure.reason ?? null }
      : null,
    repoAdvanceFailure: repoAdvanceFailed
      ? { operationId: repoAdvanceFailed.operationId ?? null,
          candidateCommit: repoAdvanceFailed.candidateCommit ?? null,
          error: repoAdvanceFailed.error ?? null }
      : null,
    stage: selfswap?.active ? selfswap.phase
      : ['failed','rolled-back'].includes(selfswap?.phase) ? 'failed'
      : sc.orchestrator?.liveLog?.stage ?? sc.orchestrator?.opState ?? sc.orchestrator?.stage ?? null,
    updaterImageId: sc.cfg.updaterImageId ?? null,
    updaterCommit: sc.cfg.updaterCommit ?? null,
    selfswap: selfswap ? { ...selfswap,
      continuation: (() => {
        try {
          const cont = sc.approvals?.findContinuation?.(selfswap.operationId, selfswap.candidateCommit);
          return cont ? { pending: true, approver: cont.approver,
            expiresAt: cont.expiresAt } : { pending: false };
        } catch { return { pending: false }; }
      })() } : null,
    // Live progress for the Updates panel: journal/state phase log
    // (survives refresh + sidecar swap) merged with the live run log.
    logTail: [...(selfswap?.logTail || []),
      ...(sc.orchestrator?.liveLog ? sc.orchestrator.liveLog.snapshot().lines : [])].slice(-200),
    logOperationId: sc.orchestrator?.liveLog?.operationId ?? selfswap?.operationId ?? null,
    approval,
    helperError: sc.helperError ?? null,
    journal: sc.journalError ? { error: sc.journalError.message } : sc.journal.stats(),
    reconcileReport: sc.reconcileReport,
  };
}

export function createHttpServer(sc) {
  const send = (res, code, obj) => {
    const body = JSON.stringify(obj);
    res.writeHead(code, { 'Content-Type': 'application/json', 'Content-Length': Buffer.byteLength(body) });
    res.end(body);
  };
  const readBody = (req) => new Promise((resolve, reject) => {
    let data = '';
    req.on('data', (c) => { data += c; if (data.length > 1024 * 1024) req.destroy(); });
    req.on('end', () => {
      if (!data) return resolve({});
      try { resolve(JSON.parse(data)); } catch (e) { reject(new Error('invalid JSON body')); }
    });
    req.on('error', reject);
  });

  return http.createServer(async (req, res) => {
    try {
      const url = new URL(req.url, 'http://internal');
      if (req.method === 'GET' && url.pathname === '/status') {
        return send(res, 200, statusReport(sc));
      }
      if (req.method !== 'POST') return send(res, 404, { error: 'not found' });
      const body = await readBody(req);
      switch (url.pathname) {
        case '/approval': {
          if (!sc.approvals) return send(res, 503, { error: 'not adopted' });
          const { operationId, candidateCommit, sessionToken } = body;
          if (!operationId || !candidateCommit || !sessionToken) {
            return send(res, 400, { error: 'operationId, candidateCommit, sessionToken required' });
          }
          const rec = await sc.approvals.witness({
            operationId, candidateCommit, sessionToken, engine: sc.engine,
          });
          // Never echo the session token; approval record only.
          return send(res, 200, { approved: true, approvalId: rec.approvalId,
            operationId, candidateCommit, approver: rec.approver, expiresAt: rec.expiresAt });
        }
        case '/selfswap': {
          if (!sc.selfswap || sc.journalError) return send(res, 503, { error: 'not adopted / journal unavailable' });
          if (sc.orchestrator?.runningOperationId) {
            return send(res, 409, { accepted: false, error: `operation ${sc.orchestrator.runningOperationId} already running` });
          }
          if (sc.gate?.gatePresent()) return send(res, 409, { accepted: false, error: 'update gate present; refusing self-swap' });
          try {
            const result = await sc.selfswap.start(body);
            return send(res, 202, result);
          } catch (e) { return send(res, 400, { accepted: false, error: e.message }); }
        }
        case '/operator/cancel-stuck': {
          // Cancel/recover a stuck non-terminal operation (e.g.
          // self-swap checksum failure left it verifying forever).
          // Refuses while anything actually executes; terminalizes
          // the row, then evidence-bound gate reconcile if gated.
          if (!body.operationId || !body.sessionToken) {
            return send(res, 400, { error: 'operationId, sessionToken required' });
          }
          const me = await sc.engine.authMe(body.sessionToken);
          if (!(me.permissions || []).includes('update:admin')) {
            return send(res, 403, { error: 'update:admin required' });
          }
          if (sc.orchestrator?.runningOperationId) {
            return send(res, 409, { cancelled: false,
              error: `operation ${sc.orchestrator.runningOperationId} is running; cancel refused` });
          }
          const swap = sc.cfg?.journalDir ? selfswapStatus(sc.cfg.journalDir) : null;
          if (swap?.active) {
            return send(res, 409, { cancelled: false, error: 'self-swap active; cancel refused' });
          }
          let current = null; let statusError = null;
          for (let attempt = 1; attempt <= 3 && !current; attempt++) {
            try {
              const st = await sc.engine.statusLive(body.operationId, 'verifying');
              current = st?.operation?.state ?? st?.state ?? null;
            } catch (e) { statusError = e; }
            if (!current && attempt < 3) await new Promise((r) => setTimeout(r, 1000));
          }
          if (!current) {
            // Never guess 'verifying' (#80 P1 terminalize retry):
            // unknown state is retryable, nothing recorded.
            return send(res, 503, { cancelled: false, retryable: true,
              error: `operation state unknown after retries${statusError ? `: ${statusError.message}` : ''}; refusing to guess expected state` });
          }
          // Operator-recovery clear: after manual bootstrap the
          // running sidecar is healthy again, but the state file
          // still demands an operator and blocks Check/Update.
          // Clearing is explicit (this endpoint, update:admin,
          // nothing executing) and only once the operation is
          // terminal — including the already-terminal case, where
          // startup terminalize already failed the row.
          const clearSwap = () => {
            if (!sc.cfg?.journalDir || swap?.operationId !== body.operationId) {
              return { cleared: false };
            }
            const out = clearOperatorRecoveryState(sc.cfg.journalDir,
              { operationId: body.operationId, clearedBy: me.username });
            if (out.cleared) {
              sc.journal.observation('selfswap-operator-cleared',
                { operationId: body.operationId, clearedBy: me.username });
              clearInMemoryNeedsOperatorAfterSelfSwapClear(sc);
            }
            return out;
          };
          // Gate-absent re-attestation (#80 round 2 P1, Qwen):
          // terminalizing/clearing here used to leave the
          // attestation binding an older operation, so the engine
          // stayed gated-inconsistent until the next startup/GUI
          // Recover bootstrap. Re-attest the terminal operation
          // against the deployed running release in the same call
          // (evidence-bound bootstrapPromoted terminal branch).
          // Failure is reported, not hidden: cancelled/terminal
          // stands, reattested=false + reason, and the web layer
          // must not claim recovered. An unrelated needsOperator
          // origin survives the bootstrap clear.
          const reattestGateAbsent = async () => {
            if (!sc.gate || sc.gate.gatePresent()) {
              return { reattested: false, reattestError: 'gate present or unknown' };
            }
            const snapshot = [sc, sc.orchestrator].filter(Boolean).map((t) => ({
              t, needsOperator: t.needsOperator, cause: t.needsOperatorCause ?? null,
              origin: t.needsOperatorOrigin ?? null }));
            try {
              const out = await bootstrapPromoted(sc, {
                acknowledge: true, operationId: body.operationId,
                sessionToken: body.sessionToken });
              for (const snap of snapshot) {
                if (snap.origin && !['selfswap', 'gate', 'recovery'].includes(snap.origin)) {
                  snap.t.needsOperator = snap.needsOperator;
                  snap.t.needsOperatorCause = snap.cause;
                  snap.t.needsOperatorOrigin = snap.origin;
                }
              }
              return { reattested: true, attestationSeq: out.attestationSeq ?? null,
                engineGate: out.engineGate ?? null,
                reattestedTerminalDeployed: !!out.reattestedTerminalDeployed };
            } catch (e) {
              return { reattested: false, reattestError: e.message };
            }
          };
          if (['promoted','rolled_back','recovery','failed','cancelled'].includes(current)) {
            const cleared = clearSwap();
            const reattest = await reattestGateAbsent();
            return send(res, 200, { cancelled: false, alreadyTerminal: true,
              operationState: current, selfswapCleared: cleared.cleared,
              ...reattest,
              gatePresent: sc.gate ? sc.gate.gatePresent() : null });
          }
          const failedSwap = swap?.operationId === body.operationId &&
            ['failed','rolled-back','operator-recovery'].includes(swap.phase);
          const outcome = failedSwap ? 'failed' : 'cancelled';
          const reason = failedSwap
            ? `updater self-swap ${swap.phase}: ${swap.error || 'see updater journal'}`
            : `cancelled by ${me.username} (stuck operation recovery)`;
          await sc.engine.recordOutcome(body.operationId, outcome, current, reason);
          sc.journal.append('terminal', { operationId: body.operationId, outcome, reason });
          const cleared = clearSwap();
          let gate = null;
          let reattest = { reattested: false, reattestError: 'gate present' };
          if (sc.gate?.gatePresent()) {
            gate = await reconcileTerminalGate(sc, { operationId: body.operationId })
              .catch((e) => ({ cleared: false, error: e.message }));
          } else {
            reattest = await reattestGateAbsent();
          }
          return send(res, 200, { cancelled: true, operationId: body.operationId,
            operationState: outcome, selfswapCleared: cleared.cleared,
            ...reattest,
            gatePresent: sc.gate ? sc.gate.gatePresent() : null, gate });
        }
        case '/run': {
          if (!sc.orchestrator) return send(res, 503, { error: 'not adopted' });
          if (!body.operationId) return send(res, 400, { error: 'operationId required' });
          try {
            const result = await sc.orchestrator.acceptRun(body.operationId);
            return send(res, 202, result);
          } catch (e) {
            return send(res, e.terminalState ? 409 : 400,
              { accepted: false, error: e.message, terminalState: e.terminalState || null });
          }
        }
        case '/operator/reconcile-clear': {
          // Guarded: never a direct gate clear on caller-supplied
          // operation/state. The evidence-bound terminal reconcile
          // proves latest operation, terminal agreement and the
          // running release before any clear; a fresh verifying
          // latest operation refuses there.
          if (!body.operationId) return send(res, 400, { error: 'operationId required' });
          const result = await reconcileTerminalGate(sc, body);
          // Old-GUI Recover flow ends here / at bootstrap-promoted
          // and never calls cancel-stuck: clear a proven-terminal
          // self-swap operator-recovery flag on the same proof, or
          // Check stays disabled after a successful ungate (#80).
          const swapClear = await maybeAutoClearSelfSwapOperatorRecovery(sc,
            { via: 'operator-recover' });
          return send(res, 200, { cleared: true, attestationSeq: result.attestationSeq,
            operationId: result.operationId, operationState: result.operationState,
            selfswapCleared: swapClear.cleared });
        }
        case '/operator/reconcile-terminal-gate': {
          const result = await reconcileTerminalGate(sc, body);
          const swapClear = await maybeAutoClearSelfSwapOperatorRecovery(sc,
            { via: 'operator-recover' });
          return send(res, 200, { ...result, selfswapCleared: swapClear.cleared });
        }
        case '/operator/bootstrap-promoted': {
          const result = await bootstrapPromoted(sc, body);
          const swapClear = await maybeAutoClearSelfSwapOperatorRecovery(sc,
            { via: 'operator-recover' });
          return send(res, 200, { ...result, selfswapCleared: swapClear.cleared });
        }
        case '/operator/acknowledge-breach': {
          if (body.acknowledge !== true) return send(res, 400, { error: 'operator acknowledgement required' });
          if (!body.imageId) return send(res, 400, { error: 'imageId required' });
          sc.journal.append('operator-acknowledge', {
            action: 'retention-breach', imageId: body.imageId,
          });
          return send(res, 200, { acknowledged: true, imageId: body.imageId });
        }
        case '/operator/adopt': {
          // Adoption primitives; host-side steps belong to the
          // adoption flow (D10). Returns bundle + passphrase ONCE.
          const result = createAdoption({
            cfg: sc.cfg, journal: sc.journal,
            deploymentId: body.deploymentId,
            deployedImageId: body.deployedImageId,
            deployedCommit: body.deployedCommit,
            helperImageId: body.helperImageId,
            composeContext: body.composeContext || sc.compose.contextRecord(),
            passphrase: body.passphrase || null,
          });
          return send(res, 200, {
            adopted: true, publicKeyFingerprint: result.keys.fingerprint,
            adoptionRecordHash: result.record.adoptionRecordHash,
            bundleText: result.bundleText, passphrase: result.passphrase,
            note: 'store bundle and passphrase separately, offline; shown once',
          });
        }
        case '/operator/rotate-keys': {
          const result = rotateKeys({
            cfg: sc.cfg, journal: sc.journal, adoption: sc.adoption,
            operationInFlight: !!sc.orchestrator?.runningOperationId,
            gateSet: sc.gate ? sc.gate.gatePresent() : false,
            passphrase: body.passphrase || null,
          });
          return send(res, 200, {
            rotated: true, publicKeyFingerprint: result.keys.fingerprint,
            bundleText: result.bundleText, passphrase: result.passphrase,
            note: 'recreate app container so the engine loads the new public key',
          });
        }
        case '/operator/recover-bundle': {
          const result = recoverFromBundle({
            cfg: sc.cfg, journal: sc.journal,
            bundleText: body.bundleText, passphrase: body.passphrase,
            expectedFingerprint: body.expectedFingerprint || null,
          });
          return send(res, 200, { recovered: true, publicKeyFingerprint: result.keys.fingerprint });
        }
        default:
          return send(res, 404, { error: 'not found' });
      }
    } catch (e) {
      return send(res, 500, { error: e.message });
    }
  });
}

// Orphan cleanup under the singleton lock: helper one-offs from a
// crashed sidecar and exited duplicate app containers are removed;
// running duplicate app containers are operator territory (never
// deleted blind). Journaled when the journal is usable.
export async function cleanupOrphanContainers(sc) {
  const removed = [];
  const problems = [];
  if (!sc.docker?.listContainers || !sc.docker?.removeContainer) {
    return { removed, problems: ['docker container list/remove unavailable'] };
  }
  try {
    const helpers = await sc.docker.listContainers({
      all: true, filters: { label: ['molecule.update.helper=true'] },
    });
    for (const c of helpers || []) {
      if (c.Labels?.['molecule.update.selfswap-helper'] === 'true') continue;
      try {
        if (c.State === 'running' && sc.docker.stopContainer) {
          await sc.docker.stopContainer(c.Id, 5).catch(() => {});
        }
        await sc.docker.removeContainer(c.Id);
        removed.push(c.Id);
      } catch (e) { problems.push(`helper orphan ${c.Id}: ${e.message}`); }
    }
  } catch (e) { problems.push(`helper orphan list: ${e.message}`); }
  try {
    if (sc.cfg.projectName) {
      const apps = await sc.docker.listContainers({
        all: true,
        filters: { label: [
          `com.docker.compose.project=${sc.cfg.projectName}`,
          `com.docker.compose.service=${sc.cfg.service}`,
        ] },
      });
      const running = (apps || []).filter((c) => c.State === 'running');
      if (running.length > 1) {
        problems.push(`multiple running app containers: ${running.map((c) => c.Id).join(',')}`);
        sc.needsOperator = true;
        sc.needsOperatorOrigin = 'orphan-cleanup';
        sc.needsOperatorCause = `multiple running app containers: ${running.map((c) => c.Id).join(',')}`;
        if (sc.orchestrator) {
          sc.orchestrator.needsOperator = true;
          sc.orchestrator.needsOperatorOrigin = 'orphan-cleanup';
          sc.orchestrator.needsOperatorCause = sc.needsOperatorCause;
        }
      } else {
        for (const c of apps || []) {
          if (c.State === 'running') continue;
          try { await sc.docker.removeContainer(c.Id); removed.push(c.Id); }
          catch (e) { problems.push(`app orphan ${c.Id}: ${e.message}`); }
        }
      }
    }
  } catch (e) { problems.push(`app orphan list: ${e.message}`); }
  if ((removed.length || problems.length) && !sc.journalError) {
    sc.journal.observation('orphan-container-cleanup', { removed, problems });
  }
  return { removed, problems };
}

export async function pruneAfterPromotion(sc) {
  const records = sc.journal?.records || [];
  const terminal = [...records].reverse().find((r) => r.kind === 'terminal' && r.outcome === 'promoted');
  if (!terminal) return { pruned: false, reason: 'no promoted operation' };
  const done = records.some((r) => r.kind === 'outcome' && r.action === 'bounded-prune' &&
    r.operationId === terminal.operationId);
  if (done) return { pruned: false, reason: 'already pruned for operation' };
  const state = selfswapStatus(sc.cfg.journalDir);
  if (state?.active || state?.needsOperator) return { pruned: false, reason: 'selfswap active/ambiguous; prune refused' };
  const result = await boundedPrune({ docker: sc.docker, journal: sc.journal, operationId: terminal.operationId });
  return { pruned: true, ...result };
}

export async function main(env = process.env) {
  const cfg = loadConfig(env);
  for (const dir of [cfg.keysDir, cfg.journalDir, cfg.backupsDir, cfg.controlDir, cfg.buildDir]) {
    fs.mkdirSync(dir, { recursive: true });
  }
  const singleton = await acquireSingletonLock(cfg.journalDir,
    { pythonBin: cfg.pythonBin });
  const sc = buildSidecar(cfg);
  sc.singleton = singleton;
  singleton.child.on('exit', (code) => {
    console.error(JSON.stringify({ msg: 'singleton lock holder exited; refusing to run unlocked', code }));
    process.exit(1);
  });
  await cleanupOrphanContainers(sc).catch((e) =>
    console.error(JSON.stringify({ msg: 'orphan cleanup failed', error: e.message })));
  await ensureHelperImage(sc).catch((e) =>
    console.error(JSON.stringify({ msg: 'helper image load failed', error: e.message })));
  // A reconcile throw must not crash-loop the sidecar (Docker
  // restart policy would hide /status and every operator endpoint
  // exactly when they are needed). Serve HTTP with needsOperator
  // set: acceptRun refuses (reconciled stays false), operator
  // endpoints remain reachable for recovery.
  // #80: fold any terminal self-swap state into the journal (this
  // sidecar is the sole journal writer after the swap), then run
  // the bounded exact-ID prune once per promoted operation.
  try {
    if (!sc.journalError) {
      const swapState = reconcileSelfSwapJournal(sc.journal, cfg.journalDir);
      await terminalizeSelfSwapFailure({ engine: sc.engine, journal: sc.journal, state: swapState })
        .catch((e) => console.error(JSON.stringify(
          { msg: 'selfswap terminalize failed', error: e.message })));
      // Manual-bootstrap startup: if the operation is now terminal,
      // the gate absent, and this (restored/bootstrapped) updater
      // is the canonical container running with no previous/helper
      // leftovers, the operator-recovery flag has served its
      // purpose — clear it (journaled) so Check/Update unblock
      // without needing a GUI Recover the old renderer cannot
      // complete. Unproven state keeps the flag.
      const swapClear = await maybeAutoClearSelfSwapOperatorRecovery(sc,
        { via: 'startup' });
      if (swapClear.cleared) {
        console.log(JSON.stringify({ msg: 'selfswap operator-recovery auto-cleared',
          operationId: swapClear.operationId }));
      }
      // Stuck rollback: helper restored the previous updater and
      // exited with phase 'rollback' + operation 'verifying' (or
      // rolled-back/operator-recovery still flagging needsOperator).
      // Proof-bound terminalize + auto-clear before crash-stage
      // reconcile can misread the row as a fresh prepared check.
      const stuckClear = await reconcileStuckSelfSwapAtStartup(sc,
        { via: 'startup' });
      if (stuckClear.cleared) {
        console.log(JSON.stringify({ msg: 'selfswap stuck rollback reconciled at startup',
          operationId: stuckClear.operationId, phase: stuckClear.phase,
          terminalized: stuckClear.terminalized }));
        reconcileSelfSwapJournal(sc.journal, cfg.journalDir);
      }
      await resolveOwnIdentity(sc).catch(() => {});
      const relaunched = await relaunchInterruptedSelfSwap(sc, { via: 'startup' });
      if (relaunched.relaunched) {
        console.log(JSON.stringify({ msg: 'selfswap interrupted swap relaunched',
          operationId: relaunched.operationId, phase: relaunched.phase, mode: relaunched.mode }));
      }
      await pruneAfterPromotion(sc).catch((e) =>
        console.error(JSON.stringify({ msg: 'bounded prune failed', error: e.message })));
    }
  } catch (e) {
    console.error(JSON.stringify({ msg: 'selfswap reconcile failed', error: e.message }));
  }
  let report;
  try {
    report = await reconcileOnStartup(sc);
  } catch (e) {
    sc.needsOperator = true;
    sc.needsOperatorOrigin = 'reconcile';
    sc.needsOperatorCause = `startup reconciliation failed: ${e.message}`;
    if (sc.orchestrator) {
      sc.orchestrator.needsOperator = true;
      sc.orchestrator.needsOperatorOrigin = 'reconcile';
      sc.orchestrator.needsOperatorCause = sc.needsOperatorCause;
    }
    report = { at: nowISO(), needsOperator: true,
      steps: [{ step: 'reconcile', ok: false, error: e.message }] };
    sc.reconcileReport = report;
    console.error(JSON.stringify({ msg: 'updater reconciliation failed; serving operator endpoints', error: e.message }));
  }
  console.log(JSON.stringify({ msg: 'updater reconciliation', needsOperator: sc.needsOperator, report }));
  await resolveOwnIdentity(sc);
  const server = createHttpServer(sc);
  await new Promise((resolve) => server.listen(cfg.httpPort, cfg.httpHost, resolve));
  console.log(JSON.stringify({ msg: 'updater listening (internal only)', host: cfg.httpHost, port: cfg.httpPort }));
  // Periodic reconcile (relaunch/terminalize/auto-clear/
  // continuation/prune): states that become provable after boot
  // must not strand until the next restart or GUI Recover.
  const reconcileTimer = startPeriodicReconcile(sc,
    { intervalMs: cfg.periodicReconcileMs ?? 60000 });
  // Complete a persisted continuation promptly after boot too
  // (swap finished while this sidecar was down).
  periodicReconcileTick(sc, { via: 'startup' }).catch(() => {});
  server.on('close', () => { clearInterval(reconcileTimer); singleton.release(); });
  return { sc, server, singleton };
}

if (import.meta.url === `file://${process.argv[1]}`) {
  main().catch((e) => {
    console.error(JSON.stringify({ msg: 'updater fatal', error: e.message }));
    process.exit(1);
  });
}
