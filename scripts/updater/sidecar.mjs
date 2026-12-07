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
import { updateEnvCas } from './lib/envfile.mjs';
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
import { reconcileDecision } from './lib/reconcile.mjs';
import { nowISO } from './lib/canonical.mjs';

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
  return {
    cfg, journal, journalError, adoption, marker, keys, identity,
    docker, compose, engine, gate, approvals, retention, orchestrator,
    reconciled: false, needsOperator: false, reconcileReport: null,
  };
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
  const meta = fs.existsSync(sc.cfg.helperMeta)
    ? JSON.parse(fs.readFileSync(sc.cfg.helperMeta, 'utf8')) : null;
  const expected = meta?.imageId || null;
  if (sc.cfg.helperImageId && (!expected || expected === sc.cfg.helperImageId)) {
    const img = await sc.docker.inspectImage(sc.cfg.helperImageId).catch(() => null);
    if (img) return sc.cfg.helperImageId;
  }
  if (!fs.existsSync(sc.cfg.helperTar)) return sc.cfg.helperImageId || null;
  const previous = sc.cfg.helperImageId || null;
  await sc.docker.loadImageTar(fs.readFileSync(sc.cfg.helperTar));
  if (expected) {
    const img = await sc.docker.inspectImage(expected);
    if (!img) throw new Error(`loaded helper image ${expected} not found after load; refusing`);
    sc.cfg.helperImageId = expected;
  } else if (meta?.repoTag) {
    sc.cfg.helperImageId = await sc.docker.imageIdOf(meta.repoTag);
  }
  if (sc.cfg.helperImageId && sc.cfg.helperImageId !== previous) {
    // Persist the advanced pin so the next sidecar start agrees;
    // best-effort — ensure re-derives it from the bundled tar anyway.
    try {
      if (sc.cfg.projectDirectory) {
        updateEnvCas(envFilePath(sc.cfg),
          { MOLECULE_HELPER_IMAGE_ID: sc.cfg.helperImageId },
          { journal: sc.journalError ? null : sc.journal });
      }
    } catch { /* runtime pin above still applies */ }
    if (!sc.journalError) {
      sc.journal.observation(previous ? 'helper-image-updated' : 'helper-image-loaded',
        { helperImageId: sc.cfg.helperImageId, previousHelperImageId: previous });
    }
  }
  return sc.cfg.helperImageId;
}

export async function reconcileOnStartup(sc) {
  const report = { at: nowISO(), steps: [] };
  const done = (needsOperator) => {
    sc.reconciled = true;
    sc.needsOperator = needsOperator;
    sc.reconcileReport = report;
    if (sc.orchestrator) {
      sc.orchestrator.reconciled = true;
      sc.orchestrator.needsOperator = needsOperator;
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

  const dangling = sc.journal.danglingIntents();
  if (dangling.length) {
    report.steps.push({ step: 'dangling-intents', count: dangling.length,
      actions: dangling.map((d) => ({ seq: d.seq, action: d.action, operationId: d.operationId })) });
    for (const d of dangling) {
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
      sc.journal.find((r) => r.kind === 'attestation-issued').length === 0) {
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

// Operator reconcile for a gate-present TERMINAL operation (live
// #35 e33781b: candidate rolled back, previous release healthy, but
// the gate file remained consistent-gated, sign-in refused, and
// bootstrap-promoted dead-ended on "gate file present"). The exit
// is evidence-bound, never a gate deletion:
//   - attestation valid, gateState 'set', no run in flight;
//   - fresh DB evidence for the attested/latest operation;
//   - journal terminal record and/or DB terminal state agree on a
//     conclusive outcome (promoted/rolled_back/failed/cancelled),
//     recording the journal outcome first if the DB row lagged;
//   - DB 'recovery' (rollback health/record failure) clears only
//     with operator ack + running commit == deployed/previous
//     truth, attesting operationState 'recovery' as the DB shows;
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
  if (att.gateState !== 'set') throw new Error(`attestation gateState ${att.gateState} with gate present is not consistent-gated; refusing`);
  if (body.sessionToken) {
    const me = await sc.engine.authMe(body.sessionToken);
    if (!(me.permissions || []).includes('update:admin'))
      throw new Error(`approver ${me.username} lacks update:admin`);
  }
  const records = sc.journal.records || [];
  const lastTerminal = [...records].reverse().find((r) => r.kind === 'terminal') || null;
  const operationId = body.operationId || att.operationId || lastTerminal?.operationId || null;
  if (!operationId) throw new Error('no operation bound to the gate; refusing');
  const journalTerminal = [...records].reverse().find(
    (r) => r.kind === 'terminal' && r.operationId === operationId) || null;
  const status = await (sc.engine.statusLive
    ? sc.engine.statusLive(operationId, 'none')
    : sc.engine.status(operationId, 'none')).catch(async () => {
    const ev = await sc.orchestrator.dbEvidence(operationId);
    return sc.engine.status(ev.operationId, ev.operationState);
  });
  const op = status.operation;
  if (!op || op.operationId !== operationId)
    throw new Error(`operation mismatch: ${op?.operationId} != ${operationId}`);
  const runningCommit = status.deployment?.commit || null;
  const deployedCommit = sc.orchestrator.latestDeployedCommit?.() ?? sc.adoption?.deployedCommit ?? null;
  const conclusive = ['promoted', 'rolled_back', 'failed', 'cancelled'];
  let operationState = op.state;
  if (!conclusive.includes(operationState) && operationState !== 'recovery') {
    // DB row lagged the journal terminal (recordOutcome failed):
    // record the journaled conclusive outcome, then re-evidence.
    if (journalTerminal && conclusive.includes(journalTerminal.outcome)) {
      await sc.engine.recordOutcome(operationId, journalTerminal.outcome, operationState,
        journalTerminal.reason || null);
      operationState = journalTerminal.outcome;
    } else {
      throw new Error(`operation ${operationId} is ${operationState} (non-terminal) with no conclusive journal terminal; refusing to clear the gate`);
    }
  }
  if (journalTerminal && conclusive.includes(operationState) &&
      journalTerminal.outcome !== operationState) {
    throw new Error(`journal terminal ${journalTerminal.outcome} disagrees with database state ${operationState}; refusing`);
  }
  // Running-release proof for the outcome being attested.
  const expectedRunning = operationState === 'promoted' ? op.candidateCommit : deployedCommit;
  if (expectedRunning && runningCommit && runningCommit !== expectedRunning) {
    throw new Error(`running deployment commit ${runningCommit} != expected ${expectedRunning} for ${operationState}; refusing to clear the gate`);
  }
  sc.journal.append('operator-acknowledge', {
    action: 'reconcile-terminal-gate', operationId, operationState,
    runningCommit, deployedCommit,
    journalOutcome: journalTerminal?.outcome ?? null,
    reason: journalTerminal?.reason ?? null,
  });
  const cleared = await sc.gate.operatorReconcileClear({
    acknowledge: true, operationId, operationState,
    allowRecoveryState: operationState === 'recovery',
    dbEvidenceProvider: () => sc.orchestrator.dbEvidence(operationId),
    healthEvidence: { runningCommit, deployedCommit, via: 'operator-reconcile-terminal-gate' },
  });
  sc.needsOperator = false;
  if (sc.orchestrator) sc.orchestrator.needsOperator = false;
  // Reset managed env ungated + recreate app: a previous release
  // started MOLECULE_START_MAINTENANCE=1 keeps refusing sign-in
  // after gate clear until recreated with =0. Best-effort after
  // the clear; failure is returned, never re-gates.
  let ungatedRestart = { ok: true };
  try {
    if (sc.cfg?.projectDirectory && runningCommit) {
      updateEnvCas(envFilePath(sc.cfg), {
        MOLECULE_IMAGE: commitTag(runningCommit), MOLECULE_START_MAINTENANCE: '0',
      }, { journal: sc.journal, operationId });
    }
    if (sc.compose?.upService) await sc.compose.upService();
  } catch (e) {
    ungatedRestart = { ok: false, reason: e.message };
    sc.journal.observation('terminal-gate-ungated-restart-failed', { operationId, error: e.message });
  }
  let engineGate = null;
  try {
    const after = await sc.engine.status(operationId, operationState);
    const gate = after.deployment?.gate;
    if (gate) engineGate = { decision: gate.decision, gated: gate.gated,
      gatePresent: gate.gatePresent, reasons: gate.reasons };
  } catch { /* diagnostic only; gate already cleared */ }
  return { cleared: true, reconciledTerminalGate: true, operationId, operationState,
    candidateCommit: op.candidateCommit ?? null, runningCommit,
    reason: journalTerminal?.reason ?? null,
    attestationSeq: cleared.attestationB.attestationSeq,
    ungatedRestart, engineGate };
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
  const att = sc.gate.readAttestation();
  if (!att) throw new Error('no valid attestation; refusing');
  if (body.sessionToken) {
    const me = await sc.engine.authMe(body.sessionToken);
    if (!(me.permissions || []).includes('update:admin'))
      throw new Error(`approver ${me.username} lacks update:admin`);
  }
  // reattestOnly without an operationId targets the attested
  // terminal operation — NOT the latest operation, which may be a
  // later failed GUI attempt (live 2026-12-07).
  const targetOperationId = body.operationId || (body.reattestOnly ? att.operationId : null);
  const status = await (sc.engine.statusLive
    ? sc.engine.statusLive(targetOperationId, 'none')
    : sc.engine.status(targetOperationId, 'none')).catch(async () => {
    // expectedState 'none' may mismatch; retry with the live state
    // discovered via helper evidence.
    const ev = await sc.orchestrator.dbEvidence(targetOperationId);
    return sc.engine.status(ev.operationId, ev.operationState);
  });
  const op = status.operation;
  if (!op) throw new Error('no update operation in database');
  if (targetOperationId && op.operationId !== targetOperationId)
    throw new Error(`operation mismatch: ${op.operationId} != ${targetOperationId}`);
  const candidateCommit = body.candidateCommit || op.candidateCommit;
  if (!candidateCommit || op.candidateCommit !== candidateCommit)
    throw new Error(`candidate mismatch: operation candidate ${op.candidateCommit} != ${candidateCommit}`);
  const runningCommit = status.deployment?.commit;
  // Gate-absent terminal failed/rolled_back/cancelled (live #35
  // 2026-12-07 op 0d2bbee1 candidate 047175b, running 7b384d2):
  // the gate was already cleared by terminal-gate reconcile, but
  // the attestation binds an older operation than the DB latest,
  // so the engine stays gated-inconsistent and refuses sign-in.
  // This is NOT a promotion to attest — the candidate never
  // deployed. Re-attest the deployed running release against the
  // latest terminal operation on fresh DB evidence, with the
  // same running-release proof reconcileTerminalGate requires
  // (running == deployed truth; journal terminal must agree).
  if (['failed', 'rolled_back', 'cancelled'].includes(op.state)) {
    if (sc.orchestrator.runningOperationId)
      throw new Error(`operation ${sc.orchestrator.runningOperationId} still running; refusing terminal re-attestation`);
    if (!runningCommit) throw new Error('no running deployment commit in signed status; refusing');
    const deployedCommit = sc.orchestrator.latestDeployedCommit?.()
      ?? sc.adoption?.deployedCommit ?? null;
    if (deployedCommit && runningCommit !== deployedCommit)
      throw new Error(`running deployment commit ${runningCommit} != deployed ${deployedCommit} for ${op.state}; refusing to re-attest deployed`);
    if (!deployedCommit && runningCommit === candidateCommit)
      throw new Error(`running deployment commit ${runningCommit} is the ${op.state} candidate; refusing to re-attest deployed`);
    const journalTerminal = [...(sc.journal.records || [])].reverse().find(
      (r) => r.kind === 'terminal' && r.operationId === op.operationId) || null;
    if (journalTerminal && journalTerminal.outcome !== op.state)
      throw new Error(`journal terminal ${journalTerminal.outcome} disagrees with database state ${op.state}; refusing`);
    const ev = await sc.orchestrator.dbEvidence(op.operationId);
    if (ev.operationId !== op.operationId || ev.operationState !== op.state || !ev.operationTerminal)
      throw new Error(`fresh DB evidence is not terminal ${op.state}: ${JSON.stringify(ev)}`);
    sc.journal.append('operator-acknowledge', {
      action: 'reattest-terminal-deployed', operationId: op.operationId,
      operationState: op.state, candidateCommit, runningCommit, deployedCommit,
      reason: journalTerminal?.reason ?? null,
    });
    let repoAdvance = null;
    if (sc.orchestrator.advanceRepoVolume)
      repoAdvance = await sc.orchestrator.advanceRepoVolume(op.operationId, runningCommit);
    const issued = sc.gate.issue({
      operationId: op.operationId, operationState: op.state,
      operationTerminal: true, dbOperationEvidence: ev, gateState: 'absent',
    });
    sc.needsOperator = false;
    if (sc.orchestrator) sc.orchestrator.needsOperator = false;
    let engineGate = null;
    try {
      const after = await sc.engine.status(op.operationId, op.state);
      const gate = after.deployment?.gate;
      if (gate) engineGate = { decision: gate.decision, gated: gate.gated,
        gatePresent: gate.gatePresent, reasons: gate.reasons };
    } catch { /* diagnostic only; attestation already issued */ }
    return { promoted: false, cleared: true, reconciledTerminalGate: true,
      reattestedTerminalDeployed: true, operationId: op.operationId,
      operationState: op.state, candidateCommit, runningCommit, deployedCommit,
      reason: journalTerminal?.reason ?? null,
      attestationSeq: issued.attestationSeq, schemaVersion: ev.schemaVersion,
      repoAdvance, engineGate };
  }
  // reattestOnly: the terminal promoted operation is already recorded
  // and a newer engine image was manually promoted over it (the
  // running engine predated a gate-evaluate fix, so re-attestation
  // alone could not ungate it — live 2026-12-07, candidate 72aff1f).
  // Fresh attestation binds the terminal operation + fresh DB
  // evidence (schema/instance/latest); running-commit equality is
  // the one check that cannot hold here, and evaluate() never
  // required it. Every other proof (gate absent, marker, journal,
  // terminal evidence below) still applies.
  if (!body.reattestOnly && runningCommit !== candidateCommit)
    throw new Error(`running deployment commit ${runningCommit} != candidate ${candidateCommit}; refusing to attest a promotion that is not running`);
  if (body.reattestOnly && op.state !== 'promoted')
    throw new Error(`reattestOnly requires a promoted operation; operation is ${op.state}`);
  let state = op.state;
  if (state !== 'promoted') {
    if (['rolled_back', 'recovery', 'failed', 'cancelled'].includes(state))
      throw new Error(`operation is terminal ${state}; refusing`);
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
    runningCommit: runningCommit ?? null, runningImageId,
  });
  // Advance the repo volume to the running commit so the next
  // update.prepare manifests previousCommit == deployed (a stale
  // repo HEAD made manifest.previousCommit disagree with the
  // independently verified deployed commit at provenance).
  let repoAdvance = null;
  if (runningCommit && sc.orchestrator.advanceRepoVolume) {
    repoAdvance = await sc.orchestrator.advanceRepoVolume(op.operationId, runningCommit);
  }
  const ev = await sc.orchestrator.dbEvidence(op.operationId);
  if (ev.operationId !== op.operationId || ev.operationState !== 'promoted' || !ev.operationTerminal)
    throw new Error(`fresh DB evidence is not terminal promoted: ${JSON.stringify(ev)}`);
  const issued = sc.gate.issue({
    operationId: op.operationId, operationState: 'promoted',
    operationTerminal: true, dbOperationEvidence: ev, gateState: 'absent',
  });
  sc.needsOperator = false;
  if (sc.orchestrator) sc.orchestrator.needsOperator = false;
  // Report the engine's own gate decision after issuance: a running
  // engine predating a gate-evaluate fix stays gated-inconsistent
  // despite a valid absent attestation, and the operator tool must
  // see the reasons instead of declaring recovery complete.
  let engineGate = null;
  try {
    const after = await sc.engine.status(op.operationId, 'promoted');
    const gate = after.deployment?.gate;
    if (gate) engineGate = { decision: gate.decision, gated: gate.gated,
      gatePresent: gate.gatePresent, reasons: gate.reasons };
  } catch { /* gate report is diagnostic; attestation already issued */ }
  return { promoted: true, operationId: op.operationId, candidateCommit,
    runningCommit: runningCommit ?? null,
    attestationSeq: issued.attestationSeq, schemaVersion: ev.schemaVersion,
    repoAdvance, engineGate };
}

export function statusReport(sc) {
  const records = sc.journal?.records || [];
  const lastOf = (pred) => [...records].reverse().find(pred) || null;
  const executeFailure = lastOf((r) => r.kind === 'observation' && r.action === 'execute-failure')
    || lastOf((r) => r.kind === 'terminal' && ['failed', 'rolled_back', 'recovery'].includes(r.outcome));
  const repoAdvanceFailed = lastOf((r) => r.kind === 'observation' && r.action === 'repo-volume-advance-failed');
  const deployedCommit = sc.orchestrator?.latestDeployedCommit?.()
    ?? sc.adoption?.deployedCommit ?? null;
  return {
    adopted: !!sc.adoption,
    reconciled: sc.reconciled,
    needsOperator: sc.needsOperator,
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
    stage: sc.orchestrator?.liveLog?.stage ?? sc.orchestrator?.opState ?? sc.orchestrator?.stage ?? null,
    // Live progress for the Updates panel: bounded scrubbed log
    // tail + stage, polled while a run executes (#35).
    logTail: sc.orchestrator?.liveLog ? sc.orchestrator.liveLog.snapshot().lines : [],
    logOperationId: sc.orchestrator?.liveLog?.operationId ?? null,
    approval: sc.approvals?.latest?.() ?? null,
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
          if (!sc.gate) return send(res, 503, { error: 'not adopted' });
          const result = await sc.gate.operatorReconcileClear({
            acknowledge: body.acknowledge === true,
            operationId: body.operationId,
            operationState: body.operationState,
            dbEvidenceProvider: () => sc.orchestrator.dbEvidence(body.operationId),
          });
          sc.needsOperator = false;
          if (sc.orchestrator) sc.orchestrator.needsOperator = false;
          return send(res, 200, { cleared: true, attestationSeq: result.attestationB.attestationSeq });
        }
        case '/operator/reconcile-terminal-gate': {
          const result = await reconcileTerminalGate(sc, body);
          return send(res, 200, result);
        }
        case '/operator/bootstrap-promoted': {
          const result = await bootstrapPromoted(sc, body);
          return send(res, 200, result);
        }
        case '/operator/acknowledge-breach': {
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

export async function main(env = process.env) {
  const cfg = loadConfig(env);
  for (const dir of [cfg.keysDir, cfg.journalDir, cfg.backupsDir, cfg.controlDir, cfg.buildDir]) {
    fs.mkdirSync(dir, { recursive: true });
  }
  const sc = buildSidecar(cfg);
  await ensureHelperImage(sc).catch((e) =>
    console.error(JSON.stringify({ msg: 'helper image load failed', error: e.message })));
  const report = await reconcileOnStartup(sc);
  console.log(JSON.stringify({ msg: 'updater reconciliation', needsOperator: sc.needsOperator, report }));
  const server = createHttpServer(sc);
  await new Promise((resolve) => server.listen(cfg.httpPort, cfg.httpHost, resolve));
  console.log(JSON.stringify({ msg: 'updater listening (internal only)', host: cfg.httpHost, port: cfg.httpPort }));
  return { sc, server };
}

if (import.meta.url === `file://${process.argv[1]}`) {
  main().catch((e) => {
    console.error(JSON.stringify({ msg: 'updater fatal', error: e.message }));
    process.exit(1);
  });
}
