// D4 handover sequence orchestration. Every externally visible
// action is journaled intent-before / outcome-after (D6). All
// collaborators are injected interfaces (docker, compose, engine,
// gate, approvals, retention) so the sequence is testable with fakes
// and never fakes Docker success itself.
import fs from 'node:fs';
import path from 'node:path';
import { canonicalJSON, sha256hex, nowISO, atomicWriteFile } from './canonical.mjs';
import { buildSnapshot, checkDrift, composeFilesReferenceManagedVar, runArgv } from './compose.mjs';
import { updateEnvCas, parseManaged } from './envfile.mjs';
import { freshCloneAndVerify, deployedCommitFromRecords } from './provenance.mjs';
import { commitTag, aliasTag } from './retention.mjs';
import { verifyBackupFile } from './backup.mjs';
import { envFilePath, snapshotFile } from './config.mjs';
import { isTerminal } from './attestation.mjs';
import { statusLive } from './engine-rpc.mjs';
import { LiveLog } from './livelog.mjs';

const sleepDefault = (ms) => new Promise((r) => setTimeout(r, ms));

// Engine update.handover success shape is {released:true,
// runningNodes:0, releasedInstances:n} (rust update::handover).
// The sidecar originally waited for drained/ready/handoverComplete
// — fields the engine never sends — so every GUI update polled
// handover until the drain timeout and never promoted (live
// 2026-12-07 fede384: candidate staged, dozens of handover polls,
// no promotion). Accept the real shape; keep the legacy flags as
// compat for any engine that sends them.
export function isHandoverComplete(h) {
  if (!h || h.error) return false;
  if (h.released === true && (h.runningNodes === 0 || h.runningNodes === undefined)) return true;
  return h.drained === true || h.ready === true || h.handoverComplete === true;
}
// Surface WHY health failed (live #35 e33781b: candidate rolled
// back, GUI/journal only said generic failure; the failing layer
// detail was in the health report nobody surfaced).
export function healthFailureReason(report, httpOk = null) {
  if (!report) return 'no health report (engine unreachable)';
  if (report.error) return `health RPC error: ${report.error}`;
  const failed = (report.layers || []).filter((l) => l.passed === false);
  const parts = failed.map((l) => `${l.name}: ${l.detail || 'failed'}`);
  if (report.passed === true && httpOk === false) {
    parts.push('application: HTTP /health not answering ok');
  }
  return parts.length ? parts.join('; ') : 'health report not passed (no failing layer detail)';
}
export function handoverWaitReason(h) {
  if (!h) return 'no handover response';
  if (h.error) return `handover error: ${h.error}`;
  if (h.reason) return h.reason;
  if (typeof h.runningNodes === 'number' && h.runningNodes > 0) {
    return `${h.runningNodes} workflow node(s) still actively executing`;
  }
  return `handover not complete: ${JSON.stringify(h).slice(0, 300)}`;
}

export class UpdateOrchestrator {
  constructor({
    cfg, journal, keys, docker, compose, engine, gate, approvals, retention,
    identity, adoption, clock = () => new Date(), sleep = sleepDefault,
    statfsFn = null, fetchHealth = null, provenanceFn = freshCloneAndVerify,
    backupVerifyFn = verifyBackupFile, runner = runArgv,
  }) {
    Object.assign(this, {
      cfg, journal, keys, docker, compose, engine, gate, approvals, retention,
      identity, adoption, clock, sleep, provenanceFn, backupVerifyFn, runner,
    });
    this.statfsFn = statfsFn || ((p) => fs.statfsSync(p));
    this.fetchHealth = fetchHealth || (async () => {
      const res = await fetch(cfg.appHealthUrl, { signal: AbortSignal.timeout(5000) });
      return res.ok;
    });
    this.runningOperationId = null;
    this.reconciled = false;
    this.needsOperator = false;
    this.reconcileReport = null;
    this.lastResult = null;
    this.opState = null;
    // Bounded scrubbed live log tail for GUI progress (#35).
    this.liveLog = new LiveLog();
  }

  // Intent/outcome wrapper for every external action.
  async act(action, operationId, params, fn) {
    const intent = this.journal.intent(action, { operationId, ...params });
    try {
      const result = await fn(intent);
      this.journal.outcome(action, {
        operationId, intentSeq: intent.seq,
        result: summarize(result),
      });
      return result;
    } catch (e) {
      this.journal.outcome(action, {
        operationId, intentSeq: intent.seq, error: e.message,
      });
      throw e;
    }
  }

  async dbEvidence(operationId) {
    try {
      const status = await statusLive(this.engine, operationId, this.opState || 'none');
      const op = status.operation || status;
      return {
        operationId: op.operationId ?? operationId,
        operationState: op.state,
        operationTerminal: isTerminal(op.state),
        schemaVersion: op.schemaVersion ?? status.deployment?.schemaVersion ?? status.schemaVersion ?? null,
        instanceId: status.deployment?.instanceId ?? op.instanceId ?? null,
        source: 'signed-status',
        observedAt: nowISO(this.clock()),
      };
    } catch (e) {
      // App stopped / engine unreachable: trusted-helper read-only
      // evidence (--db-operation-evidence), never unverified state.
      if (!this.cfg.helperImageId) throw e;
      const run = await this.helperOneOff(operationId, 'db-evidence-read', {
        cmd: ['--db-operation-evidence', '/data/molecule.db'],
        mounts: [{ Type: 'volume', Source: this.cfg.dataVolumeName, Target: '/data', ReadOnly: true }],
      });
      if (run.exitCode !== 0) {
        const tail = String(run.logs || '').trim().split('\n').slice(-5).join(' | ').slice(0, 1000);
        throw new Error(`db evidence helper exit ${run.exitCode} (volume ${this.cfg.dataVolumeName}:/data ro, user 10002:10003; engine status: ${e.message})${tail ? `: ${tail}` : ' (no helper output)'}`);
      }
      const ev = JSON.parse(run.logs.trim().split('\n').pop());
      return {
        operationId: ev.operationId ?? null,
        operationState: ev.operationState,
        operationTerminal: !!ev.operationTerminal,
        schemaVersion: ev.schemaVersion ?? null,
        instanceId: ev.instanceId,
        source: 'helper-readonly',
        observedAt: ev.observedAt || nowISO(this.clock()),
      };
    }
  }

  terminalJournalOutcome(operationId) {
    return this.journal.last((r) => r.kind === 'terminal' && r.operationId === operationId);
  }

  // Idempotent acceptance (D2 item 5). Acceptance (approval
  // consumption + run-accepted) is journaled before responding.
  async acceptRun(operationId, { wait = false } = {}) {
    if (this.runningOperationId === operationId) {
      return { accepted: true, operationId, alreadyRunning: true };
    }
    if (this.runningOperationId) {
      throw new Error(`operation ${this.runningOperationId} already running`);
    }
    if (!this.reconciled) throw new Error('sidecar not reconciled; refusing new runs (D6)');
    if (this.needsOperator) throw new Error('operator reconciliation required; refusing new runs');
    const terminal = this.terminalJournalOutcome(operationId);
    if (terminal) {
      const err = new Error(`operation ${operationId} is terminal (${terminal.outcome})`);
      err.terminalState = terminal.outcome;
      throw err;
    }
    const status = await statusLive(this.engine, operationId, 'verifying');
    const op = status.operation || status;
    if (op.state !== 'verifying' || !op.manifest) {
      const err = new Error(`operation ${operationId} is ${op.state}${op.manifest ? '' : ' without manifest'}; refusing run — check for updates again to prepare a fresh operation`);
      if (isTerminal(op.state)) err.terminalState = op.state;
      throw err;
    }
    const approval = this.approvals.findValid(operationId, op.candidateCommit);
    if (!approval) throw new Error('no valid unexpired unconsumed sidecar-witnessed approval for this operation/candidate');
    this.approvals.consume(approval);
    this.journal.append('run-accepted', {
      operationId, candidateCommit: op.candidateCommit,
      approver: approval.approver, approvalId: approval.approvalId,
    });
    this.runningOperationId = operationId;
    this.liveLog.begin(operationId);
    this.liveLog.push(`update accepted for candidate ${op.candidateCommit}`);
    const done = this.execute(operationId, op, approval)
      .then((result) => { this.lastResult = result; return result; })
      .catch((e) => {
        this.lastResult = { operationId, outcome: 'error', error: e.message };
        return this.lastResult;
      })
      .finally(() => { this.runningOperationId = null; });
    if (wait) await done;
    return { accepted: true, operationId, alreadyRunning: false };
  }

  async setStage(operationId, stage, { tolerantOrder = false } = {}) {
    try {
      const r = await this.act('set-stage', operationId, { stage },
        () => this.engine.setStage(operationId, stage, this.opState));
      this.opState = stage;
      this.liveLog.setStage(stage);
      return r;
    } catch (e) {
      // Existing engine state order is verifying->building->preflight;
      // plan D4 names preflight before building. Tolerate either order
      // for those two stages only, journaled, never silently.
      if (tolerantOrder && /cannot move|transition/i.test(e.message)) {
        this.journal.observation('stage-order-tolerated', { operationId, stage, error: e.message });
        return null;
      }
      throw e;
    }
  }

  // buildRequired: a candidate build still has to happen, so the
  // daemon filesystem must hold the new image plus layer cache
  // (imageSize * layerCacheFactor) on top of headroom. Once the
  // candidate image exists (built or reused) nothing else writes
  // image-sized data — backup + journal + recreate fit in headroom
  // — so demanding another 2x image post-build fails updates whose
  // build just consumed the cache space (live #35: free 1.08G,
  // need 3.7G, candidate already staged).
  diskPreflight({ currentImageSize, phase, buildRequired = true }) {
    const cfg = this.cfg;
    if (!fs.existsSync(cfg.sentinelDir)) {
      throw new Error('daemon-filesystem sentinel mount absent; disk preflight refuses rather than measuring the wrong filesystem');
    }
    const free = (p) => {
      const s = this.statfsFn(p);
      return Number(s.bavail) * Number(s.bsize);
    };
    const checks = [
      { fs: 'daemon', path: cfg.sentinelDir,
        need: (buildRequired ? currentImageSize * cfg.layerCacheFactor : 0) + cfg.headroomBytes },
      { fs: 'build', path: path.dirname(cfg.buildDir), need: cfg.headroomBytes },
      { fs: 'backups', path: cfg.backupsDir, need: cfg.headroomBytes },
      { fs: 'journal', path: cfg.journalDir, need: cfg.headroomBytes },
    ].map((c) => ({ ...c, freeBytes: free(c.path) }));
    const insufficient = checks.filter((c) => c.freeBytes < c.need);
    this.journal.observation('disk-preflight', { phase, buildRequired, checks });
    if (insufficient.length) {
      throw new Error(`insufficient disk space (${phase}): ` +
        insufficient.map((c) => `${c.fs} free=${c.freeBytes} need=${c.need}`).join('; '));
    }
    return checks;
  }

  // Disk preflight with one builder-cache prune retry: stale cache
  // from earlier builds (or the candidate build itself) is the
  // usual reason free space is short, and pruning it never touches
  // tagged images/volumes. Prune failure is journaled, then the
  // original insufficiency stands.
  async diskPreflightWithPruneRetry(operationId, opts) {
    try {
      return this.diskPreflight(opts);
    } catch (e) {
      if (!/insufficient disk space/.test(e.message)
          || typeof this.docker.pruneBuildCache !== 'function') throw e;
      try {
        const pruned = await this.act('builder-cache-prune', operationId,
          { phase: opts.phase }, () => this.docker.pruneBuildCache());
        this.journal.observation('builder-cache-pruned', {
          operationId, phase: opts.phase,
          spaceReclaimed: pruned?.SpaceReclaimed ?? null,
        });
      } catch (pruneErr) {
        this.journal.observation('builder-cache-prune-failed', {
          operationId, phase: opts.phase, error: pruneErr.message,
        });
        throw e;
      }
      return this.diskPreflight(opts);
    }
  }

  // Reuse an already-built candidate image (e.g. staged by a prior
  // attempt that failed after the build) instead of rebuilding:
  // exact commit tag + revision label must equal the candidate.
  // Anything else (absent, unlabelled, label mismatch) rebuilds.
  async existingCandidateImage(candidateCommit) {
    const tag = commitTag(candidateCommit);
    const image = await this.docker.inspectImage(tag);
    if (!image) return { reuse: false, tag, reason: 'absent' };
    const label = image.Config?.Labels?.['org.opencontainers.image.revision'] || null;
    if (label !== candidateCommit) {
      return { reuse: false, tag, imageId: image.Id, reason: `revision label ${label} != candidate` };
    }
    return { reuse: true, tag, imageId: image.Id, image };
  }

  async helperOneOff(operationId, action, { cmd, mounts = [], labels = {}, entrypoint = null }) {
    if (!this.cfg.helperImageId) throw new Error('helper image ID not pinned (adoption incomplete)');
    return this.act(action, operationId, { cmd, mounts: mounts.map((m) => `${m.Source}:${m.Target}:${m.ReadOnly ? 'ro' : 'rw'}`) },
      () => this.docker.runHelper({
        helperImageId: this.cfg.helperImageId, cmd, mounts,
        labels: { 'molecule.update.operation': operationId, ...labels }, entrypoint,
        onCreated: async (containerId) => {
          this.journal.observation('helper-container-created', { operationId, action, containerId });
        },
      }));
  }

  async execute(operationId, op, approval) {
    const cfg = this.cfg;
    const candidateCommit = op.candidateCommit;
    const manifest = op.manifest;
    this.opState = op.state;
    let phase = 'verify';
    let deployed = null;      // {commit, imageId, imageSize}
    let candidateImageId = null;
    let backup = null;        // verified backup record
    let gateSet = false;
    let candidateStarted = false;
    let gateObservedUnset = false;
    let lastHealth = null;
    try {
      // ---- Step 1: provenance + snapshot/drift -------------------
      const appContainer = await this.docker.findAppContainer(cfg.projectName, cfg.service);
      if (!appContainer) throw new Error('app container not found; refusing');
      const runningImageId = appContainer.Image;
      const runningImage = await this.docker.inspectImage(runningImageId);
      const label = runningImage?.Config?.Labels?.['org.opencontainers.image.revision'] || null;
      const deployedCommit = deployedCommitFromRecords({
        containerImageLabel: label,
        journalDeployedCommit: this.latestDeployedCommit(),
        journalDeployedImageId: this.latestDeployedImageId(),
        runningImageId,
      });
      deployed = { commit: deployedCommit, imageId: runningImageId, imageSize: runningImage?.Size || 0 };

      const rendered = await this.act('compose-config-render', operationId, {},
        () => this.compose.renderConfig());
      const fileContents = cfg.composeFiles.map((f) => fs.existsSync(f) ? fs.readFileSync(f, 'utf8') : null);
      if (cfg.composeFiles.length && !composeFilesReferenceManagedVar(fileContents)) {
        throw new Error('rendered service does not reference ${MOLECULE_IMAGE}; adapter fails closed');
      }
      const snapshot = buildSnapshot({
        driver: this.compose, renderedConfig: rendered,
        managedEnv: parseManaged(fs.existsSync(envFilePath(cfg)) ? fs.readFileSync(envFilePath(cfg), 'utf8') : ''),
        deployedImageRef: commitTag(deployedCommit), deployedImageId: runningImageId,
        snapshotKey: this.keys.snapshotKey, operationId,
      });
      atomicWriteFile(snapshotFile(cfg, operationId), canonicalJSON(snapshot.envelope) + '\n', 0o600);
      this.journal.append('compose-snapshot', {
        operationId, ciphertextHash: snapshot.ciphertextHash,
        renderedConfigHash: snapshot.renderedConfigHash, fileHashes: snapshot.fileHashes,
        deployedImageId: runningImageId, candidateCommit, approver: approval.approver,
      });
      const drift = checkDrift({ renderedConfig: rendered }, rendered);
      if (drift.drift) throw new Error('compose definition drift at snapshot time');

      const provenance = await this.act('provenance-verify', operationId,
        { candidateCommit, deployedCommit },
        () => this.provenanceFn({
          buildDir: path.join(cfg.buildDir, 'checkout'),
          candidateCommit, deployedCommit, manifest, tag: op.tag || null, env: cfg.env,
        }));
      this.journal.observation('provenance-verified', { operationId, ...provenance });

      // Retention breaches block preflight (D5).
      const breaches = await this.retention.verifyRetained();
      const blocking = breaches.filter((b) =>
        b.consequence === 'gated-recovery' || b.consequence === 'tag-drift' ||
        (b.consequence === 'breach-ack-required' && !this.retention.breachAcknowledged(b.imageId)));
      if (breaches.length) await this.retention.journalBreaches(breaches, operationId);
      if (blocking.length) {
        throw new Error('retention breach blocks run: ' + blocking.map((b) => `${b.role}:${b.imageId}:${b.consequence}`).join(', '));
      }

      // ---- Step 2: pre-build disk preflight ----------------------
      // A candidate image staged by an earlier attempt (exact tag +
      // revision label) is reused, not rebuilt: no build means no
      // image-sized disk demand in either preflight.
      phase = 'preflight';
      await this.setStage(operationId, 'preflight', { tolerantOrder: true });
      const existing = await this.existingCandidateImage(candidateCommit);
      this.journal.observation('candidate-image-reuse-check', {
        operationId, candidateCommit, tag: existing.tag,
        reused: existing.reuse, imageId: existing.imageId || null,
        ...(existing.reuse ? {} : { reason: existing.reason }),
      });
      await this.diskPreflightWithPruneRetry(operationId, {
        currentImageSize: deployed.imageSize, phase: 'pre-build',
        buildRequired: !existing.reuse,
      });

      // ---- Step 3: clone already done; build candidate -----------
      phase = 'building';
      await this.setStage(operationId, 'building', { tolerantOrder: true });
      let candidateImage;
      if (existing.reuse) {
        candidateImageId = existing.imageId;
        candidateImage = existing.image;
      } else {
        const build = await this.act('image-build', operationId,
          { candidateCommit, tag: commitTag(candidateCommit) },
          () => this.compose.buildCandidate({
            checkoutDir: path.join(cfg.buildDir, 'checkout'),
            candidateCommit, version: manifest.version, timeoutMs: cfg.buildTimeoutMs,
            onLine: (line) => this.liveLog.push(line),
          }));
        candidateImageId = await this.docker.imageIdOf(build.tag);
        if (!candidateImageId) throw new Error(`built image ${build.tag} not found by tag after build`);
        candidateImage = await this.docker.inspectImage(candidateImageId);
        const builtLabel = candidateImage?.Config?.Labels?.['org.opencontainers.image.revision'];
        if (builtLabel && builtLabel !== candidateCommit) {
          throw new Error(`built image revision label ${builtLabel} != candidate ${candidateCommit}`);
        }
      }
      await this.retention.moveAlias('staged', candidateImageId, operationId);
      this.liveLog.push(existing.reuse
        ? 'candidate image reused (already staged); skipping build'
        : `candidate image built: ${commitTag(candidateCommit)}`);
      this.journal.observation('candidate-built', {
        operationId, candidateImageId, tag: commitTag(candidateCommit),
        reused: existing.reuse,
        // Bounded scrubbed build-output tail, journaled once at
        // build end (live lines stream via status, not per-line
        // journal records).
        logTail: this.liveLog.snapshot().lines,
      });

      // ---- Step 4: post-build preflight --------------------------
      // Candidate exists now: remaining writes are backup/journal,
      // covered by headroom. If even that is short, prune builder
      // cache (the build's own cache) and re-check once.
      phase = 'post-build-preflight';
      await this.setStage(operationId, 'preflight', { tolerantOrder: true });
      await this.diskPreflightWithPruneRetry(operationId, {
        currentImageSize: candidateImage?.Size || deployed.imageSize,
        phase: 'post-build', buildRequired: false,
      });
      await this.retention.moveAlias('previous', deployed.imageId, operationId);
      const graceDeadline = new Date(this.clock().getTime() + 365 * 24 * 3600 * 1000).toISOString();
      await this.retention.recordRetained({
        imageId: deployed.imageId, role: 'rollback', deadlineISO: graceDeadline, operationId,
      });
      await this.retention.recordRetained({
        imageId: candidateImageId, role: 'staged', deadlineISO: graceDeadline, operationId,
      });
      this.journal.observation('env-snapshot', {
        operationId,
        managed: parseManaged(fs.existsSync(envFilePath(cfg)) ? fs.readFileSync(envFilePath(cfg), 'utf8') : ''),
      });

      // ---- Step 5: maintenance + drain, durably gated ------------
      phase = 'maintenance';
      const drainDeadline = new Date(this.clock().getTime() + cfg.drainTimeoutMs);
      this.journal.observation('drain-deadline', { operationId, deadline: drainDeadline.toISOString() });
      await this.act('gate-set-maintenance', operationId, {}, async () => {
        await this.gate.setGate({
          operationId, cause: 'maintenance', operationState: 'maintenance',
          dbOperationEvidence: await this.dbEvidence(operationId),
          beginMaintenance: async () => {
            await this.engine.beginMaintenance(operationId, this.opState);
            this.opState = 'maintenance';
          },
        });
        gateSet = true;
      });
      this.liveLog.setStage('maintenance');
      this.liveLog.push('maintenance gate set; draining engine (handover)…');
      let drained = false;
      let handoverAttempts = 0;
      let lastHandover = null;
      let lastWaitReason = null;
      while (this.clock() < drainDeadline) {
        handoverAttempts++;
        const h = await this.engine.handover(operationId).catch((e) => ({ error: e.message }));
        lastHandover = h;
        if (isHandoverComplete(h)) { drained = true; break; }
        const reason = handoverWaitReason(h);
        // Surface why we are waiting (GUI live log) on first poll,
        // on reason change, and periodically — never silently poll
        // for the whole drain timeout again.
        if (reason !== lastWaitReason || handoverAttempts % 15 === 0) {
          this.liveLog.push(`waiting for drain (attempt ${handoverAttempts}): ${reason}`);
        }
        lastWaitReason = reason;
        await this.sleep(cfg.pollMs);
      }
      if (drained) {
        this.journal.observation('handover-drained', {
          operationId, attempts: handoverAttempts, result: lastHandover,
        });
        this.liveLog.push(`engine drained after ${handoverAttempts} handover poll(s); stopping old container…`);
      }
      if (!drained) {
        // Deferred: record failed, verify old healthy, clear gate.
        const reason = `drain timeout after ${handoverAttempts} handover poll(s); last: ${handoverWaitReason(lastHandover)}; update deferred`;
        this.liveLog.push(`failed during maintenance: ${reason}`);
        this.journal.observation('handover-drain-timeout', {
          operationId, attempts: handoverAttempts, lastHandover, reason,
        });
        await this.engine.recordOutcome(operationId, 'failed', this.opState, reason);
        this.journal.append('terminal', { operationId, outcome: 'failed', reason });
        await this.clearGateTerminal(operationId, 'failed', { oldEngineHealthy: true });
        return { operationId, outcome: 'failed', reason };
      }

      // ---- Step 6: stop old, confirm exit ------------------------
      phase = 'stop-old';
      await this.verifyLifecycleRefs(operationId, deployed, candidateImageId);
      await this.act('compose-stop', operationId, { service: cfg.service },
        () => this.compose.stopService(30));
      await this.confirmAppExited(operationId);

      // ---- Step 7: verified backup via trusted helper ------------
      phase = 'backup';
      const backupName = `backup-${operationId}.db`;
      const backupPath = path.join(cfg.backupsDir, backupName);
      const backupRun = await this.helperOneOff(operationId, 'backup-create', {
        cmd: ['--backup-db', '/data/molecule.db', `/backups/${backupName}`],
        mounts: [
          { Type: 'volume', Source: cfg.dataVolumeName, Target: '/data', ReadOnly: true },
          { Type: 'volume', Source: cfg.backupsVolumeName, Target: '/backups', ReadOnly: false },
        ],
      });
      if (backupRun.exitCode !== 0) {
        // Q-2 quiesced-copy WAL fallback: RO WAL access may not permit
        // Backup API incorporation. Old engine exited + gate set means
        // db+wal are static; helper copies both and backs up from copy.
        this.journal.append('observation', { operationId, action: 'backup-fallback',
          reason: `direct RO backup exit ${backupRun.exitCode}; quiesced-copy fallback` });
        const fb = await this.helperOneOff(operationId, 'backup-create-fallback', {
          entrypoint: ['node'],
          cmd: ['/opt/updater/backup-fallback.mjs', '/data/molecule.db', `/backups/${backupName}`],
          mounts: [
            { Type: 'volume', Source: cfg.dataVolumeName, Target: '/data', ReadOnly: true },
            { Type: 'volume', Source: cfg.backupsVolumeName, Target: '/backups', ReadOnly: false },
          ],
        });
        if (fb.exitCode !== 0) throw new Error(`backup helper exit ${backupRun.exitCode}: ${(backupRun.logs || '').slice(-300)}; fallback exit ${fb.exitCode}: ${fb.logs.slice(-500)}`);
      }
      backup = await this.act('backup-verify', operationId, { backupName },
        () => this.backupVerifyFn(backupPath, { sqliteBin: cfg.sqliteBin }));
      this.journal.append('backup-verified', {
        operationId, backupName, sha256: backup.sha256, size: backup.size,
        schemaVersion: backup.schemaVersion, sourceImageId: deployed.imageId,
      });

      // ---- Step 8: start candidate -------------------------------
      phase = 'candidate-start';
      const healthDeadline = new Date(this.clock().getTime() +
        (manifest.longStartup ? 120000 : 60000));
      this.journal.observation('health-deadline', {
        operationId, deadline: healthDeadline.toISOString(), longStartup: !!manifest.longStartup,
      });
      await this.act('env-set-candidate', operationId, {}, async () =>
        updateEnvCas(envFilePath(cfg), {
          MOLECULE_IMAGE: commitTag(candidateCommit), MOLECULE_START_MAINTENANCE: '1',
        }, { journal: this.journal, operationId }));
      await this.verifyLifecycleRefs(operationId, deployed, candidateImageId);
      await this.act('compose-up-candidate', operationId, { service: cfg.service },
        () => this.compose.upService());
      candidateStarted = true;
      const candidateContainer = await this.docker.findAppContainer(cfg.projectName, cfg.service);
      if (candidateContainer) {
        await this.docker.assertSoleDataWriter(cfg.dataVolumeName, candidateContainer.Id);
        this.journal.observation('candidate-container', {
          operationId, containerId: candidateContainer.Id, imageId: candidateContainer.Image,
        });
        if (candidateContainer.Image !== candidateImageId) {
          throw new Error(`candidate container image ${candidateContainer.Image} != built ${candidateImageId}`);
        }
      }
      await this.setStage(operationId, 'migrating', { tolerantOrder: true });

      // ---- Step 9: health gate -----------------------------------
      phase = 'health';
      const health = await this.pollHealth(operationId, candidateCommit, healthDeadline);
      lastHealth = health.report;
      if (!health.passed) {
        return await this.rollback({
          operationId, op, deployed, candidateImageId, backup,
          lastHealth, gateObservedUnset: health.gateObservedUnset,
          reason: health.reason,
        });
      }

      // ---- Step 10: provisional -> final promotion ---------------
      phase = 'promotion';
      await this.act('env-clear-maintenance', operationId, {}, async () =>
        updateEnvCas(envFilePath(cfg), { MOLECULE_START_MAINTENANCE: '0' },
          { journal: this.journal, operationId }));
      await this.act('compose-recreate-promoted', operationId, { service: cfg.service },
        () => this.compose.upService());
      const finalDeadline = new Date(this.clock().getTime() +
        (manifest.longStartup ? 120000 : 60000));
      const finalHealth = await this.pollHealth(operationId, candidateCommit, finalDeadline);
      lastHealth = finalHealth.report;
      if (!finalHealth.passed) {
        return await this.rollback({
          operationId, op, deployed, candidateImageId, backup,
          lastHealth, gateObservedUnset: finalHealth.gateObservedUnset,
          reason: `post-recreate health failed: ${finalHealth.reason}`,
        });
      }
      await this.engine.recordOutcome(operationId, 'promoted', this.opState);
      this.opState = 'promoted';
      this.journal.append('terminal', {
        operationId, outcome: 'promoted', candidateCommit, candidateImageId,
        deployedCommit, deployedImageId: deployed.imageId,
        healthEvidence: summarize(lastHealth),
      });
      await this.clearGateTerminal(operationId, 'promoted', summarize(lastHealth));
      gateSet = false;
      // Aliases + retention clocks from final health pass.
      const finalAt = this.clock();
      await this.retention.moveAlias('current', candidateImageId, operationId);
      await this.retention.moveAlias('previous', deployed.imageId, operationId);
      await this.retention.moveAlias('staged', candidateImageId, operationId);
      await this.retention.recordRetained({
        imageId: candidateImageId, role: 'current',
        deadlineISO: new Date(finalAt.getTime() + 365 * 24 * 3600 * 1000).toISOString(), operationId,
      });
      await this.retention.recordRetained({
        imageId: deployed.imageId, role: 'rollback',
        deadlineISO: new Date(finalAt.getTime() + 5 * 60 * 1000).toISOString(), operationId,
      });
      await this.deletePriorBackup(operationId);
      await this.advanceRepoVolume(operationId, candidateCommit);
      this.journal.observation('final-steady-state', {
        operationId, currentImageId: candidateImageId, previousImageId: deployed.imageId,
        graceDeadline: new Date(finalAt.getTime() + 5 * 60 * 1000).toISOString(),
      });
      return { operationId, outcome: 'promoted', candidateCommit, candidateImageId };
    } catch (e) {
      this.liveLog.push(`failed during ${phase}: ${e.message}`);
      this.journal.observation('execute-failure', { operationId, phase, error: e.message, logTail: this.liveLog.snapshot().lines });
      // Failure handling by phase: before gate, old container
      // untouched, record failed. After candidate start, rollback
      // decision path. Between gate and candidate, restart previous
      // gated, record failed, clear gate after health.
      if (candidateStarted && backup) {
        // A terminal journal record already exists (e.g. gate clear
        // threw after rolled_back/promoted was recorded): never
        // re-enter rollback against a terminal operation — that
        // stops the healthy previous release and strands the gate.
        // Operator terminal-gate reconcile is the exit.
        const terminal = this.terminalJournalOutcome(operationId);
        if (terminal) {
          this.needsOperator = this.gate.gatePresent();
          this.journal.observation('terminal-gate-reconcile-required', {
            operationId, outcome: terminal.outcome, phase, error: e.message,
            gatePresent: this.gate.gatePresent(),
          });
          return { operationId, outcome: terminal.outcome, reason: terminal.reason || e.message,
            error: e.message, gatePresent: this.gate.gatePresent() };
        }
        try {
          return await this.rollback({
            operationId, op, deployed, candidateImageId, backup,
            lastHealth, gateObservedUnset, reason: e.message,
          });
        } catch (rbErr) {
          this.needsOperator = true;
          return { operationId, outcome: 'recovery', error: `${e.message}; rollback: ${rbErr.message}` };
        }
      }
      if (gateSet) {
        try {
          await this.act('compose-up-previous-recovery', operationId, {},
            () => this.compose.upService()).catch(() => {});
          await this.engine.recordOutcome(operationId, 'failed', this.opState, e.message).catch(() => {});
          this.journal.append('terminal', { operationId, outcome: 'failed', reason: e.message, phase });
          await this.clearGateTerminal(operationId, 'failed');
        } catch (clearErr) {
          this.needsOperator = true;
          this.journal.observation('gate-clear-failed', { operationId, error: clearErr.message });
          return { operationId, outcome: 'recovery', error: e.message };
        }
        return { operationId, outcome: 'failed', error: e.message, phase };
      }
      await this.engine.recordOutcome(operationId, 'failed', this.opState, e.message).catch(() => {});
      this.journal.append('terminal', { operationId, outcome: 'failed', reason: e.message, phase });
      return { operationId, outcome: 'failed', error: e.message, phase };
    }
  }

  async pollHealth(operationId, candidateCommit, deadline) {
    let gateObservedUnset = false;
    let report = null;
    let httpOk = null;
    while (this.clock() <= deadline) {
      if (!this.gate.gatePresent()) gateObservedUnset = true;
      try {
        report = await this.engine.health(operationId, candidateCommit, this.opState);
        if (this.opState === 'migrating') this.opState = 'validating';
        httpOk = await this.fetchHealth().catch(() => false);
        if (report.passed === true && httpOk) {
          return { passed: true, report, gateObservedUnset };
        }
        // passed-but-HTTP-down or layer failure: keep polling until
        // deadline (startup may still be settling), reason retained.
      } catch (e) {
        report = { passed: false, error: e.message };
        httpOk = null;
      }
      const container = await this.docker.findAppContainer(this.cfg.projectName, this.cfg.service).catch(() => null);
      if (container && container.State && container.State.Running === false &&
          container.State.Status === 'exited') {
        return { passed: false, report, gateObservedUnset,
          reason: `container exited before health passed; last health: ${healthFailureReason(report, httpOk)}` };
      }
      await this.sleep(this.cfg.pollMs);
    }
    return { passed: false, report, gateObservedUnset,
      reason: `health deadline expired; last health: ${healthFailureReason(report, httpOk)}` };
  }

  // Clear the gate after a conclusive terminal outcome, with one
  // operator-reconcile retry: a clear that throws before removal
  // (evidence/attestation) or after removal (gate absent, attestation
  // still set) must not strand a healthy rolled-back deployment
  // gated with sign-in refused (live #35 e33781b). The retry is the
  // documented fresh two-phase clear, never a gate deletion.
  async clearGateTerminal(operationId, operationState, healthEvidence = null) {
    try {
      return await this.gate.clearGate({
        operationId, operationState,
        dbEvidenceProvider: () => this.dbEvidence(operationId),
        healthEvidence,
      });
    } catch (e) {
      this.journal.observation('gate-clear-retry', {
        operationId, operationState, error: e.message,
      });
      this.liveLog.push(`gate clear failed (${e.message}); retrying via operator reconcile-clear…`);
      return this.gate.operatorReconcileClear({
        acknowledge: true, operationId, operationState,
        dbEvidenceProvider: () => this.dbEvidence(operationId),
        healthEvidence,
      });
    }
  }

  // ---- Step 11: rollback ------------------------------------------
  async rollback({ operationId, op, deployed, candidateImageId, backup, lastHealth, gateObservedUnset, reason }) {
    const cfg = this.cfg;
    const manifest = op.manifest;
    this.liveLog.setStage('rolling_back');
    this.liveLog.push(`candidate failed: ${reason}; rolling back to previous release…`);
    this.journal.observation('rollback-start', {
      operationId, reason, lastHealth: summarize(lastHealth),
      logTail: this.liveLog.snapshot().lines,
    });
    await this.setStage(operationId, 'rolling_back', { tolerantOrder: true }).catch(() => {});
    await this.act('compose-stop-candidate', operationId, {}, () => this.compose.stopService(30));
    await this.confirmAppExited(operationId);

    // Schema evidence.
    let candidateSchema = lastHealth?.schemaVersion ?? null;
    let schemaSource = candidateSchema !== null ? 'health-report' : null;
    if (candidateSchema === null) {
      try {
        const run = await this.helperOneOff(operationId, 'schema-read', {
          cmd: ['--db-schema-version', '/data/molecule.db'],
          mounts: [{ Type: 'volume', Source: cfg.dataVolumeName, Target: '/data', ReadOnly: true }],
        });
        const parsed = JSON.parse(run.logs.trim().split('\n').pop());
        candidateSchema = parsed.schemaVersion ?? parsed.version ?? Number(run.logs.trim());
        schemaSource = 'helper-readonly';
      } catch (e) {
        this.journal.observation('schema-evidence-unavailable', { operationId, error: e.message });
      }
    }
    const preSchema = manifest.maxRollbackSchema;
    let migrationFailed = false;
    if (candidateSchema === null || Number.isNaN(candidateSchema)) {
      // Assume migrated (conservative), never guess migrationFailed.
      candidateSchema = manifest.migrationRequired ? preSchema + 1 : preSchema;
      schemaSource = 'assumed-migrated';
    } else if (candidateSchema === preSchema) {
      migrationFailed = true; // per-migration atomicity model (D4 step 11)
    }
    const inputs = {
      candidateSchema,
      maxRollbackSchema: preSchema,
      candidateAcceptedWrites: !!gateObservedUnset,
      migrationFailed,
      verifiedBackupAvailable: !!backup,
    };
    this.journal.observation('rollback-evidence', { operationId, ...inputs, schemaSource });

    // Decision via trusted helper, no data mount, never candidate code.
    let decision;
    const decisionRun = await this.helperOneOff(operationId, 'rollback-decision', {
      cmd: ['--rollback-decision',
        '--candidate-schema', String(inputs.candidateSchema),
        '--max-rollback-schema', String(inputs.maxRollbackSchema),
        '--candidate-accepted-writes', String(inputs.candidateAcceptedWrites),
        '--migration-failed', String(inputs.migrationFailed),
        '--verified-backup-available', String(inputs.verifiedBackupAvailable),
        ...(manifest.rollbackRuleVersion != null
          ? ['--rule-version', String(manifest.rollbackRuleVersion)] : [])],
      mounts: [],
    });
    if (decisionRun.exitCode !== 0) throw new Error(`rollback-decision helper exit ${decisionRun.exitCode}`);
    const parsedDecision = JSON.parse(decisionRun.logs.trim().split('\n').pop());
    decision = parsedDecision.decision;
    this.journal.observation('rollback-decision', {
      operationId, inputs, decision, ruleVersion: parsedDecision.ruleVersion ?? null,
    });
    if (manifest.rollbackRuleVersion != null &&
        parsedDecision.ruleVersion !== manifest.rollbackRuleVersion) {
      decision = 'recovery';
      this.journal.observation('rollback-rule-version-mismatch', {
        operationId, manifestRuleVersion: manifest.rollbackRuleVersion,
        helperRuleVersion: parsedDecision.ruleVersion ?? null,
      });
    }

    if (decision === 'restore_backup_then_restart_previous') {
      // Re-verify backup before touching the live DB.
      const backupName = `backup-${operationId}.db`;
      await this.act('backup-reverify', operationId, { backupName },
        () => this.backupVerifyFn(path.join(cfg.backupsDir, backupName),
          { sqliteBin: cfg.sqliteBin, expectedHash: backup.sha256 }));
      const restoreRun = await this.helperOneOff(operationId, 'restore-backup', {
        entrypoint: ['node'],
        cmd: ['/opt/updater/restore.mjs',
          '--backup', `/backups/${backupName}`, '--data-dir', '/data',
          '--expected-sha256', backup.sha256, '--owner-uid', String(cfg.expectedEngineUid)],
        mounts: [
          { Type: 'volume', Source: cfg.dataVolumeName, Target: '/data', ReadOnly: false },
          { Type: 'volume', Source: cfg.backupsVolumeName, Target: '/backups', ReadOnly: true },
        ],
      });
      if (restoreRun.exitCode !== 0) throw new Error(`restore helper exit ${restoreRun.exitCode}: ${restoreRun.logs.slice(-500)}`);
      this.journal.observation('backup-restored', { operationId, backupSha256: backup.sha256 });
    }

    if (decision === 'restart_previous' || decision === 'restore_backup_then_restart_previous') {
      await this.act('env-set-previous', operationId, {}, async () =>
        updateEnvCas(envFilePath(cfg), {
          MOLECULE_IMAGE: commitTag(deployed.commit), MOLECULE_START_MAINTENANCE: '1',
        }, { journal: this.journal, operationId }));
      await this.docker.verifyTagResolvesTo(commitTag(deployed.commit), deployed.imageId)
        .catch(async () => {
          // Previous tag may not exist for adopted image: verify alias.
          await this.docker.verifyTagResolvesTo(aliasTag('previous'), deployed.imageId);
        });
      await this.act('compose-up-previous', operationId, {}, () => this.compose.upService());
      const deadline = new Date(this.clock().getTime() + 120000);
      const health = await this.pollHealth(operationId, deployed.commit, deadline);
      if (!health.passed) {
        const recoveryReason = `candidate failed: ${reason}; previous release failed health after rollback: ${health.reason}`;
        this.liveLog.push(`rollback recovery: ${recoveryReason}; gate stays set, operator reconcile required`);
        await this.engine.recordOutcome(operationId, 'recovery', this.opState,
          recoveryReason).catch(() => {});
        this.journal.append('terminal', { operationId, outcome: 'recovery', decision, reason: recoveryReason });
        this.needsOperator = true;
        return { operationId, outcome: 'recovery', decision, reason: recoveryReason };
      }
      if (decision === 'restore_backup_then_restart_previous') {
        await this.reconstructFromJournal(operationId, backup);
      }
      await this.engine.recordOutcome(operationId, 'rolled_back', this.opState, reason);
      this.opState = 'rolled_back';
      this.journal.append('terminal', { operationId, outcome: 'rolled_back', decision, reason });
      await this.clearGateTerminal(operationId, 'rolled_back', summarize(health.report));
      this.liveLog.push('rolled back; gate cleared, restarting previous release ungated…');
      // Previous was started MOLECULE_START_MAINTENANCE=1 for the
      // gated health check. Promotion clears that env + recreates;
      // rollback must too, or the next restart (and the running
      // engine's maintenance flag) refuses sign-in despite the
      // cleared gate. Best-effort after gate clear: failure is
      // journaled/surfaced, never re-gates a terminal rollback.
      let ungatedRestart = { ok: true };
      try {
        await this.act('env-clear-maintenance-rollback', operationId, {}, async () =>
          updateEnvCas(envFilePath(cfg), { MOLECULE_START_MAINTENANCE: '0' },
            { journal: this.journal, operationId }));
        await this.act('compose-recreate-previous-ungated', operationId, {},
          () => this.compose.upService());
        const ungatedDeadline = new Date(this.clock().getTime() + 120000);
        const ungatedHealth = await this.pollHealth(operationId, deployed.commit, ungatedDeadline);
        if (!ungatedHealth.passed) {
          ungatedRestart = { ok: false, reason: ungatedHealth.reason };
          this.journal.observation('rollback-ungated-restart-unhealthy', {
            operationId, reason: ungatedHealth.reason,
          });
          this.liveLog.push(`previous release ungated restart unhealthy: ${ungatedHealth.reason}`);
        }
      } catch (e) {
        ungatedRestart = { ok: false, reason: e.message };
        this.journal.observation('rollback-ungated-restart-failed', {
          operationId, error: e.message,
        });
        this.liveLog.push(`previous release ungated restart failed: ${e.message}`);
      }
      return { operationId, outcome: 'rolled_back', decision, reason, ungatedRestart };
    }

    // recovery: gate stays set, DB intact, operator required.
    this.liveLog.push(`rollback decision recovery (${decision}): ${reason}; gate stays set, operator reconcile required`);
    await this.engine.recordOutcome(operationId, 'recovery', this.opState, reason).catch(() => {});
    this.journal.append('terminal', { operationId, outcome: 'recovery', decision, reason });
    this.needsOperator = true;
    return { operationId, outcome: 'recovery', decision, reason };
  }

  // One signed reconstruction RPC; the engine owns the single
  // transaction (D6 correction 4). Payload: journal records for the
  // operation, hash of the sequence range as idempotency key.
  async reconstructFromJournal(operationId, backup) {
    const records = this.journal.forOperation(operationId);
    const rangeHash = sha256hex(canonicalJSON(records.map((r) => r.recordHash)));
    try {
      // Expected state is the restored row's pre-candidate state;
      // read it via evidence rather than assuming.
      let expectedState = this.opState || 'none';
      try { expectedState = (await this.dbEvidence(operationId)).operationState; } catch { /* keep */ }
      await this.act('audit-reconstruction', operationId, { rangeHash, records: records.length },
        () => this.engine.signedCall('update.reconstruct', {
          operationId, journalHash: rangeHash, journalRangeHash: rangeHash,
          restoredBackupHash: backup.sha256, finalState: 'rolled_back',
          auditEntries: records.map((r) => ({
            actor: 'system:update',
            action: r.action || r.kind,
            resource: operationId,
            result: r.error ? 'failure' : 'success',
            reason: `[reconstructed-from-journal] ${r.kind}${r.action ? ':' + r.action : ''} seq=${r.seq}`,
            timestamp: r.ts,
          })),
        }, { operationId, expectedState }));
    } catch (e) {
      this.journal.observation('reconstruction-failed', { operationId, error: e.message });
      throw e;
    }
  }

  async confirmAppExited(operationId) {
    const deadline = Date.now() + 60000;
    while (Date.now() < deadline) {
      const c = await this.docker.findAppContainer(this.cfg.projectName, this.cfg.service);
      if (!c || c.State?.Status === 'exited' || c.State?.Running === false) {
        await this.docker.assertSoleDataWriter(this.cfg.dataVolumeName, null);
        return;
      }
      await this.sleep(500);
    }
    throw new Error('app container did not exit after compose stop; gate stays set, DB untouched');
  }

  async verifyLifecycleRefs(operationId, deployed, candidateImageId) {
    // Tag->exact-ID verification + drift re-render before lifecycle.
    if (candidateImageId) {
      const candidateCommit = this.journal.last((r) => r.operationId === operationId && r.candidateCommit)?.candidateCommit;
      if (candidateCommit) await this.docker.verifyTagResolvesTo(commitTag(candidateCommit), candidateImageId);
    }
    await this.docker.verifyTagResolvesTo(aliasTag('previous'), deployed.imageId).catch((e) => {
      this.journal.observation('previous-alias-check', { operationId, error: e.message });
    });
    const rendered = await this.compose.renderConfig();
    const snap = this.journal.last((r) => r.kind === 'compose-snapshot' && r.operationId === operationId);
    if (snap && sha256hex(rendered) !== snap.renderedConfigHash) {
      // Managed .env changes alter the render; normalize those away.
      const drift = checkDrift({ renderedConfig: rendered }, rendered);
      if (drift.drift) throw new Error('compose definition drift before lifecycle action');
      this.journal.observation('render-changed-managed-only', { operationId });
    }
  }

  // Deployed truth, latest journal record wins: an orchestrator
  // promotion (terminal promoted) OR an operator bootstrap
  // re-attestation over a manually promoted newer engine
  // (operator-acknowledge bootstrap-promoted with runningCommit —
  // live 2026-12-07: 7b384d2 manually promoted over terminal
  // 72aff1f; without this the next GUI run refused provenance
  // because the image label disagreed with the stale terminal).
  latestDeployedRecord() {
    let deployed = null;
    for (const r of this.journal.records || []) {
      if (r.kind === 'terminal' && r.outcome === 'promoted' && r.candidateCommit) {
        deployed = { commit: r.candidateCommit, imageId: r.candidateImageId || null };
      } else if (r.kind === 'operator-acknowledge' && r.action === 'bootstrap-promoted' && r.runningCommit) {
        deployed = { commit: r.runningCommit, imageId: r.runningImageId || null };
      }
    }
    return deployed;
  }
  latestDeployedCommit() {
    return this.latestDeployedRecord()?.commit || this.adoption?.deployedCommit || null;
  }
  latestDeployedImageId() {
    const rec = this.latestDeployedRecord();
    if (rec) return rec.imageId;
    return this.adoption?.deployedImageId || null;
  }

  async deletePriorBackup(operationId) {
    // Verified backup deleted after the NEXT successful final
    // promotion (D5/D7): remove backups of earlier operations.
    const priors = this.journal.find((r) => r.kind === 'backup-verified' && r.operationId !== operationId);
    for (const p of priors) {
      const file = path.join(this.cfg.backupsDir, p.backupName);
      if (!fs.existsSync(file)) continue;
      await this.act('backup-delete-prior', operationId, { backupName: p.backupName }, async () => {
        fs.unlinkSync(file);
        return { deleted: p.backupName };
      });
    }
  }

  async advanceRepoVolume(operationId, candidateCommit) {
    // Advance the shared /repo checkout to the deployed commit so
    // the next prepare's repo HEAD agrees with deployed truth.
    // Failure is RETURNED + journaled, never swallowed silently
    // (live 2026-12-07: advance after reattest seq5 did not take,
    // repo stayed 78b3a62, next manifest previousCommit stale and
    // nobody could see why). Callers surface the result.
    try {
      const result = await this.act('repo-volume-advance', operationId, { candidateCommit }, async () => {
        // /repo volume root is root-owned, sidecar is its own UID:
        // scope safe.directory to the repo volume (dubious ownership).
        // core.sharedRepository=group + group-writable .git so the
        // engine UID (group molecule-rpc) can fetch into the shared
        // checkout the sidecar seeded/advanced.
        const safe = `safe.directory=${this.cfg.repoDir}`;
        const git = (args, timeoutMs) => this.runner(
          ['git', '-c', safe, '-c', 'core.sharedRepository=group', ...args],
          { cwd: this.cfg.repoDir, timeoutMs });
        const fetched = await git(['fetch', 'origin', 'main'], 300000);
        if (fetched.code !== 0) {
          throw new Error(`repo fetch failed (${fetched.code}): ${(fetched.stderr || fetched.stdout || '').slice(0, 500)}`);
        }
        const r = await git(['checkout', '--detach', candidateCommit], 60000);
        if (r.code !== 0) {
          throw new Error(`repo checkout ${candidateCommit} failed (${r.code}): ${(r.stderr || r.stdout || '').slice(0, 500)}`);
        }
        const head = await git(['rev-parse', 'HEAD'], 60000);
        const headCommit = (head.stdout || '').trim();
        if (head.code !== 0 || headCommit !== candidateCommit) {
          throw new Error(`repo HEAD ${headCommit || '(unreadable)'} != advanced commit ${candidateCommit}`);
        }
        // Group-writable .git for engine fetch (best-effort: the
        // sidecar owns the seeded tree; failure is reported in the
        // result, not hidden, but does not undo a verified HEAD).
        const chmod = await this.runner(['chmod', '-R', 'g+rwX', path.join(this.cfg.repoDir, '.git')],
          { cwd: this.cfg.repoDir, timeoutMs: 120000 }).catch((e) => ({ code: 1, stderr: e.message }));
        return { advancedTo: candidateCommit, head: headCommit,
          groupWritable: chmod.code === 0,
          ...(chmod.code === 0 ? {} : { groupWritableError: (chmod.stderr || '').slice(0, 300) }) };
      });
      return { ok: true, ...result };
    } catch (e) {
      this.journal.observation('repo-volume-advance-failed', { operationId, candidateCommit, error: e.message });
      return { ok: false, candidateCommit, error: e.message };
    }
  }
}

function summarize(result) {
  if (result === null || result === undefined) return null;
  if (typeof result !== 'object') return result;
  const out = {};
  for (const [k, v] of Object.entries(result)) {
    if (typeof v === 'string' && v.length > 500) out[k] = v.slice(0, 500) + '...';
    else if (typeof v === 'object' && v !== null) out[k] = Array.isArray(v) ? `[${v.length} items]` : '{...}';
    else out[k] = v;
  }
  return out;
}
