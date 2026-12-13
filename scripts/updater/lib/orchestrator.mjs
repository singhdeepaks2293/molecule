// D4 handover sequence orchestration. Every externally visible
// action is journaled intent-before / outcome-after (D6). All
// collaborators are injected interfaces (docker, compose, engine,
// gate, approvals, retention) so the sequence is testable with fakes
// and never fakes Docker success itself.
import fs from 'node:fs';
import path from 'node:path';
import { canonicalJSON, sha256hex, nowISO, atomicWriteFile } from './canonical.mjs';
import { buildSnapshot, checkDrift, composeFilesReferenceManagedVar, openSnapshot, normalizedRenderedHash, runArgv } from './compose.mjs';
import { updateEnvCas, parseManaged, unmanagedHash, probeEnvWrite } from './envfile.mjs';
import { freshCloneAndVerify, deployedCommitFromRecords } from './provenance.mjs';
import { commitTag, aliasTag, IMAGE_REPO } from './retention.mjs';
import { verifyBackupFile, safeBackupPath, assertRegularBackupFile, BACKUP_FILE_MODE } from './backup.mjs';
import { randomBytes } from 'node:crypto';
import { envFilePath, snapshotFile } from './config.mjs';
import { isTerminal } from './attestation.mjs';
import { statusLive, parseExpectedStateMismatch } from './engine-rpc.mjs';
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
// Candidate compose-up returns when the container starts, but the
// engine inside binds /rpc/engine.sock seconds later (entrypoint
// privilege drop + DB open/migrate). The first signed RPC after
// candidate start (set-stage migrating) therefore races socket
// creation: live #35 0be49657 compose-up + sole-writer passed, then
// peercred connect ENOENT rolled back a healthy candidate and
// restored the backup. ENOENT/ECONNREFUSED from the peercred
// connect is transient startup, never a candidate verdict; retry
// bounded by the health deadline / container exit. Any other RPC
// error (auth, state, peer uid) is conclusive and never retried.
export function isTransientEngineSocketError(e) {
  return /peercred: connect failed: \[Errno (2|111)\]|connect (ENOENT|ECONNREFUSED)|No such file or directory|Connection refused/i
    .test(e?.message || '');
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

export function imageEnvCommit(image) {
  for (const entry of image?.Config?.Env || []) {
    if (entry.startsWith('MOLECULE_COMMIT=')) return entry.slice('MOLECULE_COMMIT='.length);
  }
  return null;
}

// Candidate runtime contract (DeepSeek E2E audit A8): the app
// entrypoint starts as root and setpriv-drops per child, chowning
// /rpc, /repo, /app/data and chmod-ing after chown (needs FOWNER).
// A candidate image with a non-root USER, a different entrypoint,
// or a rendered service whose cap_add lost SETUID/SETGID/CHOWN/
// FOWNER/KILL only fails at candidate start/health — after gate,
// drain and old-stop. Verify post-build, refuse pre-gate.
export const REQUIRED_APP_CAPS = Object.freeze(['SETUID', 'SETGID', 'CHOWN', 'FOWNER', 'KILL']);
export function candidateContractVerdict({ image, rendered, service = 'molecule-web' }) {
  const problems = [];
  const user = image?.Config?.User ?? '';
  if (user && !['root', '0', '0:0', 'root:root'].includes(String(user).trim()))
    problems.push(`candidate image Config.User=${user} != root/empty (entrypoint must start as root to drop privileges)`);
  const entrypoint = image?.Config?.Entrypoint || null;
  const entryText = Array.isArray(entrypoint) ? entrypoint.join(' ') : String(entrypoint || '');
  if (!entryText.includes('scripts/entrypoint.mjs'))
    problems.push(`candidate image Entrypoint=${entryText || '(none)'} does not run scripts/entrypoint.mjs`);
  const caps = renderedServiceCapAdd(rendered, service);
  if (caps === null) {
    problems.push(`rendered compose has no cap_add for service ${service}`);
  } else {
    const missing = REQUIRED_APP_CAPS.filter((c) => !caps.includes(c));
    if (missing.length)
      problems.push(`rendered cap_add for ${service} missing ${missing.join(', ')} (has ${caps.join(', ') || 'none'})`);
  }
  return { ok: problems.length === 0, problems, user: user || null,
    entrypoint: entryText || null, capAdd: caps };
}

// Extract cap_add entries for one service from `compose config`
// YAML (inline flow list or block list). Returns null when the
// service or its cap_add is absent — never guesses.
export function renderedServiceCapAdd(rendered, service = 'molecule-web') {
  if (!rendered || typeof rendered !== 'string') return null;
  const lines = rendered.split('\n');
  let inServices = false, inService = false, serviceIndent = null;
  for (let i = 0; i < lines.length; i++) {
    const line = lines[i];
    if (/^services:\s*$/.test(line)) { inServices = true; continue; }
    if (!inServices) continue;
    const svc = line.match(/^(\s+)([A-Za-z0-9_.-]+):\s*$/);
    if (svc && (serviceIndent === null || svc[1].length <= serviceIndent)) {
      serviceIndent = svc[1].length;
      inService = svc[2] === service;
      continue;
    }
    if (!inService) continue;
    const inline = line.match(/^\s+cap_add:\s*\[(.*)\]\s*$/);
    if (inline) {
      return inline[1].split(',').map((c) => c.trim().replace(/^['"]|['"]$/g, '').toUpperCase()).filter(Boolean);
    }
    const block = line.match(/^(\s+)cap_add:\s*$/);
    if (block) {
      const caps = [];
      for (let j = i + 1; j < lines.length; j++) {
        const item = lines[j].match(/^\s+-\s*['"]?([A-Za-z_]+)['"]?\s*$/);
        if (!item) break;
        caps.push(item[1].toUpperCase());
      }
      return caps;
    }
  }
  return null;
}

// .env verdict: exact operator uid, rpc gid, mode 0640, and the
// sidecar can read the file + write the DIRECTORY (CAS renames a
// temp over it; file W_OK is neither needed nor present at 0640
// group-read). Other-readable (0644) or any other owner refuses:
// .env may carry operator secrets and widening it is never a fix.
export function envReadableVerdict({ uid, gid, mode }, operatorUid = null, rpcGid = 10003, sidecarUid = 10003) {
  const m = mode & 0o777;
  const exactOperator = Number.isSafeInteger(operatorUid) && operatorUid >= 0 &&
    operatorUid !== sidecarUid && uid === operatorUid && gid === rpcGid && m === 0o640;
  return { hostReadable: exactOperator, exactOperator, operatorUid, uid, gid, mode: m };
}

// Backups-volume contract: real directory (never symlink), gid
// 10003, mode 2770 (setgid so artifacts inherit rpc group), owner
// sidecar or helper. Anything else — other-writable, foreign gid,
// no setgid, owner-only helper dir the sidecar cannot traverse —
// refuses or is repaired before any gate/stop.
export function backupsWritableVerdict({ uid, gid, mode, isDirectory = true, isSymbolicLink = false },
    { rpcGid = 10003, helperUid = 10002, sidecarUid = 10003 } = {}) {
  const m = mode & 0o7777;
  const helperWritable = !!isDirectory && !isSymbolicLink &&
    gid === rpcGid && m === 0o2770 && (uid === helperUid || uid === sidecarUid);
  return { helperWritable, uid, gid, mode: m };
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
    this.needsOperatorCause = null;
    this.reconcileReport = null;
    this.lastResult = null;
    this.opState = null;
    this.rollbackInFlight = new Map(); // operationId -> Promise (reentrancy guard)
    // Bounded scrubbed live log tail for GUI progress (#35).
    this.liveLog = new LiveLog();
  }

  // Candidate health gets the full 180s deadline (#80: health
  // expired at 60s under a busy daemon/engine, stranding a
  // healthy promotion in operator recovery). longStartup keeps at
  // least its old 120s; the configured budget wins when larger.
  healthDeadline(longStartup = false) {
    const budget = Math.max(this.cfg.healthTimeoutMs ?? 180000,
      longStartup ? 120000 : 0);
    return new Date(this.clock().getTime() + budget);
  }

  // Final health — post-recreate (promoted container) and
  // post-ungate verification — gets a 300s floor (#80 P1: 180s
  // still left too little room when the recreate/ungate restart
  // landed on a busy daemon/engine, and expiring here strands an
  // already-promoted release in rollback/operator recovery). A
  // larger configured budget still wins. Candidate health stays
  // on healthDeadline (180s/longStartup) so a genuinely unhealthy
  // candidate still fails fast enough to roll back.
  finalHealthDeadline() {
    const budget = Math.max(this.cfg.healthTimeoutMs ?? 180000, 300000);
    return new Date(this.clock().getTime() + budget);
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
      if (operationId !== null && operationId !== undefined &&
          op.operationId !== operationId) {
        const err = new Error(`db evidence operation ${op.operationId ?? '(missing)'} != requested ${operationId}; refusing mismatched evidence`);
        err.evidenceMismatch = true; // refusal, not unavailability: no helper fallback
        throw err;
      }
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
      if (e.evidenceMismatch) throw e;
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
      if (operationId !== null && operationId !== undefined &&
          ev.operationId !== operationId) {
        throw new Error(`db evidence helper operation ${ev.operationId ?? '(missing)'} != requested ${operationId}; refusing mismatched evidence`);
      }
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

  // Idempotent acceptance (D2 item 5). The running slot is reserved
  // SYNCHRONOUSLY, before any await: two concurrent acceptRun calls
  // cannot both pass the running check (same operation gets
  // alreadyRunning, a different one is refused). A validation
  // failure releases only this call's own reservation. Acceptance
  // claims the building stage BEFORE execute/provenance and consumes
  // the approval only after that claim succeeds, so a refused claim
  // never burns the single-use approval and a claimed operation
  // cannot be re-accepted as verifying. A present gate refuses new
  // runs outright (gated recovery is operator territory).
  async acceptRun(operationId, { wait = false } = {}) {
    if (this.runningOperationId === operationId) {
      return { accepted: true, operationId, alreadyRunning: true };
    }
    if (this.runningOperationId) {
      throw new Error(`operation ${this.runningOperationId} already running`);
    }
    this.runningOperationId = operationId; // synchronous reservation
    let executeStarted = false;
    try {
      if (!this.reconciled) throw new Error('sidecar not reconciled; refusing new runs (D6)');
      if (this.needsOperator) throw new Error(`operator reconciliation required; refusing new runs${this.needsOperatorCause ? `: ${this.needsOperatorCause}` : ''}`);
      if (this.gate?.gatePresent?.()) {
        throw new Error('update gate is present; refusing new runs until gated recovery/operator reconcile clears it');
      }
      const terminal = this.terminalJournalOutcome(operationId);
      if (terminal) {
        const err = new Error(`operation ${operationId} is terminal (${terminal.outcome})`);
        err.terminalState = terminal.outcome;
        throw err;
      }
      const status = await statusLive(this.engine, operationId, 'verifying');
      const op = status.operation || status;
      if (op.operationId && op.operationId !== operationId) {
        throw new Error(`status operation ${op.operationId} != requested ${operationId}; refusing run`);
      }
      if (op.state !== 'verifying' || !op.manifest) {
        const err = new Error(`operation ${operationId} is ${op.state}${op.manifest ? '' : ' without manifest'}; refusing run — check for updates again to prepare a fresh operation`);
        if (isTerminal(op.state)) err.terminalState = op.state;
        throw err;
      }
      if (op.manifest.commit && op.manifest.commit !== op.candidateCommit) {
        throw new Error(`manifest commit ${op.manifest.commit} != candidate ${op.candidateCommit}; refusing run`);
      }
      const approval = this.approvals.findValid(operationId, op.candidateCommit);
      if (!approval) throw new Error('no valid unexpired unconsumed sidecar-witnessed approval for this operation/candidate');
      // Approval binds previousCommit + manifest at witness time;
      // both must still match live truth at acceptance, or the
      // approval was for a different deployment/manifest.
      const livePrevious = status.deployment?.commit || op.previousCommit || null;
      if (approval.previousCommit && livePrevious &&
          approval.previousCommit !== livePrevious) {
        throw new Error(`approval previousCommit ${approval.previousCommit} != live deployed ${livePrevious}; refusing run — approve again`);
      }
      if (approval.manifestHash &&
          approval.manifestHash !== sha256hex(canonicalJSON(op.manifest))) {
        throw new Error('approval manifestHash does not match operation manifest; refusing run — approve again');
      }
      // Claim building before provenance/execute; consume only after.
      // Any failure after the claim attempt (stage transition landed
      // but consume/journal threw, or vice versa) must terminalize
      // the operation: a fresh nonterminal 'building' row with no
      // executor strands sign-in (attestation/latest mismatch) and
      // blocks every later prepare until it goes stale.
      this.opState = 'verifying';
      try {
        await this.setStage(operationId, 'building');
        op.state = 'building';
        this.approvals.consume(approval);
        this.journal.append('run-accepted', {
          operationId, candidateCommit: op.candidateCommit,
          approver: approval.approver, approvalId: approval.approvalId,
        });
      } catch (claimErr) {
        let recorded = false;
        for (const expected of ['building', 'verifying']) {
          try {
            await this.engine.recordOutcome(operationId, 'failed', expected,
              `acceptance claim failed: ${claimErr.message}`);
            recorded = true; break;
          } catch { /* try next expected state */ }
        }
        if (recorded) {
          this.opState = 'failed';
          this.journal.append('terminal', { operationId, outcome: 'failed',
            reason: `acceptance claim failed: ${claimErr.message}` });
        } else {
          this.needsOperator = true;
          this.journal.observation('accept-claim-stranded', {
            operationId, error: claimErr.message,
            note: 'claim may have landed but outcome could not be recorded; operator reconcile required',
          });
        }
        throw claimErr;
      }
      this.liveLog.begin(operationId);
      this.liveLog.push(`update accepted for candidate ${op.candidateCommit}`);
      executeStarted = true;
      const done = this.execute(operationId, op, approval)
        .then((result) => { this.lastResult = result; return result; })
        .catch((e) => {
          this.lastResult = { operationId, outcome: 'error', error: e.message };
          return this.lastResult;
        })
        .finally(() => {
          // Release only our own reservation, never a successor's.
          if (this.runningOperationId === operationId) this.runningOperationId = null;
        });
      if (wait) await done;
      return { accepted: true, operationId, alreadyRunning: false };
    } catch (e) {
      if (!executeStarted && this.runningOperationId === operationId) {
        this.runningOperationId = null;
      }
      throw e;
    }
  }

  async setStage(operationId, stage, { tolerantOrder = false, timeoutMs = undefined } = {}) {
    try {
      const r = await this.act('set-stage', operationId, { stage },
        () => this.engine.setStage(operationId, stage, this.opState, null,
          timeoutMs === undefined ? {} : { timeoutMs }));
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

  // setStage with bounded wait for the engine socket to appear
  // after a container (re)start. Each attempt is journaled by
  // act() intent/outcome; retries additionally journal an
  // engine-socket-wait observation. Fails only on a non-transient
  // error, the expected container exiting, maxAttempts, or the
  // deadline — never on the first ENOENT.
  async setStageWaitingForEngine(operationId, stage, {
    deadline, containerId = null, tolerantOrder = false, maxAttempts = null,
  } = {}) {
    const cap = maxAttempts ?? this.cfg.engineSocketMaxAttempts ?? 60;
    let attempt = 0;
    for (;;) {
      attempt++;
      try {
        const remainingMs = deadline ? deadline.getTime() - this.clock().getTime() : null;
        const attemptTimeoutMs = remainingMs === null ? undefined
          : Math.max(1000, Math.min(30000, remainingMs));
        const r = await this.setStage(operationId, stage,
          { tolerantOrder, timeoutMs: attemptTimeoutMs });
        if (attempt > 1) {
          this.journal.observation('engine-socket-ready', {
            operationId, stage, attempts: attempt,
          });
          this.liveLog.push(`engine socket ready after ${attempt} attempts; stage ${stage} recorded`);
        }
        return r;
      } catch (e) {
        e.attempts = attempt;
        if (!isTransientEngineSocketError(e)) throw e;
        if (containerId) {
          const c = await this.docker.findAppContainer(
            this.cfg.projectName, this.cfg.service).catch(() => null);
          if (c && c.Id === containerId && c.State?.Running === false &&
              c.State?.Status === 'exited') {
            const err = new Error(`container ${containerId} exited while waiting for engine socket (stage ${stage}, attempt ${attempt}): ${e.message}`);
            err.attempts = attempt; throw err;
          }
        }
        const remaining = deadline ? deadline.getTime() - this.clock().getTime() : 0;
        if (attempt >= cap || remaining <= 0) {
          const err = new Error(`engine socket not ready for stage ${stage} after ${attempt} attempt(s)${deadline ? ` by deadline ${deadline.toISOString()}` : ''}: ${e.message}`);
          err.attempts = attempt; throw err;
        }
        this.journal.observation('engine-socket-wait', {
          operationId, stage, attempt, error: e.message,
          deadline: deadline?.toISOString() ?? null,
        });
        await this.sleep(Math.min(this.cfg.pollMs ?? 2000, remaining));
      }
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
  diskPreflight({ currentImageSize, phase, buildRequired = true, backupBytes = 0 }) {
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
      // Backup is DB-sized, not headroom-sized: size it explicitly.
      { fs: 'backups', path: cfg.backupsDir, need: cfg.headroomBytes + backupBytes },
      { fs: 'journal', path: cfg.journalDir, need: cfg.headroomBytes },
    ].map((c) => ({ ...c, freeBytes: free(c.path) }));
    const insufficient = checks.filter((c) => c.freeBytes < c.need);
    this.journal.observation('disk-preflight', { phase, buildRequired, backupBytes, checks });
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

  // Backup sizing from the RO data mount when visible: db + wal
  // (+10% slack). Unknown (mount absent) = 0, headroom still applies;
  // never invent a size.
  async estimateBackupBytes(operationId) {
    // Helper-measured: sidecar RO mount cannot stat the 0600
    // engine DB inside its 0700 dir, and a guessed 0 under-sizes
    // disk preflight. Helper failure refuses before build/gate.
    const run = await this.helperOneOff(operationId, 'db-size-probe', {
      entrypoint: ['node'],
      cmd: ['/opt/updater/db-size.mjs', '/data/molecule.db'],
      mounts: [{ Type: 'volume', Source: this.cfg.dataVolumeName, Target: '/data', ReadOnly: true }],
    });
    if (run.exitCode !== 0) {
      throw new Error(`db size helper exit ${run.exitCode}: ${String(run.logs || '').slice(-500)}; refusing before build`);
    }
    const parsed = JSON.parse(String(run.logs).trim().split('\n').pop());
    if (!Number.isSafeInteger(parsed.totalBytes) || parsed.totalBytes < 0) {
      throw new Error(`db size helper returned invalid totalBytes ${parsed.totalBytes}; refusing before build`);
    }
    // Quiesced-copy holds db+wal copy AND backup output on backups vol.
    const bytes = Math.ceil((parsed.totalBytes * 22) / 10);
    this.journal.observation('backup-size-estimate', {
      operationId, dbBytes: parsed.db, walBytes: parsed['-wal'] ?? 0, backupBytes: bytes,
    });
    return bytes;
  }

  // Trusted-helper image must exist at its pinned ID BEFORE the gate
  // is set / old container stopped: discovering a missing helper at
  // backup time strands a gated, stopped deployment.
  async verifyHelperImage(operationId) {
    if (!this.cfg.helperImageId) throw new Error('helper image ID not pinned (adoption incomplete)');
    const image = await this.docker.inspectImage(this.cfg.helperImageId);
    if (!image || image.Id !== this.cfg.helperImageId) {
      throw new Error(`trusted helper image ${this.cfg.helperImageId} not present at pinned ID (found ${image?.Id ?? 'absent'}); refusing before gate`);
    }
    this.journal.observation('helper-image-verified', {
      operationId, helperImageId: this.cfg.helperImageId,
    });
    return image;
  }

  // .env preflight BEFORE build/gate: an .env the host operator
  // cannot read breaks every host-side compose call and stranded
  // live updates after the candidate was built (10003:10003 0640).
  // Fail here, before anything is gated or stopped.
  verifyEnvReadable(operationId) {
    const file = envFilePath(this.cfg);
    const dir = path.dirname(file);
    let st, content;
    try {
      const lst = fs.lstatSync(file);
      if (lst.isSymbolicLink() || !lst.isFile()) {
        throw new Error('.env is not a regular file (symlink/non-file refused)');
      }
      // File R_OK (group-read at 0640) + directory W_OK/X_OK for
      // the CAS temp+rename. File W_OK must NOT be required: the
      // sidecar is group, not owner, at the exact 0640 contract.
      fs.accessSync(file, fs.constants.R_OK);
      fs.accessSync(dir, fs.constants.W_OK | fs.constants.X_OK);
      st = lst;
      content = fs.readFileSync(file, 'utf8');
    } catch (e) {
      throw new Error(`.env preflight: ${file} not readable by updater / project dir not writable for CAS rename (${e.message}); refusing before gate`);
    }
    const verdict = { ...envReadableVerdict(st, this.cfg.operatorUid ?? null, this.cfg.expectedRpcGid ?? 10003, this.cfg.sidecarUid ?? 10003),
      contentHash: sha256hex(content), unmanagedHash: unmanagedHash(content) };
    this.journal.observation('env-preflight', { operationId, ...verdict });
    if (!verdict.exactOperator) {
      throw new Error(
        `.env preflight: ${file} owner ${st.uid}:${st.gid} mode ${(st.mode & 0o777).toString(8)} != exact operator ${this.cfg.operatorUid ?? 'unset (MOLECULE_OPERATOR_UID)'}:10003 0640; refusing before gate — fix: sudo chown <operator>:10003 ${file} && sudo chmod 0640 ${file}, record MOLECULE_OPERATOR_UID=<operator> (never chmod 0644)`);
    }
    // Real write probe, still pre-build/pre-gate: prove this
    // process can chown a temp to exact operator:10003 0640 (the
    // exact operation candidate-start/rollback need). Effective
    // CAP_CHOWN cannot be inferred from Compose cap_add (live
    // e0168488 EPERM after gate+drain+stop).
    const probe = probeEnvWrite(file, {
      operatorUid: this.cfg.operatorUid ?? null,
      gid: this.cfg.expectedRpcGid ?? 10003,
    });
    this.journal.observation('env-write-probe-verified', { operationId, ...probe });
    return { ...verdict, writeProbe: probe };
  }

  // Backups preflight BEFORE build/gate/stop: prove the helper
  // (10002:10003) can create backup-<op>.db in the backups volume,
  // repairing group-writable setgid in place when the sidecar owns
  // the directory (the live seeded 10003:10003 0755 case). Refuse
  // here rather than EACCES after the old container is stopped.
  async ensureBackupsWritable(operationId) {
    const dir = this.cfg.backupsDir;
    let st;
    try {
      st = fs.lstatSync(dir);
    } catch (e) {
      if (e.code !== 'ENOENT') {
        throw new Error(`backups preflight: ${dir} not accessible by updater (${e.message}); refusing before gate`);
      }
      fs.mkdirSync(dir, { recursive: true });
      st = fs.lstatSync(dir);
    }
    if (st.isSymbolicLink() || !st.isDirectory()) {
      throw new Error(`backups preflight: ${dir} is not a real directory (symlink/non-dir refused); refusing before gate`);
    }
    const idOpts = { rpcGid: this.cfg.expectedRpcGid ?? 10003, helperUid: this.cfg.expectedEngineUid ?? 10002, sidecarUid: this.cfg.sidecarUid ?? 10003 };
    let verdict = backupsWritableVerdict({ ...st, isDirectory: true }, idOpts);
    let repaired = false;
    if (!verdict.helperWritable) {
      // Repair in place when the sidecar owns the directory,
      // including existing artifacts: a root-owned backups volume
      // needs a FULL recursive chown (dir-only repair leaves
      // root-owned backup files the sidecar cannot verify/delete).
      try {
        fs.chownSync(dir, idOpts.sidecarUid, idOpts.rpcGid);
        fs.chmodSync(dir, 0o2770);
        for (const name of fs.readdirSync(dir)) {
          const file = path.join(dir, name);
          const lst = fs.lstatSync(file);
          if (lst.isSymbolicLink()) continue; // never follow; verify/delete paths refuse it
          if (lst.isDirectory()) { fs.chownSync(file, idOpts.sidecarUid, idOpts.rpcGid); fs.chmodSync(file, 0o2770); }
          else if (lst.isFile()) {
            try { fs.chownSync(file, idOpts.helperUid, idOpts.rpcGid); } catch { fs.chownSync(file, idOpts.sidecarUid, idOpts.rpcGid); }
            fs.chmodSync(file, BACKUP_FILE_MODE);
          }
        }
        repaired = true;
        st = fs.lstatSync(dir);
        verdict = backupsWritableVerdict({ ...st, isDirectory: true }, idOpts);
      } catch { /* verdict below names the full operator fix */ }
    }
    this.journal.observation('backups-preflight', { operationId, dir, repaired, ...verdict });
    if (!verdict.helperWritable) {
      throw new Error(`backups preflight: ${dir} owner ${st.uid}:${st.gid} mode ${(st.mode & 0o7777).toString(8)} != 10003:10003 2770; refusing before gate — fix volume ownership recursively: docker run --rm -v ${this.cfg.backupsVolumeName}:/backups alpine sh -c 'chown -R 10003:10003 /backups && chmod 2770 /backups && find /backups -type f -exec chown 10002:10003 {} + -exec chmod 0640 {} +'`);
    }
    await this.probeBackupsWithHelper(operationId);
    return verdict;
  }

  // Real helper probe: arithmetic on the sidecar's stat proves
  // neither that the helper can create in the named volume, that
  // the volume is the same filesystem as cfg.backupsDir, nor that
  // created files land helper:10003 0640 readable by the sidecar.
  async probeBackupsWithHelper(operationId) {
    const nonce = randomBytes(12).toString('hex');
    const probeName = `.backup-probe-${operationId}-${nonce.slice(0, 8)}`;
    const probePath = path.join(this.cfg.backupsDir, probeName);
    try {
      const run = await this.helperOneOff(operationId, 'backup-probe', {
        entrypoint: ['node'],
        cmd: ['/opt/updater/backup-probe.mjs', `/backups/${probeName}`, nonce],
        mounts: [{ Type: 'volume', Source: this.cfg.backupsVolumeName, Target: '/backups', ReadOnly: false }],
      });
      if (run.exitCode !== 0) {
        throw new Error(`backup probe helper exit ${run.exitCode}: ${String(run.logs || '').slice(-500)}; refusing before gate`);
      }
      const reported = JSON.parse(String(run.logs).trim().split('\n').pop());
      const st = fs.lstatSync(probePath);
      const content = fs.readFileSync(probePath, 'utf8').trim();
      const expectedUid = this.cfg.expectedEngineUid ?? 10002;
      const expectedGid = this.cfg.expectedRpcGid ?? 10003;
      const facts = { uid: st.uid, gid: st.gid, mode: st.mode & 0o777 };
      if (st.isSymbolicLink() || !st.isFile() || content !== nonce ||
          facts.uid !== expectedUid || facts.gid !== expectedGid ||
          facts.mode !== BACKUP_FILE_MODE ||
          reported.uid !== facts.uid || reported.gid !== facts.gid ||
          reported.mode !== facts.mode) {
        throw new Error(
          `backup probe mismatch: sidecar lstat ${JSON.stringify(facts)} content-ok=${content === nonce} helper=${JSON.stringify(reported)} expected ${expectedUid}:${expectedGid} 0640; refusing before gate`);
      }
      this.journal.observation('backup-probe-verified', { operationId, ...facts });
      return facts;
    } finally {
      try { fs.unlinkSync(probePath); } catch { /* absent on helper failure */ }
      try {
        const fd = fs.openSync(this.cfg.backupsDir, 'r');
        try { fs.fsyncSync(fd); } finally { fs.closeSync(fd); }
      } catch { /* journal/probe verdict already recorded */ }
    }
  }

  // Journaled sole-writer assertion at the exact points where a
  // second RW data writer would corrupt the transition.
  async assertSoleWriter(operationId, label, allowedContainerId = null) {
    const writers = await this.act('sole-data-writer', operationId,
      { label, allowedContainerId },
      () => this.docker.assertSoleDataWriter(this.cfg.dataVolumeName, allowedContainerId));
    this.journal.observation('sole-data-writer-verified', {
      operationId, label, allowedContainerId, writers,
    });
    return writers;
  }

  // Sonnet round-2: .env is read at preflight but consumed by
  // compose at container-create time, minutes later (build). An
  // operator edit in between must not silently change what the
  // candidate starts with: unmanaged content must still hash to
  // the preflight baseline before we write managed keys / gate.
  assertEnvUnmanagedUnchanged(operationId, baseline, label) {
    if (!baseline?.unmanagedHash) return;
    const content = fs.readFileSync(envFilePath(this.cfg), 'utf8');
    const current = unmanagedHash(content);
    if (current !== baseline.unmanagedHash) {
      this.journal.observation('env-changed-since-preflight', {
        operationId, label, baselineUnmanagedHash: baseline.unmanagedHash,
        currentUnmanagedHash: current,
      });
      throw new Error(`.env unmanaged content changed since preflight (${label}); refusing to start a container with unreviewed config — re-run the update`);
    }
  }

  // Exact-hash check between our managed-key CAS write and the
  // compose up that consumes it: any change in that window (even
  // managed keys) refuses the create.
  assertEnvContentHash(operationId, expectedHash, label) {
    if (!expectedHash) return;
    const content = fs.readFileSync(envFilePath(this.cfg), 'utf8');
    const current = sha256hex(content);
    if (current !== expectedHash) {
      this.journal.observation('env-changed-before-create', {
        operationId, label, expectedHash, currentHash: current,
      });
      throw new Error(`.env changed between managed-key write and container create (${label}); refusing create`);
    }
  }

  // Published-port ownership: no OTHER running container may
  // publish a host port this container publishes, or HTTP health
  // could be answered by the leftover owner of the port.
  async assertPortOwnership(container, label) {
    const bindings = container.NetworkSettings?.Ports || {};
    const mine = [];
    for (const [portProto, list] of Object.entries(bindings)) {
      for (const b of list || []) {
        if (b.HostPort) mine.push({
          ip: b.HostIp || '0.0.0.0', port: String(b.HostPort),
          proto: portProto.split('/')[1] || 'tcp',
        });
      }
    }
    const describe = (m) => `${m.ip}:${m.port}/${m.proto}`;
    // Fail closed: without a published binding and a successful
    // container list, port ownership is unproven and HTTP health
    // could be answered by a leftover owner.
    if (!mine.length) {
      throw new Error(`${label} container ${container.Id} publishes no host port; port ownership unproven, refusing health`);
    }
    if (typeof this.docker.listContainers !== 'function') {
      throw new Error('docker listContainers unavailable; port ownership unproven, refusing health');
    }
    const running = await this.docker.listContainers({ all: false });
    if (!Array.isArray(running)) {
      throw new Error('docker listContainers returned no list; port ownership unproven, refusing health');
    }
    const wildcard = (ip) => !ip || ip === '0.0.0.0' || ip === '::';
    for (const other of running) {
      if (other.Id === container.Id) continue;
      for (const p of other.Ports || []) {
        if (!p.PublicPort) continue;
        const clash = mine.find((m) => m.port === String(p.PublicPort) &&
          m.proto === (p.Type || 'tcp') &&
          (wildcard(m.ip) || wildcard(p.IP) || m.ip === p.IP));
        if (clash) {
          throw new Error(`${label} container ${container.Id} publishes ${describe(clash)} but running container ${other.Id} also publishes it; health could be answered by the wrong container`);
        }
      }
    }
    return mine.map(describe);
  }

  // Capture the app container compose just (re)created and prove it
  // is running the expected image ID (digest), so health polling
  // can bind to this exact container instead of whatever answers
  // on the port (old container still draining, wrong recreate).
  // notContainerId proves the recreate actually replaced the prior
  // container; notBefore + StartedAt proves it started for THIS
  // create, not a leftover started earlier.
  async captureAppContainer(operationId, expectedImageId, label,
      { notContainerId = null, notBefore = null } = {}) {
    const container = await this.docker.findAppContainer(this.cfg.projectName, this.cfg.service);
    if (!container) throw new Error(`${label} container not found after compose up`);
    if (expectedImageId && container.Image !== expectedImageId) {
      throw new Error(`${label} container image ${container.Image} != expected ${expectedImageId}`);
    }
    if (notContainerId && container.Id === notContainerId) {
      throw new Error(`${label} container ${container.Id} is the previous container; compose did not recreate it`);
    }
    const startedAt = container.State?.StartedAt || null;
    if (notBefore && startedAt) {
      const startedMs = Date.parse(startedAt);
      // Docker StartedAt has second precision; 2s skew allowance.
      if (Number.isFinite(startedMs) && startedMs < notBefore.getTime() - 2000) {
        throw new Error(`${label} container ${container.Id} started at ${startedAt}, before this create (${notBefore.toISOString()}); refusing leftover container`);
      }
    }
    // Inspect can race Docker port assignment right after compose
    // up (live b4d5d80: candidate capture saw no host port, forced
    // rollback, rollback capture threw identically, gate stuck).
    // Bounded re-inspect of the SAME container only; a container
    // that truly publishes nothing still refuses fail-closed.
    let captured = container;
    let publishedPorts;
    for (let attempt = 1; ; attempt++) {
      try {
        publishedPorts = await this.assertPortOwnership(captured, label);
        break;
      } catch (e) {
        if (!/publishes no host port/.test(e.message) || attempt >= 5) throw e;
        await new Promise((r) => setTimeout(r, this.cfg.capturePortRetryMs ?? 1000));
        const again = await this.docker.findAppContainer(this.cfg.projectName, this.cfg.service);
        if (!again || again.Id !== container.Id) throw e;
        captured = again;
      }
    }
    this.journal.observation(`${label}-container`, {
      operationId, containerId: captured.Id, imageId: captured.Image,
      startedAt: captured.State?.StartedAt || startedAt, publishedPorts,
    });
    return captured;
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
    const envCommit = imageEnvCommit(image);
    if (envCommit !== candidateCommit) {
      return { reuse: false, tag, imageId: image.Id, reason: `MOLECULE_COMMIT env ${envCommit} != candidate` };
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

  // Explicit schema expectation for a candidate. The manifest may
  // declare `schemaExpectation`:
  //   "bump"      — schema must advance past the floor;
  //   "unchanged" — schema must stay at the floor;
  //   "data-only" — migration-component changes that deliberately
  //                 carry no schema-version bump; schema must stay
  //                 at the floor (the ONLY declared policy that
  //                 lets a migrations component promote unchanged
  //                 without an exact target);
  //   "unknown"   — bump may or may not happen.
  // Legacy manifests (generated by an older deployed engine) have
  // no field, so expectation is inferred: a migrations component
  // means bump-expected/unknown and must NOT promote unchanged
  // (a migration that silently did not advance the schema is a
  // failed migration, not a healthy candidate); conservative
  // migrationRequired WITHOUT a migrations component (Unknown
  // paths — live 2ba538d, schema == maxRollbackSchema == 30) may
  // promote equal or bumped; otherwise unchanged.
  // Returns { expectation, target, floor, hasMigrations, error }.
  resolveSchemaExpectation(manifest, backup) {
    const m = manifest || {};
    const floors = [backup?.schemaVersion, m.maxRollbackSchema]
      .filter((v) => Number.isSafeInteger(v));
    const floor = floors.length ? Math.max(...floors) : null;
    const hasTarget = m.targetSchemaVersion !== undefined && m.targetSchemaVersion !== null;
    const hasAlias = m.schemaVersion !== undefined && m.schemaVersion !== null;
    if (hasTarget && !Number.isSafeInteger(m.targetSchemaVersion)) {
      return { error: `manifest targetSchemaVersion ${m.targetSchemaVersion} is not an integer` };
    }
    if (hasAlias && !Number.isSafeInteger(m.schemaVersion)) {
      return { error: `manifest schemaVersion ${m.schemaVersion} is not an integer` };
    }
    if (hasTarget && hasAlias && m.targetSchemaVersion !== m.schemaVersion) {
      return {
        error: `manifest targetSchemaVersion ${m.targetSchemaVersion} conflicts with schemaVersion ${m.schemaVersion}`,
      };
    }
    const target = hasTarget ? m.targetSchemaVersion : (hasAlias ? m.schemaVersion : null);
    if (m.components !== undefined && !Array.isArray(m.components)) {
      return { error: 'manifest components is not an array' };
    }
    const hasMigrations = (m.components || []).includes('migrations');
    if (m.migrationRequired !== undefined && typeof m.migrationRequired !== 'boolean') {
      return { error: 'manifest migrationRequired is not a boolean' };
    }
    let expectation = m.schemaExpectation ?? null;
    if (expectation !== null &&
        !['bump', 'unchanged', 'data-only', 'unknown'].includes(expectation)) {
      return { error: `manifest schemaExpectation ${expectation} is not recognised` };
    }
    if (expectation === null) {
      if (target !== null && floor !== null) {
        expectation = target > floor ? 'bump' : 'unchanged';
      } else if (hasMigrations) {
        expectation = 'unknown';
      } else if (m.migrationRequired) {
        expectation = 'unknown';
      } else {
        expectation = 'unchanged';
      }
    }
    return { expectation, target, floor, hasMigrations, error: null };
  }

  // Candidate health must report the expected schema (see
  // resolveSchemaExpectation). Fail closed when the floor (backup
  // schema / maxRollbackSchema) is unknown: without it neither a
  // bump nor unchanged can be proven.
  candidateSchemaFailure(report, manifest, backup) {
    const schema = report?.schemaVersion;
    if (!Number.isSafeInteger(schema)) {
      return `candidate health schemaVersion ${schema ?? '(missing)'} is not an integer`;
    }
    const { expectation, target, floor, hasMigrations, error } =
      this.resolveSchemaExpectation(manifest, backup);
    if (error) return error;
    if (floor === null) {
      return 'candidate schema floor unknown (no backup schemaVersion or manifest maxRollbackSchema); refusing to promote';
    }
    if (target !== null && schema !== target) {
      return `candidate schema ${schema} != manifest target schema ${target}`;
    }
    if (schema < floor) {
      return `candidate schema ${schema} is below backup/maxRollbackSchema ${floor}`;
    }
    // Expectation vs exact target must agree.
    if (target !== null) {
      if (expectation === 'bump' && target <= floor) {
        return `manifest schemaExpectation bump conflicts with target schema ${target} <= floor ${floor}`;
      }
      if ((expectation === 'unchanged' || expectation === 'data-only') && target !== floor) {
        return `manifest schemaExpectation ${expectation} conflicts with target schema ${target} != floor ${floor}`;
      }
    }
    if (schema === floor) {
      if (expectation === 'bump') {
        return `candidate schema ${schema} did not advance past floor ${floor} but schemaExpectation is bump`;
      }
      if (hasMigrations && target === null && expectation !== 'data-only') {
        return `candidate schema ${schema} unchanged at floor ${floor} but components include migrations with schemaExpectation ${expectation} and no target/data-only declaration; refusing to promote`;
      }
      return null;
    }
    // schema > floor
    if (expectation === 'unchanged' || expectation === 'data-only') {
      return `candidate schema ${schema} advanced past floor ${floor} but schemaExpectation is ${expectation}` +
        (expectation === 'unchanged' && !manifest?.migrationRequired
          ? ' (without migrationRequired)' : '');
    }
    if (!manifest?.migrationRequired && !hasMigrations &&
        expectation !== 'bump' && target === null) {
      return `candidate schema ${schema} != backup schema ${floor} without migrationRequired`;
    }
    return null;
  }

  // Tag the exact deployed image under its commit tag so env
  // MOLECULE_IMAGE=<commitTag> resolves locally (adopted images may
  // only carry aliases); compose up --no-build --pull never then
  // starts exactly that image.
  async tagDeployedForRollback(operationId, deployed) {
    await this.act('tag-deployed-rollback', operationId,
      { commit: deployed.commit, imageId: deployed.imageId }, async () => {
        await this.docker.tagImage(deployed.imageId, IMAGE_REPO, deployed.commit.slice(0, 12));
        await this.docker.verifyTagResolvesTo(commitTag(deployed.commit), deployed.imageId);
        return { tag: commitTag(deployed.commit), imageId: deployed.imageId };
      });
  }

  // After gate clear the previous release was started with
  // MOLECULE_START_MAINTENANCE=1 for the gated health check; reset
  // env + recreate ungated + health, best-effort (never re-gates a
  // terminal outcome).
  async ungatedRestartPrevious(operationId, deployed) {
    try {
      const gatedContainer = await this.docker.findAppContainer(
        this.cfg.projectName, this.cfg.service).catch(() => null);
      // Fallback restart (env rewrite failed, env already previous
      // + maintenance=0): the running container never started in
      // maintenance, gate is cleared, env already ungated — no
      // rewrite/recreate needed; verify health in place instead of
      // failing on the same chown EPERM and flagging operator.
      const startMaintenance = (gatedContainer?.Config?.Env || [])
        .find((e) => e.startsWith('MOLECULE_START_MAINTENANCE='))
        ?.slice('MOLECULE_START_MAINTENANCE='.length);
      const envState = await this.envPointsAtDeployed(deployed);
      if (gatedContainer && gatedContainer.Image === deployed.imageId &&
          !this.gate.gatePresent() && envState.pointsAtDeployed &&
          envState.maintenance === '0' &&
          (startMaintenance === '0' || startMaintenance === '' || startMaintenance === undefined) &&
          gatedContainer.Config?.Env) {
        const health = await this.pollHealth(operationId, deployed.commit,
          this.healthDeadline(),
          { containerId: gatedContainer.Id, imageId: deployed.imageId,
            startedAt: gatedContainer.State?.StartedAt || null });
        this.journal.observation('rollback-ungated-already-ungated', {
          operationId, containerId: gatedContainer.Id, healthPassed: health.passed,
        });
        return health.passed ? { ok: true, alreadyUngated: true }
          : { ok: false, reason: health.reason };
      }
      const envWrite = await this.act('env-clear-maintenance-rollback', operationId, {}, async () =>
        updateEnvCas(envFilePath(this.cfg), { MOLECULE_START_MAINTENANCE: '0' },
          { journal: this.journal, operationId, operatorUid: this.cfg.operatorUid ?? null, gid: this.cfg.expectedRpcGid ?? 10003 }));
      this.assertEnvContentHash(operationId, envWrite?.contentHash, 'previous-ungated');
      const upStartedAt = this.clock();
      await this.act('compose-recreate-previous-ungated', operationId, {},
        () => this.compose.upService());
      const container = await this.captureAppContainer(operationId, deployed.imageId,
        'previous-ungated', { notContainerId: gatedContainer?.Id || null, notBefore: upStartedAt });
      const deadline = this.healthDeadline();
      const health = await this.pollHealth(operationId, deployed.commit, deadline,
        { containerId: container.Id, imageId: deployed.imageId,
          startedAt: container.State?.StartedAt || null });
      if (!health.passed) {
        this.journal.observation('rollback-ungated-restart-unhealthy', {
          operationId, reason: health.reason,
        });
        this.liveLog.push(`previous release ungated restart unhealthy: ${health.reason}`);
        return { ok: false, reason: health.reason };
      }
      return { ok: true };
    } catch (e) {
      this.journal.observation('rollback-ungated-restart-failed', {
        operationId, error: e.message,
      });
      this.liveLog.push(`previous release ungated restart failed: ${e.message}`);
      return { ok: false, reason: e.message };
    }
  }

  // Previous-release env ref for rollback/recovery: restore the
  // pre-update MOLECULE_IMAGE snapshot ONLY if it still resolves to
  // the exact deployed image ID; a stale snapshot (tag moved since)
  // must never restart a different image — fall back to the commit
  // tag, which tagDeployedForRollback binds to the exact ID.
  async previousImageRef(deployed, envSnapshotImage = null) {
    if (envSnapshotImage && envSnapshotImage !== commitTag(deployed.commit)) {
      const resolved = await this.docker.imageIdOf(envSnapshotImage).catch(() => null);
      if (resolved === deployed.imageId) return envSnapshotImage;
      this.journal.observation('env-snapshot-stale', {
        snapshotImage: envSnapshotImage, resolvedImageId: resolved,
        deployedImageId: deployed.imageId,
        note: 'snapshot ref no longer resolves to deployed image; using exact commit tag',
      });
    }
    return commitTag(deployed.commit);
  }

  readManagedEnv() {
    const file = envFilePath(this.cfg);
    return parseManaged(fs.existsSync(file) ? fs.readFileSync(file, 'utf8') : '');
  }

  // Does .env already point at the exact deployed image? Resolved
  // ID equality, never tag-string trust alone (commit tag was just
  // bound to the exact ID by tagDeployedForRollback).
  async envPointsAtDeployed(deployed) {
    const managed = this.readManagedEnv();
    const imageRef = managed.MOLECULE_IMAGE || null;
    const maintenance = managed.MOLECULE_START_MAINTENANCE ?? null;
    if (!imageRef) return { imageRef, maintenance, pointsAtDeployed: false };
    if (imageRef === commitTag(deployed.commit)) {
      return { imageRef, maintenance, pointsAtDeployed: true };
    }
    const resolved = await this.docker.imageIdOf(imageRef).catch(() => null);
    return { imageRef, maintenance, pointsAtDeployed: resolved === deployed.imageId, resolvedImageId: resolved };
  }

  // Set env to previous+maintenance for rollback/recovery. If the
  // rewrite itself fails (live e0168488: chown EPERM) but .env
  // ALREADY points at the exact deployed image, restart previous
  // anyway — a failed env rewrite must never leave web down when
  // compose up would start the right image. If env points
  // elsewhere (candidate), refuse: up would start the wrong image.
  async setPreviousEnvOrFallback(operationId, deployed, previousImageRef, action) {
    try {
      const envWrite = await this.act(action, operationId, {}, async () =>
        updateEnvCas(envFilePath(this.cfg), {
          MOLECULE_IMAGE: previousImageRef, MOLECULE_START_MAINTENANCE: '1',
        }, { journal: this.journal, operationId, operatorUid: this.cfg.operatorUid ?? null, gid: this.cfg.expectedRpcGid ?? 10003 }));
      this.assertEnvContentHash(operationId, envWrite?.contentHash, action);
      return { fallback: false, envWrite };
    } catch (e) {
      const envState = await this.envPointsAtDeployed(deployed);
      this.journal.observation('env-rewrite-failed-previous-fallback', {
        operationId, envAction: action, error: e.message, ...envState,
      });
      if (!envState.pointsAtDeployed) throw e;
      this.liveLog.push(
        `.env rewrite failed (${e.message}) but env already points at previous ${envState.imageRef} ` +
        `(maintenance=${envState.maintenance}); restarting previous anyway`);
      this.needsOperator = true;
      return { fallback: true, ...envState };
    }
  }

  // Post-build candidate contract preflight (pre-gate): image
  // USER/entrypoint + rendered cap_add. Refuses before gate/drain/
  // old-stop instead of failing at candidate health.
  async verifyCandidateContract(operationId, { candidateImage, candidateCommit }) {
    const rendered = await this.compose.renderConfig();
    const verdict = candidateContractVerdict({
      image: candidateImage, rendered, service: this.cfg.service || 'molecule-web',
    });
    this.journal.observation('candidate-contract-preflight', {
      operationId, candidateCommit, ...verdict,
    });
    if (!verdict.ok) {
      throw new Error(`candidate contract preflight refused before gate: ${verdict.problems.join('; ')}`);
    }
    return verdict;
  }

  // /repo write preflight (pre-gate): advanceRepoVolume runs in
  // the promotion tail; discovering /repo (or /repo/.git) is not
  // sidecar-writable there sets needsOperator and blocks every
  // future run. Prove create+unlink in both before the gate.
  // groupWritable truthfulness: chmod -R g+rwX cannot succeed on
  // adopted 10002-owned .git (sidecar 10003, no FOWNER); report
  // whether .git is ALREADY group-writable instead of advertising
  // a permanently-false success criterion.
  probeRepoWritable(operationId) {
    const repoDir = this.cfg.repoDir;
    const dirs = [repoDir, path.join(repoDir, '.git')];
    const checked = [];
    for (const dir of dirs) {
      let st;
      try { st = fs.lstatSync(dir); } catch (e) {
        if (dir.endsWith('.git')) { checked.push({ dir, present: false }); continue; }
        throw new Error(`/repo preflight: ${dir} unavailable (${e.message}); refusing before gate — repo volume must be mounted and sidecar-writable for the promotion tail`);
      }
      if (st.isSymbolicLink() || !st.isDirectory())
        throw new Error(`/repo preflight: ${dir} is not a real directory; refusing before gate`);
      const probe = path.join(dir, `.molecule-repo-probe-${randomBytes(6).toString('hex')}`);
      try {
        const fd = fs.openSync(probe, 'wx', 0o600);
        fs.writeSync(fd, 'molecule-repo-write-probe\n');
        fs.fsyncSync(fd);
        fs.closeSync(fd);
        fs.unlinkSync(probe);
      } catch (e) {
        try { fs.unlinkSync(probe); } catch { /* never created */ }
        throw new Error(`/repo preflight: sidecar cannot create+unlink in ${dir} (${e.message}); refusing before gate — fix /repo ownership/group-write (rpc gid ${this.cfg.expectedRpcGid ?? 10003})`);
      }
      checked.push({ dir, present: true, uid: st.uid, gid: st.gid,
        mode: st.mode & 0o7777, groupWritable: (st.mode & 0o020) !== 0 });
    }
    const gitDir = checked.find((c) => c.dir.endsWith('.git'));
    const verdict = { repoDir, checked,
      gitGroupWritable: gitDir?.present ? gitDir.groupWritable : null };
    this.journal.observation('repo-write-preflight', { operationId, ...verdict });
    return verdict;
  }

  // Promotion tail does `git checkout --detach candidate` in /repo;
  // a dirty checkout there fails AFTER promotion and sets
  // needsOperator. Prove clean pre-gate instead.
  async probeRepoClean(operationId) {
    if (!fs.existsSync(path.join(this.cfg.repoDir, '.git'))) {
      this.journal.observation('repo-clean-preflight', { operationId, clean: null, note: 'no .git in repo volume; advance tail will surface' });
      return { clean: null };
    }
    const r = await this.runner(
      ['git', '-c', `safe.directory=${this.cfg.repoDir}`, 'status', '--porcelain'],
      { cwd: this.cfg.repoDir, timeoutMs: 180000 });
    if (r.code !== 0) {
      throw new Error(`/repo preflight: git status failed (${r.code}): ${(r.stderr || r.stdout || '').slice(0, 300)}; refusing before gate`);
    }
    const dirty = (r.stdout || '').trim();
    if (dirty) {
      throw new Error(`/repo preflight: checkout is dirty, promotion-tail checkout would fail; refusing before gate: ${dirty.slice(0, 300)}`);
    }
    this.journal.observation('repo-clean-preflight', { operationId, clean: true });
    return { clean: true };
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
    let envSetCandidate = false;
    let gateObservedUnset = false;
    let lastHealth = null;
    let envSnapshotImage = null;
    let finalHealthPassed = false;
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
      // Helper pinned image verified pre-gate/pre-stop (item: never
      // discover a missing helper with the old container stopped).
      await this.verifyHelperImage(operationId);
      const envBaseline = this.verifyEnvReadable(operationId);
      envSnapshotImage = parseManaged(
        fs.existsSync(envFilePath(cfg)) ? fs.readFileSync(envFilePath(cfg), 'utf8') : '',
      ).MOLECULE_IMAGE || null;
      await this.ensureBackupsWritable(operationId);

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
        renderedConfigHash: snapshot.renderedConfigHash,
        normalizedRenderedHash: normalizedRenderedHash(rendered),
        fileHashes: snapshot.fileHashes,
        deployedImageId: runningImageId, candidateCommit, approver: approval.approver,
      });
      // Snapshot envelope must decrypt back to exactly this render;
      // lifecycle drift checks compare against the decrypted
      // snapshot, never the current render against itself.
      const opened = openSnapshot(this.keys.snapshotKey, snapshot.envelope);
      if (opened.renderedConfigHash !== snapshot.renderedConfigHash ||
          checkDrift(opened, rendered).drift) {
        throw new Error('compose snapshot does not decrypt to the rendered config; refusing');
      }

      // Pre-clone disk check: provenance clones the repo before the
      // pre-build preflight, so disk (build + backup-sized) is
      // checked before the clone can fill the filesystem.
      const existing = await this.existingCandidateImage(candidateCommit);
      this.journal.observation('candidate-image-reuse-check', {
        operationId, candidateCommit, tag: existing.tag,
        reused: existing.reuse, imageId: existing.imageId || null,
        ...(existing.reuse ? {} : { reason: existing.reason }),
      });
      // Expired retained images are deletion-eligible (D5): prune
      // before disk preflight so they cannot fail the build, never
      // touching deployed/candidate or current/staged/previous.
      await this.retention.pruneEligible(operationId, {
        protectedIds: [deployed.imageId, existing.imageId].filter(Boolean),
      }).catch((e) => {
        this.journal.observation('retention-prune-failed', { operationId, error: e.message });
      });
      const backupBytes = await this.estimateBackupBytes(operationId);
      await this.diskPreflightWithPruneRetry(operationId, {
        currentImageSize: deployed.imageSize, phase: 'pre-clone',
        buildRequired: !existing.reuse, backupBytes,
      });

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
        b.consequence === 'run-refused' ||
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
      // Engine order is verifying->building->preflight and acceptRun
      // already claimed building. Do NOT set preflight before the
      // build (then building is refused and the GUI shows
      // "Preflight checks" for the whole build — live op13d0).
      // Disk preflight runs under building; preflight stage is set
      // post-build below.
      this.liveLog.setStage('building');
      await this.diskPreflightWithPruneRetry(operationId, {
        currentImageSize: deployed.imageSize, phase: 'pre-build',
        buildRequired: !existing.reuse, backupBytes,
      });

      // ---- Step 3: clone already done; build candidate -----------
      phase = 'building';
      this.liveLog.setStage('building');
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
        const builtLabel = candidateImage?.Config?.Labels?.['org.opencontainers.image.revision'] || null;
        if (builtLabel !== candidateCommit) {
          throw new Error(`built image revision label ${builtLabel} != candidate ${candidateCommit} (label required)`);
        }
        const builtEnvCommit = imageEnvCommit(candidateImage);
        if (builtEnvCommit !== candidateCommit) {
          throw new Error(`built image MOLECULE_COMMIT env ${builtEnvCommit} != candidate ${candidateCommit}`);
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

      // Candidate contract preflight: USER/entrypoint/cap_add
      // proven now, not at candidate health after old-stop.
      await this.verifyCandidateContract(operationId, { candidateImage, candidateCommit });

      // ---- Step 4: post-build preflight --------------------------
      // Candidate exists now: remaining writes are backup/journal,
      // covered by headroom. If even that is short, prune builder
      // cache (the build's own cache) and re-check once.
      phase = 'post-build-preflight';
      await this.setStage(operationId, 'preflight', { tolerantOrder: true });
      await this.diskPreflightWithPruneRetry(operationId, {
        currentImageSize: candidateImage?.Size || deployed.imageSize,
        phase: 'post-build', buildRequired: false, backupBytes,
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
      this.assertEnvUnmanagedUnchanged(operationId, envBaseline, 'before-gate');
      // Re-run the full env preflight (incl. real chown+rename
      // probe) immediately before gate-set: the pre-build probe
      // goes stale across the long build, and env CAS is first
      // exercised at candidate-start, after gate+drain+old-stop
      // (DeepSeek E2E audit A1; live e0168488 class).
      const envPreGate = this.verifyEnvReadable(operationId);
      if (envPreGate.unmanagedHash !== envBaseline.unmanagedHash) {
        throw new Error('.env unmanaged content changed during build; refusing before gate — re-check for updates');
      }
      this.journal.observation('env-pregate-reprobe-verified', {
        operationId, renameVerified: !!envPreGate.writeProbe?.renameVerified,
      });
      // /repo tail write proven pre-gate, not discovered in tail.
      this.probeRepoWritable(operationId);
      await this.probeRepoClean(operationId);
      // Re-probe after the long build: backups drift discovered
      // after gate/stop strands the deployment.
      await this.ensureBackupsWritable(operationId);
      const drainDeadline = new Date(this.clock().getTime() + cfg.drainTimeoutMs);
      this.journal.observation('drain-deadline', { operationId, deadline: drainDeadline.toISOString() });
      let deployedSchema = null;
      await this.act('gate-set-maintenance', operationId, {}, async () => {
        const evidence = await this.dbEvidence(operationId);
        deployedSchema = evidence.schemaVersion;
        await this.gate.setGate({
          operationId, cause: 'maintenance', operationState: 'maintenance',
          dbOperationEvidence: evidence,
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
        // Health of the still-running previous release BEFORE
        // recording/clearing: never clear the gate on assumption.
        const oldHealth = await this.pollHealth(operationId, deployedCommit,
          this.healthDeadline(),
          { containerId: appContainer.Id, imageId: deployed.imageId });
        if (!oldHealth.passed) {
          const recoveryReason = `${reason}; previous release unhealthy: ${oldHealth.reason}`;
          await this.engine.recordOutcome(operationId, 'recovery', this.opState,
            recoveryReason).catch(() => {});
          this.journal.append('terminal', { operationId, outcome: 'recovery', reason: recoveryReason });
          this.needsOperator = true;
          return { operationId, outcome: 'recovery', reason: recoveryReason };
        }
        await this.engine.recordOutcome(operationId, 'failed', this.opState, reason);
        this.journal.append('terminal', { operationId, outcome: 'failed', reason });
        await this.clearGateTerminal(operationId, 'failed', summarize(oldHealth.report));
        return { operationId, outcome: 'failed', reason };
      }

      // ---- Step 6: stop old, confirm exit ------------------------
      phase = 'stop-old';
      await this.verifyLifecycleRefs(operationId, deployed, candidateImageId);
      await this.act('compose-stop', operationId, { service: cfg.service },
        () => this.compose.stopService(30));
      await this.confirmAppExited(operationId);
      await this.assertSoleWriter(operationId, 'before-backup', null);

      // ---- Step 7: verified backup via trusted helper ------------
      phase = 'backup';
      const backupName = `backup-${operationId}.db`;
      const backupPath = path.join(cfg.backupsDir, backupName);
      // Primary method is quiesced-copy, NOT direct RO --backup-db:
      // the live DB is WAL-mode and /data is mounted read-only, so
      // SQLite cannot create/recover the -shm wal-index there and
      // direct backup fails "unable to open database file" (live
      // op13d0dfd2; immutable=1 would silently ignore the WAL and
      // is never acceptable). Precondition is already proven above:
      // gate set, old engine exited, sole-writer asserted — db+wal
      // are static. The helper copies db+wal (never -shm) to a
      // private RW workdir and runs the same Online Backup API
      // from that copy; verification below is unchanged. The
      // script keeps its historical backup-fallback.mjs name for
      // helper-image compatibility.
      this.journal.append('observation', { operationId, action: 'backup-method',
        method: 'quiesced-copy',
        reason: 'WAL database on read-only mount: direct RO backup cannot create/recover -shm; quiesced-copy is primary' });
      this.liveLog.push('creating verified backup (quiesced-copy: WAL database, read-only data mount)…');
      const backupRun = await this.helperOneOff(operationId, 'backup-create', {
        entrypoint: ['node'],
        cmd: ['/opt/updater/backup-fallback.mjs', '/data/molecule.db', `/backups/${backupName}`],
        mounts: [
          { Type: 'volume', Source: cfg.dataVolumeName, Target: '/data', ReadOnly: true },
          { Type: 'volume', Source: cfg.backupsVolumeName, Target: '/backups', ReadOnly: false },
        ],
      });
      if (backupRun.exitCode !== 0) {
        throw new Error(`backup helper (quiesced-copy) exit ${backupRun.exitCode}: ${String(backupRun.logs || '').slice(-500)}`);
      }
      backup = await this.act('backup-verify', operationId, { backupName },
        () => this.backupVerifyFn(backupPath, { sqliteBin: cfg.sqliteBin,
          expectedUid: cfg.expectedEngineUid ?? 10002,
          expectedGid: cfg.expectedRpcGid ?? 10003,
          expectedMode: BACKUP_FILE_MODE }));
      if (!Number.isSafeInteger(backup.schemaVersion) ||
          (deployedSchema !== null && backup.schemaVersion !== deployedSchema) ||
          (Number.isSafeInteger(manifest.maxRollbackSchema) &&
            backup.schemaVersion > manifest.maxRollbackSchema) ||
          (Number.isSafeInteger(manifest.minCompatibleSchema) &&
            backup.schemaVersion < manifest.minCompatibleSchema)) {
        throw new Error(`backup schema ${backup.schemaVersion} != deployed schema ${deployedSchema} (maxRollback ${manifest.maxRollbackSchema}, minCompatible ${manifest.minCompatibleSchema}); refusing candidate start`);
      }
      this.journal.append('backup-verified', {
        operationId, backupName, method: 'quiesced-copy',
        sha256: backup.sha256, size: backup.size,
        schemaVersion: backup.schemaVersion, sourceImageId: deployed.imageId,
        uid: backup.uid ?? null, gid: backup.gid ?? null, mode: backup.mode ?? null,
      });

      // ---- Step 8: start candidate -------------------------------
      phase = 'candidate-start';
      await this.assertSoleWriter(operationId, 'before-candidate', null);
      this.assertEnvUnmanagedUnchanged(operationId, envBaseline, 'before-candidate-env');
      const candidateEnvWrite = await this.act('env-set-candidate', operationId, {}, async () =>
        updateEnvCas(envFilePath(cfg), {
          MOLECULE_IMAGE: commitTag(candidateCommit), MOLECULE_START_MAINTENANCE: '1',
        }, { journal: this.journal, operationId, operatorUid: this.cfg.operatorUid ?? null, gid: this.cfg.expectedRpcGid ?? 10003 }));
      envSetCandidate = true;
      await this.verifyLifecycleRefs(operationId, deployed, candidateImageId);
      this.assertEnvContentHash(operationId, candidateEnvWrite?.contentHash, 'candidate');
      // Candidate MAY have started once compose up is issued, even
      // if it throws: route any failure from here to rollback.
      candidateStarted = true;
      const candidateUpStartedAt = this.clock();
      await this.act('compose-up-candidate', operationId, { service: cfg.service },
        () => this.compose.upService());
      const candidateContainer = await this.captureAppContainer(
        operationId, candidateImageId, 'candidate',
        { notContainerId: appContainer.Id, notBefore: candidateUpStartedAt });
      await this.assertSoleWriter(operationId, 'candidate-started', candidateContainer.Id);
      // Health deadline starts AFTER compose up, so a slow recreate
      // does not eat the candidate's startup window. The engine
      // socket binds inside that window; set-stage migrating waits
      // for it (bounded by the same deadline) instead of treating
      // peercred ENOENT as candidate failure.
      const healthDeadline = this.healthDeadline(manifest.longStartup);
      this.journal.observation('health-deadline', {
        operationId, deadline: healthDeadline.toISOString(), longStartup: !!manifest.longStartup,
      });
      await this.setStageWaitingForEngine(operationId, 'migrating', {
        deadline: healthDeadline, containerId: candidateContainer.Id,
        tolerantOrder: true,
      });

      // ---- Step 9: health gate -----------------------------------
      phase = 'health';
      const health = await this.pollHealth(operationId, candidateCommit, healthDeadline,
        { containerId: candidateContainer.Id, imageId: candidateImageId,
          startedAt: candidateContainer.State?.StartedAt || null, requireCommit: true });
      lastHealth = health.report;
      gateObservedUnset = health.gateObservedUnset;
      const schemaFailure = health.passed
        ? this.candidateSchemaFailure(health.report, manifest, backup) : null;
      if (!health.passed || schemaFailure) {
        return await this.rollback({
          operationId, op, deployed, candidateImageId, backup,
          lastHealth, gateObservedUnset: health.gateObservedUnset,
          reason: schemaFailure || health.reason, envSnapshotImage,
        });
      }

      // ---- Step 10: provisional -> final promotion ---------------
      phase = 'promotion';
      const promotedEnvWrite = await this.act('env-clear-maintenance', operationId, {}, async () =>
        updateEnvCas(envFilePath(cfg), { MOLECULE_START_MAINTENANCE: '0' },
          { journal: this.journal, operationId, operatorUid: this.cfg.operatorUid ?? null, gid: this.cfg.expectedRpcGid ?? 10003 }));
      this.assertEnvContentHash(operationId, promotedEnvWrite?.contentHash, 'promoted');
      const promotedUpStartedAt = this.clock();
      await this.act('compose-recreate-promoted', operationId, { service: cfg.service },
        () => this.compose.upService());
      const promotedContainer = await this.captureAppContainer(
        operationId, candidateImageId, 'promoted',
        { notContainerId: candidateContainer.Id, notBefore: promotedUpStartedAt });
      const finalDeadline = this.finalHealthDeadline();
      const finalHealth = await this.pollHealth(operationId, candidateCommit, finalDeadline,
        { containerId: promotedContainer.Id, imageId: candidateImageId,
          startedAt: promotedContainer.State?.StartedAt || null, requireCommit: true });
      lastHealth = finalHealth.report;
      gateObservedUnset = gateObservedUnset || finalHealth.gateObservedUnset;
      const finalSchemaFailure = finalHealth.passed
        ? this.candidateSchemaFailure(finalHealth.report, manifest, backup) : null;
      if (!finalHealth.passed || finalSchemaFailure) {
        return await this.rollback({
          operationId, op, deployed, candidateImageId, backup,
          lastHealth, gateObservedUnset,
          reason: `post-recreate health failed: ${finalSchemaFailure || finalHealth.reason}`, envSnapshotImage,
        });
      }
      finalHealthPassed = true;
      await this.engine.recordOutcome(operationId, 'promoted', this.opState);
      this.opState = 'promoted';
      this.journal.append('terminal', {
        operationId, outcome: 'promoted', candidateCommit, candidateImageId,
        deployedCommit, deployedImageId: deployed.imageId,
        healthEvidence: summarize(lastHealth),
      });
      await this.clearGateTerminal(operationId, 'promoted', summarize(lastHealth));
      gateSet = false;
      // Post-ungate verification + best-effort tail: promotion is
      // terminal, so alias/retention/backup/repo tail failures are
      // journaled and surfaced in the result, never thrown into a
      // rollback/recovery path against a promoted operation.
      const tailErrors = [];
      const tail = async (step, fn) => {
        try { return await fn(); } catch (err) {
          tailErrors.push({ step, error: err.message });
          this.journal.observation('promotion-tail-failed', {
            operationId, step, error: err.message,
          });
          this.liveLog.push(`promotion tail ${step} failed: ${err.message}`);
          return null;
        }
      };
      const gatePresentAfterClear = this.gate.gatePresent();
      if (gatePresentAfterClear) {
        tailErrors.push({ step: 'post-ungate-gate-verify', error: 'gate file still present after clear' });
        this.needsOperator = true;
        this.journal.observation('post-ungate-gate-present', { operationId });
      }
      const finalAt = this.clock();
      await tail('alias-current', () => this.retention.moveAlias('current', candidateImageId, operationId));
      await tail('alias-previous', () => this.retention.moveAlias('previous', deployed.imageId, operationId));
      await tail('alias-staged', () => this.retention.moveAlias('staged', candidateImageId, operationId));
      await tail('retention-current', () => this.retention.recordRetained({
        imageId: candidateImageId, role: 'current',
        deadlineISO: new Date(finalAt.getTime() + 365 * 24 * 3600 * 1000).toISOString(), operationId,
      }));
      await tail('retention-rollback', () => this.retention.recordRetained({
        imageId: deployed.imageId, role: 'rollback',
        deadlineISO: new Date(finalAt.getTime() + 5 * 60 * 1000).toISOString(), operationId,
      }));
      await tail('delete-prior-backup', () => this.deletePriorBackup(operationId));
      const repoAdvance = await tail('advance-repo',
        () => this.advanceRepoVolume(operationId, candidateCommit));
      if (repoAdvance && !repoAdvance.ok) {
        tailErrors.push({ step: 'advance-repo', error: repoAdvance.error || 'repo advance failed' });
        this.liveLog.push(`repo volume advance failed: ${repoAdvance.error}`);
      } else if (repoAdvance && repoAdvance.groupWritable === false) {
        tailErrors.push({ step: 'advance-repo-group-writable', error: repoAdvance.groupWritableError || '.git not group-writable; next engine fetch may EACCES' });
      }
      const postUngate = await tail('post-ungate-health', async () => {
        const deadline = this.finalHealthDeadline();
        return this.pollHealth(operationId, candidateCommit, deadline,
          { containerId: promotedContainer.Id, imageId: candidateImageId,
            startedAt: promotedContainer.State?.StartedAt || null, requireCommit: true });
      });
      const postUngateHealth = {
        passed: !!postUngate?.passed && postUngate?.report?.gated === false,
        gatePresent: this.gate.gatePresent(),
        ...(postUngate?.passed ? {} : { reason: postUngate?.reason || 'post-ungate health not verified' }),
      };
      if (!postUngateHealth.passed || postUngateHealth.gatePresent) {
        if (!tailErrors.some((t) => t.step === 'post-ungate-health')) {
          tailErrors.push({ step: 'post-ungate-health', error: postUngateHealth.reason || 'gate present after clear' });
        }
        this.journal.observation('post-ungate-verify-failed', {
          operationId, ...postUngateHealth,
        });
        // Degraded post-ungate state is operator territory even
        // though promotion is terminal: never report clean while
        // the promoted release is unverified/unhealthy ungated.
        this.needsOperator = true;
      }
      if (tailErrors.length) { this.needsOperator = true; this.needsOperatorCause = `promotion tail degraded: ${tailErrors.map((t) => t.step).join(', ')}`; }
      this.journal.observation('final-steady-state', {
        operationId, currentImageId: candidateImageId, previousImageId: deployed.imageId,
        graceDeadline: new Date(finalAt.getTime() + 5 * 60 * 1000).toISOString(),
        postUngateHealth, repoAdvance: repoAdvance || null, tailErrors,
      });
      return { operationId, outcome: 'promoted', candidateCommit, candidateImageId,
        postUngateHealth, repoAdvance,
        ...(tailErrors.length ? { tailErrors } : {}) };
    } catch (e) {
      this.liveLog.push(`failed during ${phase}: ${e.message}`);
      this.journal.observation('execute-failure', { operationId, phase, error: e.message, logTail: this.liveLog.snapshot().lines });
      // Failure handling by phase: before gate, old container
      // untouched, record failed. After candidate start, rollback
      // decision path. Between gate and candidate, restart previous
      // gated, record failed, clear gate after health.
      // A terminal journal record already exists (e.g. gate clear
      // threw after rolled_back/promoted was recorded): never
      // re-enter rollback/recovery against a terminal operation.
      const terminal = this.terminalJournalOutcome(operationId);
      if (terminal) {
        this.needsOperator = true; this.needsOperatorCause = `terminal ${terminal.outcome} but post-terminal step failed: ${e.message}; attestation/gate reconcile required`;
        this.journal.observation('terminal-gate-reconcile-required', {
          operationId, outcome: terminal.outcome, phase, error: e.message,
          gatePresent: this.gate.gatePresent(),
        });
        return { operationId, outcome: terminal.outcome, reason: terminal.reason || e.message,
          error: e.message, gatePresent: this.gate.gatePresent() };
      }
      if (phase === 'promotion' && finalHealthPassed) {
        // Candidate is healthy and ungated-env recreated; a failure
        // recording/clearing promotion is operator recovery, never a
        // rollback that restores the backup over a healthy release.
        this.needsOperator = true;
        this.journal.observation('promotion-record-failed', {
          operationId, phase, error: e.message,
        });
        return { operationId, outcome: 'recovery', phase,
          error: `promotion health passed but recording failed: ${e.message}` };
      }
      if (candidateStarted && backup) {
        try {
          return await this.rollback({
            operationId, op, deployed, candidateImageId, backup,
            lastHealth, gateObservedUnset, reason: e.message, envSnapshotImage,
          });
        } catch (rbErr) {
          this.needsOperator = true;
          return { operationId, outcome: 'recovery', error: `${e.message}; rollback: ${rbErr.message}` };
        }
      }
      // Gate present counts as gateSet even when setGate threw after
      // writing the gate / entering maintenance (local flag unset).
      if (gateSet || this.gate.gatePresent()) {
        if (candidateStarted && !backup) {
          // Candidate may have migrated with no verified backup:
          // never restart previous over it; gated operator recovery.
          this.needsOperator = true;
          this.journal.observation('candidate-started-no-backup', {
            operationId, phase, error: e.message,
          });
          return { operationId, outcome: 'recovery', error: e.message, phase };
        }
        if (!deployed?.commit) {
          this.needsOperator = true;
          this.journal.observation('gate-recovery-no-deployed', {
            operationId, phase, error: e.message, envSetCandidate,
          });
          return { operationId, outcome: 'recovery', error: e.message, phase };
        }
        try {
          // Reset env to the deployed release + maintenance BEFORE
          // up: env may point at the candidate (envSetCandidate) and
          // a bare up would restart the candidate, not previous.
          await this.tagDeployedForRollback(operationId, deployed);
          const recoveryImageRef = await this.previousImageRef(deployed, envSnapshotImage);
          await this.setPreviousEnvOrFallback(
            operationId, deployed, recoveryImageRef, 'env-set-previous-recovery');
          await this.act('compose-up-previous-recovery', operationId, {},
            () => this.compose.upService());
          const recoveryContainer = await this.captureAppContainer(
            operationId, deployed.imageId, 'previous-recovery');
          // Health of previous BEFORE recording/clearing the gate.
          const recoveryHealth = await this.pollHealth(operationId, deployed.commit,
            this.healthDeadline(),
            { containerId: recoveryContainer.Id, imageId: deployed.imageId });
          if (!recoveryHealth.passed) {
            const recoveryReason = `${e.message}; previous release unhealthy in recovery: ${recoveryHealth.reason}`;
            await this.engine.recordOutcome(operationId, 'recovery', this.opState,
              recoveryReason).catch(() => {});
            this.journal.append('terminal', { operationId, outcome: 'recovery', reason: recoveryReason, phase });
            this.needsOperator = true;
            return { operationId, outcome: 'recovery', error: recoveryReason, phase };
          }
          await this.engine.recordOutcome(operationId, 'failed', this.opState, e.message);
          this.opState = 'failed';
          this.journal.append('terminal', { operationId, outcome: 'failed', reason: e.message, phase });
          await this.clearGateTerminal(operationId, 'failed', summarize(recoveryHealth.report));
        } catch (clearErr) {
          this.needsOperator = true;
          this.journal.observation('gate-clear-failed', { operationId, error: clearErr.message });
          return { operationId, outcome: 'recovery', error: `${e.message}; recovery: ${clearErr.message}` };
        }
        const ungatedRestart = await this.ungatedRestartPrevious(operationId, deployed);
        if (!ungatedRestart.ok) this.needsOperator = true;
        return { operationId, outcome: 'failed', error: e.message, phase, ungatedRestart };
      }
      const recorded = await this.engine.recordOutcome(
        operationId, 'failed', this.opState, e.message).then(() => true).catch(() => false);
      this.journal.append('terminal', { operationId, outcome: 'failed', reason: e.message, phase });
      if (!recorded) {
        // Journal terminal but DB row still nonterminal: attestation
        // will lag latest and strand sign-in unless operator/startup
        // reconciliation heals it — surface, never report clean failed.
        this.needsOperator = true;
        this.journal.observation('outcome-record-failed', {
          operationId, phase, error: e.message, opState: this.opState,
        });
      }
      return { operationId, outcome: 'failed', error: e.message, phase,
        ...(recorded ? {} : { outcomeRecorded: false }) };
    }
  }

  async pollHealth(operationId, candidateCommit, deadline, expectedContainer = null) {
    let gateObservedUnset = false;
    let report = null;
    let httpOk = null;
    let resyncs = 0;
    let containerMismatch = null;
    let identityMismatch = null;
    while (this.clock() <= deadline) {
      // Per-attempt budget: health/container probes are idempotent
      // reads, so cap each attempt (30s max, never past the
      // deadline) and retry inside the 180s window instead of one
      // stalled call eating the whole poll (#80 final health).
      const attemptTimeoutMs = Math.max(1000,
        Math.min(30000, deadline.getTime() - this.clock().getTime()));
      if (!this.gate.gatePresent()) gateObservedUnset = true;
      // Bind health to the exact container compose created: a
      // passing RPC/HTTP probe from a different (old/wrong)
      // container must never count as this candidate's health.
      let containerOk = true;
      if (expectedContainer) {
        const c = await this.docker.findAppContainer(
          this.cfg.projectName, this.cfg.service,
          { timeoutMs: attemptTimeoutMs }).catch(() => null);
        containerOk = !!c && c.Id === expectedContainer.containerId &&
          (!expectedContainer.imageId || c.Image === expectedContainer.imageId) &&
          (!expectedContainer.startedAt ||
            (c.State?.StartedAt || null) === expectedContainer.startedAt);
        containerMismatch = containerOk ? null
          : `app container ${c?.Id ?? 'absent'}/${c?.Image ?? 'absent'}/started ${c?.State?.StartedAt ?? 'absent'} != expected ${expectedContainer.containerId}/${expectedContainer.imageId ?? 'any'}/started ${expectedContainer.startedAt ?? 'any'}`;
        if (c && c.Id === expectedContainer.containerId &&
            c.State?.Running === false && c.State?.Status === 'exited') {
          return { passed: false, report, gateObservedUnset,
            reason: `expected container ${c.Id} exited before health passed; last health: ${healthFailureReason(report, httpOk)}` };
        }
      }
      try {
        report = await this.engine.health(operationId, candidateCommit, this.opState,
          { timeoutMs: attemptTimeoutMs });
        if (this.opState === 'migrating') this.opState = 'validating';
        // Build identity baked into the image (MOLECULE_COMMIT,
        // reported by the engine itself): a passing report from a
        // different build never counts. Required for candidate
        // health; previous-release health tolerates an old engine
        // that predates the field, but never a mismatched one.
        identityMismatch = null;
        if (report.commit && report.commit !== candidateCommit) {
          identityMismatch = `health commit ${report.commit} != expected ${candidateCommit}`;
        } else if (expectedContainer?.requireCommit && !report.commit) {
          identityMismatch = `health report carries no build commit; expected ${candidateCommit}`;
        }
        httpOk = await this.fetchHealth().catch(() => false);
        if (report.passed === true && httpOk && containerOk && !identityMismatch) {
          return { passed: true, report, gateObservedUnset };
        }
        // passed-but-HTTP-down or layer failure: keep polling until
        // deadline (startup may still be settling), reason retained.
      } catch (e) {
        report = { passed: false, error: e.message };
        httpOk = null;
        // expectedState mismatch (e.g. restored DB reverted the
        // operation to maintenance): resync opState to the live
        // state and retry immediately instead of polling a refused
        // signature until the deadline. Bounded.
        const mismatch = parseExpectedStateMismatch(e.message);
        if (mismatch && mismatch.current !== this.opState && resyncs < 5) {
          resyncs++;
          this.journal.observation('health-expected-state-resync', {
            operationId, from: this.opState, to: mismatch.current,
          });
          this.opState = mismatch.current;
          continue;
        }
      }
      const container = await this.docker.findAppContainer(this.cfg.projectName, this.cfg.service,
        { timeoutMs: attemptTimeoutMs }).catch(() => null);
      if (container && container.State && container.State.Running === false &&
          container.State.Status === 'exited') {
        return { passed: false, report, gateObservedUnset,
          reason: `container exited before health passed; last health: ${healthFailureReason(report, httpOk)}` };
      }
      await this.sleep(Math.min(this.cfg.pollMs ?? 2000,
        Math.max(0, deadline.getTime() - this.clock().getTime())));
    }
    return { passed: false, report, gateObservedUnset,
      reason: `health deadline expired; last health: ${healthFailureReason(report, httpOk)}${containerMismatch ? `; container: ${containerMismatch}` : ''}${identityMismatch ? `; identity: ${identityMismatch}` : ''}` };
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
      // NEVER synthesize an operator acknowledgement: the
      // operator-reconcile path requires a real operator ack via
      // its endpoint. A failed clear strands gated + needsOperator
      // for that real reconciliation, journaled here.
      this.needsOperator = true;
      this.journal.observation('gate-clear-failed-operator-required', {
        operationId, operationState, error: e.message,
        gatePresent: this.gate.gatePresent(),
      });
      this.liveLog.push(`gate clear failed (${e.message}); operator reconcile required (no synthetic acknowledgement)`);
      throw e;
    }
  }

  // ---- Step 11: rollback ------------------------------------------
  async rollback(args) {
    const { operationId } = args;
    if (this.rollbackInFlight.has(operationId)) {
      this.journal.observation('rollback-reentrant-joined', { operationId });
      return this.rollbackInFlight.get(operationId);
    }
    const terminal = this.terminalJournalOutcome(operationId);
    if (terminal) {
      this.journal.observation('rollback-reentrant-terminal', {
        operationId, outcome: terminal.outcome,
      });
      return { operationId, outcome: terminal.outcome,
        reason: terminal.reason || 'already terminal; rollback not re-entered' };
    }
    const run = this.rollbackOnce(args)
      .finally(() => { this.rollbackInFlight.delete(operationId); });
    this.rollbackInFlight.set(operationId, run);
    return run;
  }

  async rollbackOnce({ operationId, op, deployed, candidateImageId, backup, lastHealth, gateObservedUnset, reason, envSnapshotImage = null }) {
    const cfg = this.cfg;
    const manifest = op.manifest;
    this.liveLog.setStage('rolling_back');
    this.liveLog.push(`candidate failed: ${reason}; rolling back to previous release…`);
    this.journal.observation('rollback-start', {
      operationId, reason, lastHealth: summarize(lastHealth),
      logTail: this.liveLog.snapshot().lines,
    });
    // Engine may already be down (that is often why we roll back):
    // brief bounded socket wait, then tolerate + journal — the
    // stage record is bookkeeping, rollback itself must proceed.
    await this.setStageWaitingForEngine(operationId, 'rolling_back', {
      deadline: new Date(this.clock().getTime() + (cfg.rollbackStageWaitMs ?? 10000)),
      tolerantOrder: true, maxAttempts: cfg.rollbackStageMaxAttempts ?? 5,
    }).catch((e) => {
      this.journal.observation('rolling-back-stage-unrecorded', {
        operationId, error: e.message, attempts: e.attempts ?? null,
        note: 'engine unreachable at rollback start; proceeding with rollback',
      });
    });
    const candidateContainerBeforeStop = await this.docker.findAppContainer(
      cfg.projectName, cfg.service).catch(() => null);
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
        if (run.exitCode !== 0) {
          throw new Error(`schema helper exit ${run.exitCode}: ${String(run.logs || '').slice(-300)}`);
        }
        const parsed = JSON.parse(run.logs.trim().split('\n').pop());
        candidateSchema = parsed.schemaVersion ?? parsed.version ?? Number(run.logs.trim());
        schemaSource = 'helper-readonly';
      } catch (e) {
        this.journal.observation('schema-evidence-unavailable', { operationId, error: e.message });
      }
    }
    const schemaExp = this.resolveSchemaExpectation(manifest, backup);
    const preSchema = Number.isSafeInteger(manifest.maxRollbackSchema)
      ? manifest.maxRollbackSchema
      : schemaExp.floor;
    let migrationFailed = false;
    if (candidateSchema === null || Number.isNaN(candidateSchema)) {
      // Assume migrated (conservative), never guess migrationFailed.
      // Declared unchanged/data-only (or exact target at the floor)
      // cannot have bumped, so assume the floor there.
      const cannotBump = schemaExp.expectation === 'unchanged' ||
        schemaExp.expectation === 'data-only' ||
        (schemaExp.target !== null && preSchema !== null && schemaExp.target <= preSchema);
      candidateSchema = (!cannotBump && manifest.migrationRequired)
        ? preSchema + 1 : preSchema;
      schemaSource = 'assumed-migrated';
    } else if (candidateSchema === preSchema &&
        (schemaExp.expectation === 'bump' ||
         (schemaExp.hasMigrations && schemaExp.target === null &&
          schemaExp.expectation !== 'data-only') ||
         (schemaExp.target !== null && schemaExp.target > preSchema))) {
      // A real migration was expected but schema did not advance:
      // per-migration atomicity model (D4 step 11). Equal schema
      // with only conservative migrationRequired (Unknown paths,
      // no migrations component), a declared data-only policy, or
      // an exact target at the floor is not a failed migration.
      migrationFailed = true;
    }
    const inputs = {
      candidateSchema,
      maxRollbackSchema: preSchema,
      candidateAcceptedWrites: !!gateObservedUnset,
      migrationFailed,
      verifiedBackupAvailable: !!backup,
    };
    this.journal.observation('rollback-evidence', {
      operationId, ...inputs, schemaSource,
      schemaExpectation: schemaExp.expectation ?? null,
      schemaExpectationError: schemaExp.error ?? null,
    });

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
      const reverified = await this.act('backup-reverify', operationId, { backupName },
        () => this.backupVerifyFn(path.join(cfg.backupsDir, backupName),
          { sqliteBin: cfg.sqliteBin, expectedHash: backup.sha256,
            expectedUid: cfg.expectedEngineUid ?? 10002,
            expectedGid: cfg.expectedRpcGid ?? 10003,
            expectedMode: BACKUP_FILE_MODE }));
      if (reverified.schemaVersion !== backup.schemaVersion) {
        throw new Error(`backup schema ${reverified.schemaVersion} != verified backup schema ${backup.schemaVersion}; refusing restore`);
      }
      await this.assertSoleWriter(operationId, 'before-restore', null);
      const restoreRun = await this.helperOneOff(operationId, 'restore-backup', {
        entrypoint: ['node'],
        cmd: ['/opt/updater/restore.mjs',
          '--backup', `/backups/${backupName}`, '--data-dir', '/data',
          '--expected-sha256', backup.sha256, '--owner-uid', String(cfg.expectedEngineUid),
          '--owner-gid', String(cfg.expectedRpcGid ?? 10003),
          '--expected-schema-version', String(backup.schemaVersion)],
        mounts: [
          { Type: 'volume', Source: cfg.dataVolumeName, Target: '/data', ReadOnly: false },
          { Type: 'volume', Source: cfg.backupsVolumeName, Target: '/backups', ReadOnly: true },
        ],
      });
      if (restoreRun.exitCode !== 0) throw new Error(`restore helper exit ${restoreRun.exitCode}: ${restoreRun.logs.slice(-500)}`);
      this.journal.observation('backup-restored', { operationId, backupSha256: backup.sha256 });
      // Restored DB reverts the operation row to its backup-time
      // state (maintenance): resync opState BEFORE signing health /
      // reconstruction against it, or every call mismatches.
      try {
        const ev = await this.dbEvidence(operationId);
        this.opState = ev.operationState;
      } catch {
        this.opState = 'maintenance';
      }
      this.journal.observation('restore-opstate-resync', {
        operationId, opState: this.opState,
      });
    }

    if (decision === 'restart_previous' || decision === 'restore_backup_then_restart_previous') {
      // Tag exact deployed image under its commit tag first (adopted
      // images may lack it), then env points at a resolvable ref.
      await this.tagDeployedForRollback(operationId, deployed);
      const previousImageRef = await this.previousImageRef(deployed, envSnapshotImage);
      await this.setPreviousEnvOrFallback(
        operationId, deployed, previousImageRef, 'env-set-previous');
      await this.assertSoleWriter(operationId, 'before-previous', null);
      const previousUpStartedAt = this.clock();
      await this.act('compose-up-previous', operationId, {}, () => this.compose.upService());
      const previousContainer = await this.captureAppContainer(
        operationId, deployed.imageId, 'previous',
        { notContainerId: candidateContainerBeforeStop?.Id || null,
          notBefore: previousUpStartedAt });
      const deadline = this.healthDeadline();
      const health = await this.pollHealth(operationId, deployed.commit, deadline,
        { containerId: previousContainer.Id, imageId: deployed.imageId,
          startedAt: previousContainer.State?.StartedAt || null });
      if (!health.passed) {
        const recoveryReason = `candidate failed: ${reason}; previous release failed health after rollback: ${health.reason}`;
        this.liveLog.push(`rollback recovery: ${recoveryReason}; gate stays set, operator reconcile required`);
        await this.engine.recordOutcome(operationId, 'recovery', this.opState,
          recoveryReason).catch(() => {});
        this.journal.append('terminal', { operationId, outcome: 'recovery', decision, reason: recoveryReason });
        this.needsOperator = true;
        return { operationId, outcome: 'recovery', decision, reason: recoveryReason };
      }
      let reconstructed = false;
      if (decision === 'restore_backup_then_restart_previous') {
        reconstructed = await this.reconstructFromJournal(operationId, backup);
      }
      // Reconstruction lands the DB operation in rolled_back
      // (finalState) in its single transaction: recording the
      // outcome again would mismatch/refuse against the terminal
      // row. Skip it when reconstruction succeeded.
      if (!reconstructed) {
        await this.engine.recordOutcome(operationId, 'rolled_back', this.opState, reason);
      }
      this.opState = 'rolled_back';
      this.journal.append('terminal', { operationId, outcome: 'rolled_back', decision, reason });
      await this.clearGateTerminal(operationId, 'rolled_back', summarize(health.report));
      this.liveLog.push('rolled back; gate cleared, restarting previous release ungated…');
      const ungatedRestart = await this.ungatedRestartPrevious(operationId, deployed);
      if (!ungatedRestart.ok) this.needsOperator = true;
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
    // Freeze the reconstruction range on first attempt: the
    // intent record itself (and any retry's records) must not
    // change the rangeHash idempotency key, or a retry after a
    // lost response re-applies audit rows under a new key.
    const prior = this.journal.last((r) => r.kind === 'intent' &&
      r.action === 'audit-reconstruction' && r.operationId === operationId &&
      r.rangeHash && Number.isSafeInteger(r.frozenThroughSeq));
    let records, rangeHash, frozenThroughSeq;
    if (prior) {
      frozenThroughSeq = prior.frozenThroughSeq;
      records = this.journal.forOperation(operationId)
        .filter((r) => r.seq <= frozenThroughSeq &&
          !(r.action === 'audit-reconstruction'));
      rangeHash = prior.rangeHash;
      const recomputed = sha256hex(canonicalJSON(records.map((r) => r.recordHash)));
      if (recomputed !== rangeHash) {
        throw new Error(`frozen reconstruction rangeHash ${rangeHash} != recomputed ${recomputed}; refusing`);
      }
    } else {
      records = this.journal.forOperation(operationId)
        .filter((r) => !(r.action === 'audit-reconstruction'));
      frozenThroughSeq = records.length ? records[records.length - 1].seq : 0;
      rangeHash = sha256hex(canonicalJSON(records.map((r) => r.recordHash)));
    }
    try {
      let expectedState = this.opState || 'none';
      try { expectedState = (await this.dbEvidence(operationId)).operationState; } catch { /* keep */ }
      await this.act('audit-reconstruction', operationId,
        { rangeHash, records: records.length, frozenThroughSeq },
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
      return true;
    } catch (e) {
      this.journal.observation('reconstruction-failed', { operationId, error: e.message, rangeHash, frozenThroughSeq });
      throw e;
    }
  }

  async confirmAppExited(operationId) {
    const deadline = Date.now() + (this.cfg.healthTimeoutMs ?? 180000);
    while (Date.now() < deadline) {
      const c = await this.docker.findAppContainer(this.cfg.projectName, this.cfg.service);
      // Require an explicit exited status (Running=false also covers
      // created/paused/restarting, which are not confirmed exits).
      // Absent container + sole-writer assertion is the only other exit.
      if (!c || (c.State?.Status === 'exited' && c.State?.Running === false)) {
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
    if (snap) {
      // Compare against the DECRYPTED snapshot render (managed
      // image/maintenance normalized away), never current-vs-current.
      // Normalized-hash fallback only if the envelope is unreadable
      // but the journal carries the normalized hash.
      let drift = null;
      try {
        const envelope = JSON.parse(fs.readFileSync(snapshotFile(this.cfg, operationId), 'utf8'));
        const plaintext = openSnapshot(this.keys.snapshotKey, envelope);
        drift = checkDrift(plaintext, rendered);
      } catch (e) {
        if (!snap.normalizedRenderedHash) {
          throw new Error(`compose snapshot unreadable before lifecycle action: ${e.message}`);
        }
        drift = { drift: normalizedRenderedHash(rendered) !== snap.normalizedRenderedHash };
        this.journal.observation('drift-normalized-hash-fallback', {
          operationId, error: e.message,
        });
      }
      if (drift.drift) throw new Error('compose definition drift before lifecycle action');
      if (sha256hex(rendered) !== snap.renderedConfigHash) {
        this.journal.observation('render-changed-managed-only', { operationId });
      }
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

  // Resume the post-promotion tail after a sidecar crash between
  // terminal promoted/gate-clear and final-steady-state. Every
  // step is idempotent (alias moves, retention records, prior
  // backup delete, repo advance, health poll); degraded outcomes
  // set needsOperator and are journaled, never silently clean.
  async resumePromotionTail(operationId) {
    const terminal = this.terminalJournalOutcome(operationId);
    if (!terminal || terminal.outcome !== 'promoted') {
      return { resumed: false, reason: 'no promoted terminal record' };
    }
    const done = this.journal.last((r) => r.kind === 'observation' &&
      r.action === 'final-steady-state' && r.operationId === operationId &&
      !(r.tailErrors && r.tailErrors.length));
    if (done) return { resumed: false, reason: 'promotion tail already complete' };
    // Legacy terminal records (live 35ff) may lack identity;
    // derive it from this operation's other journal records.
    const opRecords = (this.journal.records || [])
      .filter((r) => r.operationId === operationId);
    const derive = (field) => terminal[field] ||
      [...opRecords].reverse().find((r) => r[field])?.[field] || null;
    const candidateCommit = derive('candidateCommit');
    const candidateImageId = derive('candidateImageId');
    const deployedImageId = derive('deployedImageId');
    if ((!candidateCommit || !candidateImageId || !deployedImageId) &&
        !this.gate.gatePresent()) {
      // Identity unrecoverable but this promotion is long
      // superseded (later deployed truth / later terminal op):
      // its tail can no longer affect the serving release, so it
      // must not set needsOperator and block every future update.
      const superseded = (this.journal.records || []).some((r) =>
        r.seq > terminal.seq && r.operationId !== operationId &&
        ((r.kind === 'terminal') ||
         (r.kind === 'operator-acknowledge' &&
          r.action === 'bootstrap-promoted' && r.runningCommit)));
      if (superseded) {
        const already = this.journal.last((r) =>
          r.action === 'promotion-tail-legacy-superseded' &&
          r.operationId === operationId);
        if (!already) {
          this.journal.observation('promotion-tail-legacy-superseded', {
            operationId, terminalSeq: terminal.seq,
            note: 'legacy promoted terminal lacks identity and is superseded by later deployed truth/terminal operation; tail not resumed',
          });
        }
        return { resumed: false, legacySuperseded: true, degraded: false, tailErrors: [] };
      }
    }
    const tailErrors = [];
    const tail = async (step, fn) => {
      try { return await fn(); } catch (err) {
        tailErrors.push({ step, error: err.message });
        this.journal.observation('promotion-tail-failed', {
          operationId, step, error: err.message, resumed: true,
        });
        return null;
      }
    };
    if (this.gate.gatePresent()) {
      tailErrors.push({ step: 'post-ungate-gate-verify', error: 'gate file present after promoted terminal' });
    }
    if (!candidateCommit || !candidateImageId || !deployedImageId) {
      tailErrors.push({ step: 'promotion-tail-evidence',
        error: `terminal record lacks candidate/deployed identity (${candidateCommit}/${candidateImageId}/${deployedImageId})` });
    } else {
      const finalAt = this.clock();
      await tail('alias-current', () => this.retention.moveAlias('current', candidateImageId, operationId));
      await tail('alias-previous', () => this.retention.moveAlias('previous', deployedImageId, operationId));
      await tail('alias-staged', () => this.retention.moveAlias('staged', candidateImageId, operationId));
      await tail('retention-current', () => this.retention.recordRetained({
        imageId: candidateImageId, role: 'current',
        deadlineISO: new Date(finalAt.getTime() + 365 * 24 * 3600 * 1000).toISOString(), operationId,
      }));
      await tail('retention-rollback', () => this.retention.recordRetained({
        imageId: deployedImageId, role: 'rollback',
        deadlineISO: new Date(finalAt.getTime() + 5 * 60 * 1000).toISOString(), operationId,
      }));
      await tail('delete-prior-backup', () => this.deletePriorBackup(operationId));
      const repoAdvance = await tail('advance-repo',
        () => this.advanceRepoVolume(operationId, candidateCommit));
      if (repoAdvance && !repoAdvance.ok) {
        tailErrors.push({ step: 'advance-repo', error: repoAdvance.error || 'repo advance failed' });
      }
      const postUngate = await tail('post-ungate-health', async () => {
        const container = await this.docker.findAppContainer(this.cfg.projectName, this.cfg.service);
        if (!container) throw new Error('promoted app container absent');
        const deadline = this.finalHealthDeadline();
        return this.pollHealth(operationId, candidateCommit, deadline,
          { containerId: container.Id, imageId: candidateImageId,
            startedAt: container.State?.StartedAt || null, requireCommit: true });
      });
      if (!postUngate?.passed) {
        if (!tailErrors.some((t) => t.step === 'post-ungate-health')) {
          tailErrors.push({ step: 'post-ungate-health',
            error: postUngate?.reason || 'post-ungate health not verified on resume' });
        }
      }
      this.journal.observation('final-steady-state', {
        operationId, currentImageId: candidateImageId, previousImageId: deployedImageId,
        resumed: true, tailErrors,
        postUngateHealth: { passed: !!postUngate?.passed && postUngate?.report?.gated === false, gatePresent: this.gate.gatePresent() },
      });
    }
    if (tailErrors.length) {
      this.needsOperator = true;
      this.needsOperatorCause = `promotion tail degraded: ${tailErrors.map((t) => t.step).join(', ')}`;
    } else if (!this.gate.gatePresent()) {
      // Clean resumed tail on an ungated deployment auto-clears a
      // tail-caused needsOperator instead of blocking future runs
      // until shell recovery (DeepSeek E2E audit C4).
      this.needsOperator = false;
      this.needsOperatorCause = null;
    }
    this.journal.observation('promotion-tail-resumed', {
      operationId, degraded: tailErrors.length > 0, tailErrors,
    });
    return { resumed: true, degraded: tailErrors.length > 0, tailErrors };
  }

  async deletePriorBackup(operationId) {
    // Verified backup deleted after the NEXT successful final
    // promotion (D5/D7): remove backups of earlier operations.
    const priors = this.journal.find((r) => r.kind === 'backup-verified' && r.operationId !== operationId);
    for (const p of priors) {
      let file;
      try {
        file = safeBackupPath(this.cfg.backupsDir, p.backupName);
        assertRegularBackupFile(file);
      } catch (e) {
        if (e.code === 'ENOENT') continue;
        this.journal.observation('backup-delete-refused-unsafe', {
          operationId, backupName: p.backupName, error: e.message,
        });
        continue;
      }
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
        const r = await git(['checkout', '--detach', candidateCommit], 180000);
        if (r.code !== 0) {
          throw new Error(`repo checkout ${candidateCommit} failed (${r.code}): ${(r.stderr || r.stdout || '').slice(0, 500)}`);
        }
        const head = await git(['rev-parse', 'HEAD'], 180000);
        const headCommit = (head.stdout || '').trim();
        if (head.code !== 0 || headCommit !== candidateCommit) {
          throw new Error(`repo HEAD ${headCommit || '(unreadable)'} != advanced commit ${candidateCommit}`);
        }
        // Group-writable .git for engine fetch (best-effort: the
        // sidecar owns the seeded tree; failure is reported in the
        // result, not hidden, but does not undo a verified HEAD).
        const chmod = await this.runner(['chmod', '-R', 'g+rwX', path.join(this.cfg.repoDir, '.git')],
          { cwd: this.cfg.repoDir, timeoutMs: 180000 }).catch((e) => ({ code: 1, stderr: e.message }));
        // Truthful groupWritable: on adopted repos .git is
        // 10002-owned and the sidecar (10003, no FOWNER) cannot
        // chmod it — but adoption seeds it group-writable, so
        // verify the actual mode instead of reporting a
        // permanently-false criterion. chmod success OR already
        // group-writable (dir + HEAD) counts, with the basis named.
        let alreadyGroupWritable = false;
        try {
          const gitSt = fs.lstatSync(path.join(this.cfg.repoDir, '.git'));
          const headSt = fs.lstatSync(path.join(this.cfg.repoDir, '.git', 'HEAD'));
          alreadyGroupWritable = (gitSt.mode & 0o020) !== 0 && (headSt.mode & 0o020) !== 0;
        } catch { /* basis stays chmod-only */ }
        const groupWritable = chmod.code === 0 || alreadyGroupWritable;
        return { advancedTo: candidateCommit, head: headCommit,
          groupWritable,
          groupWritableBasis: chmod.code === 0 ? 'chmod' : alreadyGroupWritable ? 'already-group-writable' : 'none',
          ...(groupWritable ? {} : { groupWritableError: (chmod.stderr || '').slice(0, 300) }) };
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
