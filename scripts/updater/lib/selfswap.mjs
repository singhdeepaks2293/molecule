// #80 GUI updater self-swap: pull -> rebuild updater -> recreate
// updater -> (promotion by orchestrator) -> bounded prune, all from
// Settings -> Updates. A container cannot recreate itself, so the
// old sidecar builds the candidate updater image, journals intent
// with exact image/container IDs, and spawns a detached helper
// (candidate image, docker.sock + journal volume only) that performs
// the swap. Every Docker mutation is preceded by an fsynced state
// record (intent) in the journal volume and followed by an outcome
// record; the surviving sidecar folds the state file into the
// hash-chained journal on startup. Ambiguous state (Docker reality
// matches neither old nor candidate) stops at operator-recovery:
// nothing is deleted and prune never runs.
import fs from 'node:fs';
import path from 'node:path';
import http from 'node:http';
import { canonicalJSON, sha256hex, nowISO, fsyncDir } from './canonical.mjs';
import { scrubLogLine } from './livelog.mjs';
import { updateEnvCas } from './envfile.mjs';
import { runArgvChecked } from './compose.mjs';

export const SELFSWAP_STATE_FILE = 'selfswap-state.json';
export const SELFSWAP_ACTIVE_PHASES = ['pull', 'build-updater', 'intent-prepared',
  'helper-started', 'stop-old', 'rename-old', 'create-new', 'start-new',
  'health', 'retag', 'remove-old', 'rollback'];
export const SELFSWAP_TERMINAL_PHASES = ['complete', 'rolled-back', 'failed', 'operator-recovery', 'skipped'];
// Helper restart policy (#80 round 2, ChatGPT+Qwen reconciled):
// unless-stopped, so a daemon/host restart while the helper was
// running resumes the swap even when no sidecar is alive to
// relaunch it (mid stop-old/create-new) — on-failure does not
// guarantee that. The loop hazard of unless-stopped (it restarts
// on ANY exit, including terminal exit 0) is removed by the
// helper itself: before exiting on a terminal phase it disarms
// its own policy to 'no' via the Docker API
// (disarmHelperRestartPolicy), then exits 0. If disarm fails, the
// restart simply re-reads the terminal state and retries the
// disarm — no Docker mutations re-run. Non-terminal exceptions
// exit non-zero and resume; the helper bounds repeated
// exceptions (attempt counter in the journal dir, disarm after
// 5) so a crash loop terminates instead of spinning.
export const HELPER_RESTART_POLICY = { Name: 'unless-stopped' };
export const HELPER_MAX_EXCEPTION_ATTEMPTS = 5;
export const HELPER_ATTEMPTS_FILE = 'selfswap-helper-attempts.json';
export const helperAttemptsPath = (journalDir) => path.join(journalDir, HELPER_ATTEMPTS_FILE);
// Exception-attempt counter keyed by operation (#80 round 3, Qwen):
// an unkeyed counter survived an exhausted helper (disarm+exit 0 is
// not terminal-phase cleanup) and the NEXT operation's first
// exception read attempts>=max and disarmed immediately. A counter
// for a different (or legacy unkeyed) operation never counts here.
export function recordHelperExceptionAttempt(journalDir, operationId, error) {
  let attempts = 1;
  try {
    const prev = JSON.parse(fs.readFileSync(helperAttemptsPath(journalDir), 'utf8'));
    if (prev.operationId && prev.operationId === operationId) {
      attempts = (Number(prev.attempts) || 0) + 1;
    }
  } catch { /* first failure for this operation */ }
  try {
    fs.mkdirSync(journalDir, { recursive: true });
    fs.writeFileSync(helperAttemptsPath(journalDir),
      JSON.stringify({ operationId: operationId || null, attempts, error }) + '\n');
  } catch { /* journal unwritable: restart policy still bounds via operator */ }
  return attempts;
}
// Reset on spawn of a NEW operation's helper (starter path) and on
// terminal exit; a same-operation relaunch must NOT reset, or the
// crash-loop bound is defeated. Stale/legacy files are cleared.
export function resetHelperAttempts(journalDir, operationId = null) {
  try {
    if (operationId) {
      const prev = JSON.parse(fs.readFileSync(helperAttemptsPath(journalDir), 'utf8'));
      if (prev.operationId === operationId) return false;
    }
  } catch { /* absent/unreadable: clear below */ }
  fs.rmSync(helperAttemptsPath(journalDir), { force: true });
  return true;
}
export const CHECKSUM_KEYS = ['DOCKER_CLI_SHA256', 'COMPOSE_CLI_SHA256'];
const SHA256_RE = /^[0-9a-f]{64}$/;
const COMMIT_RE = /^[0-9a-f]{40}$/;

export const selfswapStatePath = (journalDir) => path.join(journalDir, SELFSWAP_STATE_FILE);

export function readSelfSwapState(journalDir) {
  const file = selfswapStatePath(journalDir);
  if (!fs.existsSync(file)) return null;
  try { return JSON.parse(fs.readFileSync(file, 'utf8')); }
  catch (e) { return { phase: 'operator-recovery', error: `selfswap state unreadable: ${e.message}`, logTail: [] }; }
}

// Atomic fsynced state write: temp + fsync + rename + fsync dir, so a
// kill at any boundary leaves either the previous or the new record.
export function writeSelfSwapState(journalDir, state) {
  fs.mkdirSync(journalDir, { recursive: true });
  const file = selfswapStatePath(journalDir);
  const tmp = `${file}.tmp-${process.pid}`;
  const fd = fs.openSync(tmp, 'w', 0o600);
  try { fs.writeSync(fd, canonicalJSON(state) + '\n'); fs.fsyncSync(fd); }
  finally { fs.closeSync(fd); }
  fs.renameSync(tmp, file);
  fsyncDir(journalDir);
  return state;
}

export function parseEnvFile(content) {
  const out = {};
  for (const line of String(content || '').split('\n')) {
    const m = line.match(/^\s*(?:export\s+)?([A-Za-z_][A-Za-z0-9_]*)\s*=(.*)$/);
    if (m) out[m[1]] = m[2].trim().replace(/^["']|["']$/g, '');
  }
  return out;
}

// Checksums fail closed: both must be exact sha256 hex from .env or
// the sidecar environment; values sourced only from the environment
// are persisted into .env atomically (CAS, exact ownership) before
// any build, so the next GUI rebuild does not depend on a shell
// export. Never invented, never skipped.
export function resolveChecksums({ envPath, env = {}, operatorUid = null, journal = null, operationId = null }) {
  const fromFile = fs.existsSync(envPath) ? parseEnvFile(fs.readFileSync(envPath, 'utf8')) : {};
  const values = {}; const persist = {};
  for (const k of CHECKSUM_KEYS) {
    const v = (fromFile[k] || env[k] || '').toLowerCase();
    if (!SHA256_RE.test(v)) {
      throw new Error(`${k} is missing or not a sha256 hex digest in .env/environment; refusing GUI updater rebuild (checksums fail closed)`);
    }
    values[k] = v;
    if (fromFile[k]?.toLowerCase() !== v) persist[k] = v;
  }
  if (Object.keys(persist).length) {
    updateEnvCas(envPath, persist, { operatorUid, journal, operationId });
  }
  return values;
}

function containerName(c) { return (c?.Name || c?.Names?.[0] || '').replace(/^\//, ''); }

// Normalized config identity: the fields that must survive a swap /
// rollback exactly (image excluded — that is what changes).
export function configIdentity(inspect, { imageEnv = [], imageLabels = {} } = {}) {
  const cfg = inspect?.Config || {}; const host = inspect?.HostConfig || {};
  // Image-baked identity (MOLECULE_COMMIT env, OCI revision label,
  // injected updater identity) changes with the image by design and
  // must not break config identity across swap/rollback (#80 P1:
  // replacement inherited the OLD commit env/label, so the candidate
  // container reported a stale revision and hash comparisons were
  // comparing identity, not configuration).
  // Base-image env/labels are subtracted the same way (#80 round 2
  // P2, Qwen): bases are tag-pinned (node:24-bookworm-slim), so a
  // base refresh between the old build and the candidate changes
  // inherited NODE_VERSION/PATH/etc. in the candidate container's
  // merged Config.Env — hashing those rolled back a healthy
  // candidate on config-hash mismatch. Only exact entries the
  // container's own image declares are subtracted; operator/compose
  // env (not in the image, or overridden to a different value)
  // still hashes exactly. Known limitation (#80 round 3, Qwen):
  // Docker inspect merges image+operator env, so an operator entry
  // explicitly set EQUAL to the image default is indistinguishable
  // from inheritance and is subtracted/dropped the same way — the
  // candidate image's (possibly changed) default then wins. There
  // is no inspect field recording env provenance, so preserving
  // that case is not feasible from container reality alone;
  // operators who must pin a value across swaps should set it to a
  // non-default value or re-assert it in compose after promotion.
  const inheritedEnv = new Set(imageEnv || []);
  const env = (cfg.Env || []).filter((e) =>
    !inheritedEnv.has(e) &&
    !/^(MOLECULE_UPDATER_(IMAGE_ID|COMMIT)|MOLECULE_COMMIT)=/.test(e)).sort();
  return {
    env, labels: Object.fromEntries(Object.entries(cfg.Labels || {})
      .filter(([k, v]) => k !== 'molecule.update.selfswap' &&
        k !== 'org.opencontainers.image.revision' &&
        // Compose discovery labels are identity, not configuration:
        // replacementSpec (re)asserts them below, so a legacy
        // canonical container missing them (live 7e2f5be: running
        // molecule-molecule-updater-1 without compose.service, only
        // the retained previous carried it) must hash equal to its
        // replacement or the swap rolls back on config mismatch.
        k !== 'com.docker.compose.project' &&
        k !== 'com.docker.compose.service' &&
        k !== 'com.docker.compose.container-number' &&
        !(k in (imageLabels || {}) && imageLabels[k] === v))),
    entrypoint: cfg.Entrypoint || null,
    cmd: cfg.Cmd || null, user: cfg.User || '',
    binds: [...(host.Binds || [])].sort(),
    mounts: (host.Mounts || []).map((m) => `${m.Type}:${m.Source || m.Name || ''}:${m.Target}:${m.ReadOnly ? 'ro' : 'rw'}`).sort(),
    capAdd: [...(host.CapAdd || [])].sort(), capDrop: [...(host.CapDrop || [])].sort(),
    groupAdd: [...(host.GroupAdd || [])].sort(),
    securityOpt: [...(host.SecurityOpt || [])].sort(),
    restart: host.RestartPolicy?.Name || '', readOnly: !!host.ReadonlyRootfs,
    networks: Object.keys(inspect?.NetworkSettings?.Networks || {}).sort(),
  };
}
export const configHash = (inspect, opts) => sha256hex(canonicalJSON(configIdentity(inspect, opts)));

// Create-spec for the replacement updater: old container's exact
// config, candidate image, identity env for the health gate, network
// aliases preserved (molecule-updater DNS on the internal network).
export function replacementSpec(oldInspect, { candidateImageId, candidateCommit,
    oldImageEnv = [], oldImageLabels = {}, projectName = null }) {
  const cfg = oldInspect.Config || {}; const host = oldInspect.HostConfig || {};
  // Drop env/labels inherited from the OLD image (#80 round 2 P2):
  // copying them into the spec would pin stale base values
  // (NODE_VERSION etc.) over the candidate image's own defaults.
  // Operator/compose entries survive; candidate image defaults
  // merge in at create.
  const inheritedEnv = new Set(oldImageEnv || []);
  const env = (cfg.Env || []).filter((e) =>
    !inheritedEnv.has(e) &&
    !/^(MOLECULE_UPDATER_(IMAGE_ID|COMMIT)|MOLECULE_COMMIT)=/.test(e));
  const labels = Object.fromEntries(Object.entries(cfg.Labels || {})
    .filter(([k, v]) => !(k in (oldImageLabels || {}) && oldImageLabels[k] === v)));
  // Compose discovery labels must survive (and be restored if a
  // previous replacement dropped them): ownContainer() finds the
  // canonical updater by project+service, so a replacement without
  // them is invisible to the NEXT swap while the retained previous
  // still matches — live failure at 7e2f5be ("only a retained
  // previous updater container exists"). Never subject to the
  // image-label subtraction above; project derives from the caller,
  // the old label, or the canonical container name.
  const oldName = containerName(oldInspect);
  const nameMatch = oldName.match(/^(.*)-molecule-updater-(\d+)$/);
  const composeProject = projectName ||
    labels['com.docker.compose.project'] ||
    cfg.Labels?.['com.docker.compose.project'] ||
    nameMatch?.[1] || null;
  if (composeProject) labels['com.docker.compose.project'] = composeProject;
  labels['com.docker.compose.service'] = 'molecule-updater';
  const containerNumber = labels['com.docker.compose.container-number'] ||
    cfg.Labels?.['com.docker.compose.container-number'] || nameMatch?.[2] || null;
  if (containerNumber) {
    labels['com.docker.compose.container-number'] = String(containerNumber);
  }
  env.push(`MOLECULE_UPDATER_IMAGE_ID=${candidateImageId}`);
  env.push(`MOLECULE_UPDATER_COMMIT=${candidateCommit}`);
  env.push(`MOLECULE_COMMIT=${candidateCommit}`);
  const endpoints = {};
  for (const [net, ep] of Object.entries(oldInspect.NetworkSettings?.Networks || {})) {
    endpoints[net] = { Aliases: [...new Set([...(ep.Aliases || []), 'molecule-updater'])] };
  }
  return {
    Image: candidateImageId,
    Env: env,
    Labels: { ...labels, 'molecule.update.selfswap': 'true',
      'org.opencontainers.image.revision': candidateCommit },
    Entrypoint: cfg.Entrypoint || undefined,
    Cmd: cfg.Cmd || undefined,
    User: cfg.User || undefined,
    HostConfig: {
      Binds: host.Binds || undefined, Mounts: host.Mounts || undefined,
      CapAdd: host.CapAdd || undefined, CapDrop: host.CapDrop || undefined,
      GroupAdd: host.GroupAdd || undefined, SecurityOpt: host.SecurityOpt || undefined,
      RestartPolicy: host.RestartPolicy || { Name: 'unless-stopped' },
      ReadonlyRootfs: !!host.ReadonlyRootfs, Tmpfs: host.Tmpfs || undefined,
      PidsLimit: host.PidsLimit || undefined, Memory: host.Memory || undefined,
      NanoCpus: host.NanoCpus || undefined,
      NetworkMode: host.NetworkMode && host.NetworkMode !== 'default' ? host.NetworkMode : undefined,
    },
    NetworkingConfig: Object.keys(endpoints).length ? { EndpointsConfig: endpoints } : undefined,
  };
}

export function helperSpec({ candidateImageId, operationId, journalVolume, projectDirectory,
                             socketGid = null, internalNetwork = null }) {
  const mounts = [
    { Type: 'bind', Source: '/var/run/docker.sock', Target: '/var/run/docker.sock' },
    { Type: 'volume', Source: journalVolume, Target: '/journal' },
  ];
  if (projectDirectory) mounts.push({ Type: 'bind', Source: projectDirectory, Target: projectDirectory });
  return {
    Image: candidateImageId,
    User: '10003:10003',
    Entrypoint: ['node', '/opt/updater/selfswap-helper.mjs'],
    Env: ['MOLECULE_UPDATER_JOURNAL_DIR=/journal'],
    Labels: {
      'molecule.update.selfswap-helper': 'true',
      'molecule.update.selfswap-operation': operationId,
      // Deliberately NOT molecule.update.helper=true: orphan cleanup
      // must never kill the swap helper mid-handover.
    },
    HostConfig: {
      Mounts: mounts,
      CapDrop: ['ALL'],
      GroupAdd: socketGid ? [String(socketGid)] : undefined,
      SecurityOpt: ['no-new-privileges:true'],
      ReadonlyRootfs: true,
      Tmpfs: { '/tmp': 'rw,noexec,nosuid,size=64m' },
      RestartPolicy: { ...HELPER_RESTART_POLICY },
      NetworkMode: internalNetwork || undefined,
    },
  };
}

// Arm unless-stopped on the helper before starting/accepting it —
// adopted (possibly created under RestartPolicy=no) and newly
// created alike (#80 round 3, ChatGPT P1). FAIL-CLOSED: update
// alone proves nothing (a daemon may accept then not apply, and
// the old best-effort catch silently started helpers a host/daemon
// restart would strand mid-swap with no sidecar alive). The policy
// is verified by inspect of the exact helper ID; any unavailable
// update/inspect or a policy other than unless-stopped throws and
// callers must not start/accept the helper, settling the swap in
// operator-recovery instead.
export async function armHelperRestartPolicy(docker, helperId) {
  const fail = (reason) => {
    const e = new Error(`helper restart policy not armed: ${reason}; refusing to start/accept helper ${helperId || '(unknown)'}`);
    e.code = 'HELPER_RESTART_POLICY_UNARMED'; e.operatorRecovery = true;
    return e;
  };
  if (!helperId) throw fail('helper id unknown');
  if (typeof docker?.updateRestartPolicy !== 'function') {
    throw fail('updateRestartPolicy unavailable');
  }
  if (typeof docker?.inspectContainer !== 'function') {
    throw fail('inspectContainer unavailable; cannot verify policy');
  }
  try {
    await docker.updateRestartPolicy(helperId, { ...HELPER_RESTART_POLICY });
  } catch (e) { throw fail(`update failed: ${e.message}`); }
  let inspect;
  try { inspect = await docker.inspectContainer(helperId); }
  catch (e) { throw fail(`inspect after update failed: ${e.message}`); }
  if (!inspect || (inspect.Id && inspect.Id !== helperId)) {
    throw fail(`inspect returned ${inspect?.Id || 'nothing'} != helper ${helperId}`);
  }
  const policy = inspect.HostConfig?.RestartPolicy?.Name || null;
  if (policy !== HELPER_RESTART_POLICY.Name) {
    throw fail(`inspect shows RestartPolicy=${policy || '(none)'} != ${HELPER_RESTART_POLICY.Name}`);
  }
  return { armed: true, policy };
}

// Disarm before terminal exit: unless-stopped would otherwise
// restart a finished helper forever. Called by the helper on
// itself (hostname = container ID) for every terminal phase.
export async function disarmHelperRestartPolicy(docker, helperId) {
  if (!helperId || typeof docker?.updateRestartPolicy !== 'function') {
    return { disarmed: false, reason: 'updateRestartPolicy unavailable' };
  }
  await docker.updateRestartPolicy(helperId, { Name: 'no' });
  return { disarmed: true };
}

async function defaultHealthProbe({ expectedImageId, expectedCommit, journalSeqAtIntent,
                                    allowUnidentifiedIdentity = false, identityLabel = 'candidate' }) {
  const body = await new Promise((resolve, reject) => {
    const req = http.get('http://molecule-updater:8791/status', { timeout: 5000 }, (res) => {
      let data = ''; res.on('data', (c) => { data += c; });
      res.on('end', () => { try { resolve(JSON.parse(data)); } catch (e) { reject(e); } });
    });
    req.on('timeout', () => req.destroy(new Error('status probe timed out')));
    req.on('error', reject);
  });
  return verifyHealthStatus(body, { expectedImageId, expectedCommit, journalSeqAtIntent,
    allowUnidentifiedIdentity, identityLabel });
}

// Health gate identity: the answering sidecar must be the expected
// updater (exact image ID + commit), journal verified and at/after
// the swap intent, adopted, and not already demanding an operator.
// Rollback exception (live #80): the restored previous updater was
// created by Compose/manual bootstrap, so it carries no
// MOLECULE_UPDATER_IMAGE_ID/COMMIT identity env and reports null —
// comparing that against the expected previous image sent every
// rollback to operator-recovery. The helper has already proved the
// restored container's exact image + config via Docker inspect
// before starting it, so for the previous updater only, a null
// identity is accepted; any non-null identity must still match the
// previous image/commit exactly (a candidate still answering fails).
// The candidate gate never allows unidentified identity: the
// replacement spec injects it.
export function verifyHealthStatus(status, { expectedImageId, expectedCommit, journalSeqAtIntent = 0,
                                              allowUnidentifiedIdentity = false, identityLabel = 'candidate' }) {
  const problems = [];
  if (!status || typeof status !== 'object') problems.push('status unavailable');
  else {
    const imageUnidentified = status.updaterImageId == null && allowUnidentifiedIdentity;
    if (!imageUnidentified && status.updaterImageId !== expectedImageId) {
      problems.push(`updater image ${status.updaterImageId} != ${identityLabel} ${expectedImageId}`);
    }
    const commitUnidentified = status.updaterCommit == null && allowUnidentifiedIdentity;
    if (expectedCommit && !commitUnidentified && status.updaterCommit !== expectedCommit) {
      problems.push(`updater commit ${status.updaterCommit} != ${identityLabel} ${expectedCommit}`);
    }
    if (status.journal?.error) problems.push(`journal error: ${status.journal.error}`);
    if ((status.journal?.records ?? 0) < journalSeqAtIntent) problems.push('journal behind swap intent');
    if (!status.adopted) problems.push('sidecar not adopted');
    if (status.needsOperator) problems.push(`needsOperator: ${status.needsOperatorCause || 'unknown'}`);
  }
  return { ok: problems.length === 0, problems, status: status || null };
}

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

// Helper create with timeout reconciliation (live #80: create timed
// out after the candidate build; the daemon may or may not have
// created the named helper). On timeout/409, poll by exact name:
// adopt only an exact match (candidate image + this operation's
// helper labels); a same-operation, non-running helper with a wrong
// image is removed and recreated once; anything else under the name
// fails closed and is never deleted. If nothing appears, one clean
// retry (a late-landing first create then surfaces as 409 and is
// adopted by the same check).
export async function createSelfSwapHelper({ docker, name, spec, operationId, candidateImageId,
    timeoutMs = 180000, lookupAttempts = 45, lookupPollMs = 2000, sleepFn = sleep }) {
  const findByName = async () => {
    // Per-attempt cap: poll by name for ~90s, never let one stalled
    // list/inspect (generic budget now 180s) eat the whole lookup.
    const list = await docker.listContainers({ all: true, timeoutMs: 30000 });
    const hit = (list || []).find((c) => containerName(c) === name ||
      (c.Names || []).some((n) => n.replace(/^\//, '') === name));
    return hit ? docker.inspectContainer(hit.Id, { timeoutMs: 30000 }) : null;
  };
  const problemsOf = (c) => {
    const problems = [];
    if (containerName(c) !== name) problems.push(`name ${containerName(c)} != ${name}`);
    if (c.Image !== candidateImageId) problems.push(`image ${c.Image} != candidate ${candidateImageId}`);
    const labels = c.Config?.Labels || {};
    if (labels['molecule.update.selfswap-helper'] !== 'true') problems.push('missing selfswap-helper label');
    if (labels['molecule.update.selfswap-operation'] !== operationId) {
      problems.push(`operation label ${labels['molecule.update.selfswap-operation']} != ${operationId}`);
    }
    return problems;
  };
  const pollByName = async () => {
    let lastError = null;
    for (let i = 0; i < lookupAttempts; i++) {
      try {
        const found = await findByName();
        if (found) return found;
      } catch (e) { lastError = e; /* daemon busy: keep polling */ }
      if (i + 1 < lookupAttempts && lookupPollMs) await sleepFn(lookupPollMs);
    }
    if (lastError) throw lastError;
    return null;
  };
  let cleaned = false;
  for (let attempt = 0; attempt < 2; attempt++) {
    try {
      const created = await docker.createContainer(name, spec, { timeoutMs });
      return { Id: created.Id || created.id, adopted: false,
        retried: attempt > 0 || cleaned, running: false };
    } catch (e) {
      if (!(e.timeout || /timed out/i.test(e.message || '') || e.status === 409)) throw e;
      const found = await pollByName().catch((lookupError) => {
        throw new Error(`helper create ${e.status === 409 ? 'conflicted' : 'timed out'} (${e.message}) `
          + `and name lookup failed (${lookupError.message}); refusing to guess`);
      });
      if (found) {
        const problems = problemsOf(found);
        if (!problems.length) {
          return { Id: found.Id, adopted: true, retried: attempt > 0 || cleaned,
            running: !!found.State?.Running };
        }
        const labels = found.Config?.Labels || {};
        const ours = labels['molecule.update.selfswap-helper'] === 'true'
          && labels['molecule.update.selfswap-operation'] === operationId;
        if (ours && !found.State?.Running && !cleaned && attempt === 0) {
          await docker.removeContainer(found.Id);
          cleaned = true;
          continue;
        }
        throw new Error(`container ${name} (${found.Id}) already exists but is not this `
          + `operation's helper (${problems.join('; ')}); refusing to adopt or delete it`);
      }
      if (attempt === 1) {
        throw new Error(`helper container create failed twice and ${name} does not exist `
          + `after reconciliation (last error: ${e.message})`);
      }
      // Nothing under the name: clean retry once.
    }
  }
  throw new Error(`helper container ${name} could not be created`); // unreachable
}

// The helper-side state machine. Pure over injected docker/health so
// kill-boundary tests can crash between every transition and resume.
export class SelfSwapMachine {
  constructor({ docker, journalDir, healthProbe = defaultHealthProbe,
                healthTimeoutMs = 300000, pollMs = 2000, clock = () => new Date(),
                crashAfter = null }) {
    this.docker = docker; this.journalDir = journalDir;
    this.healthProbe = healthProbe; this.healthTimeoutMs = healthTimeoutMs;
    this.pollMs = pollMs; this.clock = clock; this.crashAfter = crashAfter;
  }
  load() { return readSelfSwapState(this.journalDir); }
  save(state, phase, message) {
    state.phase = phase; state.updatedAt = nowISO(this.clock());
    if (message) {
      state.logTail = [...(state.logTail || []), scrubLogLine(`— ${phase}: ${message}`)].slice(-200);
    }
    writeSelfSwapState(this.journalDir, state);
    if (this.crashAfter === phase) throw new Error(`simulated crash after ${phase}`);
    return state;
  }
  async byName(name, { timeoutMs = null } = {}) {
    const opts = timeoutMs ? { timeoutMs } : {};
    const list = await this.docker.listContainers({ all: true, ...opts });
    const hit = (list || []).find((c) => containerName(c) === name ||
      (c.Names || []).some((n) => n.replace(/^\//, '') === name));
    return hit ? this.docker.inspectContainer(hit.Id, opts) : null;
  }
  // Config hash with the container's OWN image env/labels
  // subtracted (#80 round 2 P2): state.configHash was computed the
  // same way from the old container + old image, so a base-image
  // refresh between builds cannot mismatch a healthy candidate,
  // and the restored previous hashes against the old image again.
  // Legacy states without recorded image env hash unsubtracted on
  // both sides (configEnvSubtracted !== true).
  hashFor(state, inspect) {
    if (state.configEnvSubtracted !== true) return configHash(inspect);
    const isCandidate = inspect?.Image && inspect.Image === state.candidateImageId;
    return configHash(inspect, {
      imageEnv: isCandidate ? (state.candidateImageEnv || []) : (state.oldImageEnv || []),
      imageLabels: isCandidate ? (state.candidateImageLabels || {}) : (state.oldImageLabels || {}),
    });
  }
  async waitHealth(state, imageId, commit, opts = {}) {
    const deadline = Date.now() + this.healthTimeoutMs;
    let last = null;
    while (Date.now() <= deadline) {
      try {
        last = await this.healthProbe({ expectedImageId: imageId, expectedCommit: commit,
          journalSeqAtIntent: state.journalSeqAtIntent || 0, ...opts });
        if (last.ok) return last;
      } catch (e) { last = { ok: false, problems: [e.message] }; }
      if (this.pollMs) await sleep(this.pollMs);
    }
    return last || { ok: false, problems: ['health probe never answered'] };
  }
  ambiguous(state, why) {
    state.error = why; state.needsOperator = true;
    return this.save(state, 'operator-recovery',
      `${why}; nothing deleted, prune refused — operator recovery required`);
  }
  // Reconcile Docker reality against the journaled intent. Returns
  // 'proceed' | 'rollback' | terminal state. Any reality matching
  // neither old nor candidate is ambiguous.
  async reconcile(state) {
    const canonical = await this.byName(state.containerName);
    const previous = await this.byName(state.previousName);
    const known = new Set([state.oldContainerId, state.newContainerId].filter(Boolean));
    for (const c of [canonical, previous]) {
      if (c && !known.has(c.Id) && c.Image !== state.oldImageId && c.Image !== state.candidateImageId) {
        return this.ambiguous(state, `container ${containerName(c)} (${c.Id}) image ${c.Image} matches neither old ${state.oldImageId} nor candidate ${state.candidateImageId}`);
      }
    }
    if (canonical?.State?.Running && previous?.State?.Running) {
      return this.ambiguous(state, 'both canonical and previous updater containers are running');
    }
    if (!canonical && !previous && state.phase !== 'intent-prepared') {
      return this.ambiguous(state, 'neither canonical nor previous updater container exists');
    }
    return null;
  }
  // Create-new with timeout reconciliation (#80 P0, ChatGPT):
  // a timed-out/409 create may have landed daemon-side. Poll the
  // canonical name and adopt ONLY an exact candidate (image +
  // selfswap label + config hash); nothing there -> one clean
  // retry; an alien container is never adopted or deleted here
  // (reconcile/rollback decides, fail-closed).
  async createReplacement(state) {
    const spec = replacementSpec(state.oldInspect, state);
    for (let attempt = 0; attempt < 2; attempt++) {
      try {
        const created = await this.docker.createContainer(state.containerName, spec,
          { timeoutMs: 180000 });
        return { Id: created.Id || created.id, adopted: false, retried: attempt > 0 };
      } catch (e) {
        if (!(e.timeout || /timed out/i.test(e.message || '') || e.status === 409)) throw e;
        // Per-attempt cap + overall lookup deadline (#80 round 2
        // P2): each list/inspect is capped at 30s (generic budget
        // is 180s) and the whole reconciliation at ~90s, so a
        // stalled daemon cannot stretch adoption polling for
        // 45 x 180s while the canonical name is in limbo.
        let found = null;
        const lookupDeadline = Date.now() + 90000;
        for (let i = 0; i < 45 && !found && Date.now() < lookupDeadline; i++) {
          const remaining = lookupDeadline - Date.now();
          found = await this.byName(state.containerName,
            { timeoutMs: Math.min(30000, Math.max(1, remaining)) }).catch(() => null);
          if (!found && this.pollMs) await sleep(Math.min(this.pollMs, 2000));
        }
        if (found) {
          const problems = [];
          if (found.Image !== state.candidateImageId) problems.push(`image ${found.Image} != candidate ${state.candidateImageId}`);
          if ((found.Config?.Labels || {})['molecule.update.selfswap'] !== 'true') problems.push('missing selfswap label');
          if (this.hashFor(state, found) !== state.configHash) problems.push('config hash mismatch');
          if (problems.length) {
            throw new Error(`canonical container ${found.Id} exists after create timeout/conflict but is not the exact replacement (${problems.join('; ')}); refusing to adopt or delete it`);
          }
          return { Id: found.Id, adopted: true, retried: attempt > 0 };
        }
        if (attempt === 1) {
          throw new Error(`replacement container create failed twice and ${state.containerName} does not exist after reconciliation (last error: ${e.message})`);
        }
      }
    }
    throw new Error('replacement container could not be created'); // unreachable
  }
  async run() {
    let state = this.load();
    if (!state) throw new Error('no selfswap state; helper refusing');
    if (SELFSWAP_TERMINAL_PHASES.includes(state.phase)) return state;
    const amb = await this.reconcile(state);
    if (amb) return amb;
    try {
      return await this.swap(state);
    } catch (e) {
      if (/simulated crash/.test(e.message)) throw e;
      state = this.load() || state;
      if (SELFSWAP_TERMINAL_PHASES.includes(state.phase)) return state;
      return this.rollback(state, e.message);
    }
  }
  async swap(state) {
    const d = this.docker;
    // stop-old (intent recorded before mutation)
    let canonical = await this.byName(state.containerName);
    if (canonical && canonical.Id === state.oldContainerId && canonical.State?.Running) {
      this.save(state, 'stop-old', `stopping ${state.containerName} (${state.oldContainerId})`);
      await d.stopContainer(state.oldContainerId, 30);
    }
    // rename-old frees the canonical name deterministically
    canonical = await this.byName(state.containerName);
    let previous = await this.byName(state.previousName);
    if (canonical && canonical.Id === state.oldContainerId && !previous) {
      this.save(state, 'rename-old', `${state.containerName} -> ${state.previousName}`);
      await d.renameContainer(state.oldContainerId, state.previousName);
      previous = await this.byName(state.previousName);
    }
    // create-new from the exact old config snapshot
    canonical = await this.byName(state.containerName);
    if (!canonical) {
      this.save(state, 'create-new', `creating ${state.containerName} from candidate ${state.candidateImageId}`);
      const created = await this.createReplacement(state);
      state.newContainerId = created.Id;
      this.save(state, 'create-new', `${created.adopted ? 'adopted exact replacement after create timeout/conflict' : created.retried ? 'created on retry' : 'created'} ${state.newContainerId}`);
      canonical = await this.byName(state.containerName);
    } else if (canonical.Image !== state.candidateImageId) {
      return this.ambiguous(state, `canonical container image ${canonical.Image} is not the candidate`);
    }
    state.newContainerId = canonical.Id;
    if (this.hashFor(state, canonical) !== state.configHash) {
      throw new Error('new updater config does not match the old config snapshot');
    }
    if (!canonical.State?.Running) {
      this.save(state, 'start-new', `starting candidate updater ${canonical.Id}`);
      await d.startContainer(canonical.Id);
    }
    this.save(state, 'health', 'waiting for candidate sidecar identity/journal health');
    const health = await this.waitHealth(state, state.candidateImageId, state.candidateCommit);
    if (!health.ok) throw new Error(`candidate health failed: ${health.problems.join('; ')}`);
    state.health = { ok: true, at: nowISO(this.clock()) };
    this.save(state, 'retag', 'candidate -> molecule-updater:current, old -> :previous');
    // Candidate -> :current is required and verified first: it is
    // what a later Compose recreate would run, so a failure or a
    // tag resolving elsewhere rolls the swap back.
    await d.tagImage(state.candidateImageId, 'molecule-updater', 'current');
    const currentId = typeof d.imageIdOf === 'function'
      ? await d.imageIdOf('molecule-updater:current') : state.candidateImageId;
    if (currentId !== state.candidateImageId) {
      throw new Error(`molecule-updater:current resolves to ${currentId}, `
        + `expected candidate ${state.candidateImageId} after retag`);
    }
    // Old -> :previous is retention only, best-effort (live #80:
    // manual bootstrap/prune had already removed the old image, so
    // tagging it 404'd and rolled back a healthy candidate). The
    // candidate is healthy and :current is verified; a missing old
    // image must not undo that. On failure keep the previous
    // container itself as the rollback artifact instead of
    // removing it, and say so in the log.
    let previousRetained = false;
    try {
      await d.tagImage(state.oldImageId, 'molecule-updater', 'previous');
      const previousId = typeof d.imageIdOf === 'function'
        ? await d.imageIdOf('molecule-updater:previous') : state.oldImageId;
      if (previousId !== state.oldImageId) {
        throw new Error(`molecule-updater:previous resolves to ${previousId}, `
          + `expected old ${state.oldImageId} after retag`);
      }
    } catch (e) {
      previousRetained = true;
      state.previousTagWarning = e.message;
      this.save(state, 'retag',
        `warning: could not tag old image ${state.oldImageId} as molecule-updater:previous `
        + `(${e.message}); candidate healthy and :current verified, continuing `
        + `and retaining previous container ${state.previousName} for rollback`);
    }
    previous = await this.byName(state.previousName);
    if (previous && !previousRetained) {
      this.save(state, 'remove-old', `removing previous container ${previous.Id} (image retained as :previous)`);
      await d.removeContainer(previous.Id);
    }
    state.needsOperator = false; state.error = null;
    return this.save(state, 'complete',
      `updater now ${state.candidateCommit.slice(0, 12)} (${state.candidateImageId})`
      + (previousRetained ? `; previous container ${state.previousName} retained (old image not tagged :previous)` : ''));
  }
  async rollback(state, reason) {
    const d = this.docker;
    state.error = reason;
    this.save(state, 'rollback', `rolling back: ${reason}`);
    const amb = await this.reconcile(state).catch(() => null);
    if (amb) return amb;
    const canonical = await this.byName(state.containerName);
    const previous = await this.byName(state.previousName);
    if (canonical && canonical.Id !== state.oldContainerId) {
      if (canonical.State?.Running) await d.stopContainer(canonical.Id, 10).catch(() => {});
      await d.removeContainer(canonical.Id);
    }
    let restored = await this.byName(state.containerName);
    if (!restored && previous) {
      await d.renameContainer(previous.Id, state.containerName);
      restored = await this.byName(state.containerName);
    }
    if (!restored) return this.ambiguous(state, 'rollback found no previous updater to restore');
    if (restored.Image !== state.oldImageId) {
      return this.ambiguous(state, `restored container image ${restored.Image} != old ${state.oldImageId}`);
    }
    if (this.hashFor(state, restored) !== state.configHash) {
      return this.ambiguous(state, 'restored updater config differs from the snapshot');
    }
    if (!restored.State?.Running) await d.startContainer(restored.Id);
    // Previous image/commit, never the candidate; null identity
    // allowed (Compose-created previous has no identity env — the
    // inspect checks above already proved image + config exactly).
    const health = await this.waitHealth(state, state.oldImageId, state.oldCommit || null,
      { allowUnidentifiedIdentity: true, identityLabel: 'previous' });
    if (!health.ok) {
      return this.ambiguous(state, `previous updater restored but health failed: ${health.problems.join('; ')}`);
    }
    // Restored + healthy is the rollback outcome; re-pointing
    // :current at the old image is best-effort for the same reason
    // as :previous above — if the old image record is gone (404),
    // failing here would strand a healthy restored updater in a
    // non-terminal rollback phase.
    try {
      await d.tagImage(state.oldImageId, 'molecule-updater', 'current');
      const currentId = typeof d.imageIdOf === 'function'
        ? await d.imageIdOf('molecule-updater:current') : state.oldImageId;
      if (currentId !== state.oldImageId) {
        throw new Error(`molecule-updater:current resolves to ${currentId}, expected restored old ${state.oldImageId} after retag`);
      }
    } catch (e) {
      state.previousTagWarning = e.message;
      this.save(state, 'rollback',
        `warning: could not tag restored old image ${state.oldImageId} as `
        + `molecule-updater:current (${e.message}); restored updater is healthy, continuing`);
    }
    state.needsOperator = false;
    return this.save(state, 'rolled-back', `previous updater restored and healthy (${reason})`);
  }
}

// Bounded prune by exact image IDs only: dangling (untagged) images
// not used by any container, never current/previous/candidate/helper,
// capped count. Intent (exact IDs) journaled before any deletion.
export async function boundedPrune({ docker, journal, operationId = null, maxImages = 20 }) {
  const images = await docker.listImages({ dangling: true });
  const containers = await docker.listContainers({ all: true });
  const inUse = new Set((containers || []).map((c) => c.ImageID || c.Image));
  const protectedIds = new Set();
  for (const ref of ['molecule-updater:current', 'molecule-updater:previous',
                     'molecule-web:current', 'molecule-web:previous']) {
    const id = await docker.imageIdOf(ref).catch(() => null);
    if (id) protectedIds.add(id);
  }
  const eligible = (images || [])
    .filter((i) => i.Id && !inUse.has(i.Id) && !protectedIds.has(i.Id) &&
      !(i.RepoTags || []).some((t) => t && t !== '<none>:<none>') &&
      !(i.Labels && i.Labels['molecule.update.selfswap-helper'] === 'true'))
    .slice(0, maxImages);
  const ids = eligible.map((i) => i.Id);
  const intent = journal ? journal.intent('bounded-prune', { operationId, imageIds: ids }) : null;
  const removed = []; const failures = [];
  for (const id of ids) {
    try { await docker.deleteImage(id); removed.push(id); }
    catch (e) { failures.push({ id, error: e.message }); }
  }
  if (journal) journal.outcome('bounded-prune', {
    operationId, intentSeq: intent?.seq ?? null, removed, failures });
  return { removed, failures, considered: (images || []).length };
}

const TERMINAL_OP_STATES = ['promoted','rolled_back','recovery','failed','cancelled'];
// A failed/rolled-back/operator-recovery self-swap must
// terminal-fail its engine operation: otherwise the row stays
// verifying/migrating forever, the GUI derives "running" from it,
// and Update stays disabled with no retry (live #80 checksum
// failure; operator-recovery after a rollback health mismatch).
// Idempotent. Clearing the operator-recovery flag itself is not
// done here: it happens via cancel-stuck (explicit operator) or
// the sidecar's proof-bound auto-clear (terminal operation + gate
// absent + canonical updater running, journaled).
export async function terminalizeSelfSwapFailure({ engine, journal = null, state,
    attempts = 3, retryMs = 1000, sleepFn = sleep }) {
  if (!state?.operationId || !['failed','rolled-back','operator-recovery'].includes(state.phase)) {
    return { terminalized: false, reason: 'not a failed self-swap' };
  }
  if (!engine?.recordOutcome) return { terminalized: false, reason: 'no engine' };
  const reason = `updater self-swap ${state.phase}: ${state.error || 'see updater journal'}`;
  // Never guess the expected state (#80 P1): a status failure used
  // to fall through to recordOutcome(..., 'verifying'), which could
  // fail against a row that had moved (or, worse, be accepted
  // against the wrong expectation). Re-read with bounded retry;
  // unknown state is retryable by startup/periodic reconcile, and
  // a recordOutcome conflict re-reads once before giving up.
  let lastError = null;
  for (let attempt = 1; attempt <= attempts; attempt++) {
    let current = null;
    try {
      const st = engine.statusLive ? await engine.statusLive(state.operationId, 'verifying')
        : await engine.status?.(state.operationId);
      current = st?.operation?.state ?? st?.state ?? null;
    } catch (e) { lastError = e; }
    if (current && TERMINAL_OP_STATES.includes(current)) {
      return { terminalized: false, alreadyTerminal: true, operationState: current };
    }
    if (current) {
      try {
        await engine.recordOutcome(state.operationId, 'failed', current, reason);
        journal?.append?.('terminal', { operationId: state.operationId, outcome: 'failed', reason });
        return { terminalized: true, operationState: 'failed' };
      } catch (e) { lastError = e; /* state may have moved: re-read */ }
    }
    if (attempt < attempts && retryMs) await sleepFn(retryMs);
  }
  return { terminalized: false, retryable: true,
    reason: `operation state unknown/unrecordable after ${attempts} attempts${lastError ? `: ${lastError.message}` : ''}; refusing to guess expected state` };
}

// Explicit operator clear of a terminal operator-recovery state
// (after manual bootstrap has restored a healthy updater): the
// operation must already be terminalized by the caller; this only
// drops needsOperator so Check/Update unblock. Error and log tail
// are preserved for audit; phase settles at 'failed' (the swap did
// not complete). Refuses (no write) for any other phase/operation.
export function clearOperatorRecoveryState(journalDir, { operationId, clearedBy = null } = {}) {
  const state = readSelfSwapState(journalDir);
  if (!state || state.operationId !== operationId ||
      (state.phase !== 'operator-recovery' && !state.needsOperator) ||
      SELFSWAP_ACTIVE_PHASES.includes(state.phase)) {
    return { cleared: false, state: state || null };
  }
  state.phase = 'failed';
  state.needsOperator = false;
  state.operatorClearedAt = nowISO();
  state.operatorClearedBy = clearedBy;
  state.logTail = [...(state.logTail || []),
    scrubLogLine(`— failed: operator-recovery cleared by ${clearedBy || 'operator'}; operation terminal, updater healthy`)].slice(-200);
  writeSelfSwapState(journalDir, state);
  return { cleared: true, state };
}

// Old-sidecar entry: auth + single-flight + pull + build + intent +
// helper spawn. Returns immediately after helper start; the GUI
// polls /status (served by whichever sidecar is canonical).
export class SelfSwapStarter {
  constructor({ cfg, journal, docker, engine, approvals = null, runner = runArgvChecked, clock = () => new Date() }) {
    this.cfg = cfg; this.journal = journal; this.docker = docker;
    this.engine = engine; this.approvals = approvals; this.runner = runner; this.clock = clock;
    this.inFlight = null;
  }
  state() { return readSelfSwapState(this.cfg.journalDir); }
  async start({ operationId, candidateCommit, sessionToken }) {
    if (!operationId || !COMMIT_RE.test(candidateCommit || '')) {
      throw new Error('operationId and exact candidateCommit required');
    }
    const me = await this.engine.authMe(sessionToken);
    if (!(me.permissions || []).includes('update:admin')) {
      throw new Error(`approver ${me.username} lacks update:admin`);
    }
    const existing = this.state();
    if (this.inFlight || (existing && SELFSWAP_ACTIVE_PHASES.includes(existing.phase))) {
      if (existing?.operationId === operationId) {
        // Re-witness/persist continuation on retry with a live
        // session, so a lost web continuation cannot strand the
        // swap after completion.
        if (this.approvals) await this.approvals.authorizeContinuation(
          { operationId, candidateCommit, approver: me.username, engine: this.engine });
        return { accepted: true, alreadyRunning: true, selfswap: existing };
      }
      throw new Error(`updater self-swap already in flight (${existing?.phase || 'starting'})`);
    }
    // Persist signed continuation authorization BEFORE replacing
    // the updater (fail closed: a swap whose approval+run cannot
    // be completed afterwards must not start).
    let continuation = null;
    if (this.approvals) {
      continuation = await this.approvals.authorizeContinuation(
        { operationId, candidateCommit, approver: me.username, engine: this.engine });
    }
    // Pull+build runs in the background (minutes); phases/log are
    // in the state file for GUI polling. Single-flight held until
    // the helper is spawned or the attempt fails terminally.
    this.inFlight = operationId;
    const started = await this.prepare({ operationId, candidateCommit, approver: me.username, continuation })
      .catch(async (e) => {
        this.inFlight = null;
        await terminalizeSelfSwapFailure({ engine: this.engine, journal: this.journal,
          state: { operationId, phase: 'failed', error: e.message } }).catch(() => {});
        throw e;
      });
    if (started.skipped) { this.inFlight = null; return started; }
    this.background = this.launchInner(started.base, operationId);
    return { accepted: true, selfswap: started.base };
  }
  launchInner(base, operationId) {
    return this.startInner(base)
      .catch(async (e) => {
        const st = this.state() || base;
        // Fail-closed helper arming (#80 round 3) settles in
        // operator-recovery, not plain failed: a helper exists but
        // was never accepted/started under a proven restart policy.
        st.phase = e.operatorRecovery ? 'operator-recovery' : 'failed';
        st.needsOperator = !!e.operatorRecovery;
        st.error = e.message;
        st.logTail = [...(st.logTail || []), scrubLogLine(`— ${st.phase}: ${e.message}`)].slice(-200);
        writeSelfSwapState(this.cfg.journalDir, st);
        this.journal.observation('selfswap-failed', { operationId, error: e.message });
        await terminalizeSelfSwapFailure({ engine: this.engine, journal: this.journal, state: st })
          .catch((err) => this.journal.observation('selfswap-terminalize-failed',
            { operationId, error: err.message }));
      })
      .finally(() => { if (this.inFlight === operationId) this.inFlight = null; });
  }
  // Proof-bound resume of an interrupted pull/build (sidecar died
  // before helper spawn): caller (sidecar startup/periodic) has
  // proven gate absent, operation non-terminal, own container is
  // the old canonical updater running. startInner is idempotent
  // (ff-only pull, rebuild, intent, helper adopt).
  resumeInterrupted(base) {
    if (this.inFlight) return { resumed: false, reason: 'starter in flight' };
    this.inFlight = base.operationId;
    this.background = this.launchInner(base, base.operationId);
    return { resumed: true, operationId: base.operationId, phase: base.phase };
  }
  async ownContainer() {
    const list = await this.docker.listContainers({ all: true, filters: {
      label: [`com.docker.compose.project=${this.cfg.projectName}`,
              'com.docker.compose.service=molecule-updater'] } }) || [];
    // A retained previous container (retag :previous failed, kept
    // as rollback artifact) still carries the compose labels, so
    // label lookup alone finds two (#80 P1: every later swap /
    // identity resolve refused "multiple updater containers").
    // The canonical updater is the running, non-previous one;
    // multiple RUNNING canonical containers still refuse.
    const nameOf = (c) => (c.Names?.[0] || c.Name || '').replace(/^\//, '');
    // Previous suffix is `-previous-<operationId slice>`; operation
    // IDs are not hex-only (e.g. op-12345), so the old
    // -previous-[0-9a-f]{8} pattern missed retained containers and
    // a stopped canonical lookup could pick the previous one
    // (#80 round 2 P2). Any `-previous-<suffix>` tail is previous;
    // the canonical compose name never carries it.
    const isPrevious = (c) => /-previous-[^/]+$/.test(nameOf(c));
    const running = list.filter((c) => c.State === 'running' || c.State?.Running);
    const runningCanonical = running.filter((c) => !isPrevious(c));
    if (runningCanonical.length > 1) {
      throw new Error('multiple running updater containers; refusing self-swap');
    }
    if (runningCanonical.length === 1) {
      return this.docker.inspectContainer(runningCanonical[0].Id);
    }
    // Fallback for a canonical replacement that lost its compose
    // labels (live 7e2f5be): label lookup then finds only the
    // retained previous and every later swap refuses, although the
    // real updater is running under the exact canonical name.
    // Accept ONLY that exact name, running, carrying a selfswap or
    // updater-sidecar role label, verified by inspect — never a
    // name-only or label-only guess, never the helper.
    const canonicalName = `${this.cfg.projectName || 'molecule'}-molecule-updater-1`;
    const all = await this.docker.listContainers({ all: true }).catch(() => []);
    const exact = (all || []).filter((c) => nameOf(c) === canonicalName &&
      (c.State === 'running' || c.State?.Running));
    if (exact.length === 1) {
      const found = await this.docker.inspectContainer(exact[0].Id).catch(() => null);
      const labels = found?.Config?.Labels || {};
      if (found && containerName(found) === canonicalName && found.State?.Running &&
          labels['molecule.update.selfswap-helper'] !== 'true' &&
          (labels['molecule.update.selfswap'] === 'true' ||
           labels['molecule.role'] === 'updater-sidecar')) {
        return found;
      }
    }
    if (!list.length) throw new Error('updater container not found by compose labels; refusing self-swap');
    const stoppedCanonical = list.filter((c) => !isPrevious(c));
    if (stoppedCanonical.length > 1) {
      throw new Error('multiple stopped updater containers; refusing self-swap');
    }
    const chosen = stoppedCanonical[0] || null;
    if (!chosen) throw new Error('only a retained previous updater container exists; refusing self-swap');
    return this.docker.inspectContainer(chosen.Id);
  }
  async prepare({ operationId, candidateCommit, approver, continuation = null }) {
    const cfg = this.cfg;
    const old = await this.ownContainer();
    // Old image env/labels for config-identity subtraction (#80
    // round 2 P2). Unavailable image inspect = unsubtracted hash
    // on both sides (legacy behaviour), never a guessed subtraction.
    let oldImageEnv = null; let oldImageLabels = null;
    if (typeof this.docker.inspectImage === 'function' && old.Image) {
      const oldImg = await this.docker.inspectImage(old.Image).catch(() => null);
      if (oldImg) {
        oldImageEnv = oldImg.Config?.Env || [];
        oldImageLabels = oldImg.Config?.Labels || {};
      }
    }
    const oldRevision = old.Config?.Labels?.['org.opencontainers.image.revision'] || null;
    const base = {
      operationId, candidateCommit, approver, phase: 'pull',
      projectName: cfg.projectName || null,
      containerName: containerName(old),
      previousName: `${containerName(old)}-previous-${operationId.slice(0, 8)}`,
      oldContainerId: old.Id, oldImageId: old.Image, oldCommit: oldRevision,
      newContainerId: null, candidateImageId: null,
      configHash: configHash(old, { imageEnv: oldImageEnv || [],
        imageLabels: oldImageLabels || {} }),
      configEnvSubtracted: oldImageEnv !== null,
      oldImageEnv: oldImageEnv || [], oldImageLabels: oldImageLabels || {},
      candidateImageEnv: [], candidateImageLabels: {},
      oldInspect: old, journalSeqAtIntent: null, logTail: [], error: null,
      needsOperator: false, startedAt: nowISO(this.clock()),
      continuationExpiresAt: continuation?.expiresAt || null,
      continuationId: continuation?.authorizationId || null,
    };
    // Skip only on exact identity, never a possibly stale revision
    // label alone (#80 P1): label + injected identity env (when
    // present) must all agree this container already runs the
    // candidate. A label saying candidate while env says otherwise
    // is stale identity — rebuild/swap, do not skip.
    const identityAgrees = oldRevision === candidateCommit &&
      (!this.cfg.updaterCommit || this.cfg.updaterCommit === candidateCommit) &&
      (!this.cfg.updaterImageId || this.cfg.updaterImageId === old.Image);
    if (identityAgrees) {
      base.phase = 'skipped';
      writeSelfSwapState(cfg.journalDir, base);
      this.journal.observation('selfswap-skipped', { operationId, candidateCommit,
        reason: 'updater already at candidate commit' });
      return { accepted: true, skipped: true, selfswap: base };
    }
    writeSelfSwapState(cfg.journalDir, base);
    return { base };
  }
  async startInner(base) {
    const cfg = this.cfg;
    const { operationId, candidateCommit, approver } = base;
    const old = base.oldInspect;
    const save = (phase, msg) => {
      base.phase = phase; base.updatedAt = nowISO(this.clock());
      if (msg) base.logTail = [...base.logTail, scrubLogLine(`— ${phase}: ${msg}`)].slice(-200);
      writeSelfSwapState(cfg.journalDir, base);
    };
    save('pull', `pulling ${cfg.projectDirectory} (ff-only)`);
    const git = (args, opts = {}) => this.runner(
      ['git', '-c', `safe.directory=${cfg.projectDirectory}`, '-C', cfg.projectDirectory, ...args],
      { timeoutMs: 300000, ...opts });
    const dirty = (await git(['status', '--porcelain', '--untracked-files=no'])).stdout.trim();
    if (dirty) throw new Error(`project checkout is dirty; refusing GUI pull:\n${dirty.slice(0, 500)}`);
    await git(['pull', '--ff-only']);
    const head = (await git(['rev-parse', 'HEAD'])).stdout.trim();
    if (head !== candidateCommit) {
      throw new Error(`project HEAD ${head} != candidate ${candidateCommit} after ff-only pull; refusing`);
    }
    const checksums = resolveChecksums({
      envPath: path.join(cfg.projectDirectory, '.env'), env: cfg.env || {},
      operatorUid: cfg.operatorUid, journal: this.journal, operationId });
    const tag = `molecule-updater:candidate-${candidateCommit.slice(0, 12)}`;
    save('build-updater', `building ${tag} from Dockerfile.updater`);
    let lines = 0;
    await this.runner([cfg.dockerBin || 'docker', 'build', '-f', 'Dockerfile.updater',
      '--build-arg', `DOCKER_CLI_SHA256=${checksums.DOCKER_CLI_SHA256}`,
      '--build-arg', `COMPOSE_CLI_SHA256=${checksums.COMPOSE_CLI_SHA256}`,
      '--build-arg', `MOLECULE_COMMIT=${candidateCommit}`,
      '-t', tag, '.'],
      { cwd: cfg.projectDirectory, timeoutMs: cfg.buildTimeoutMs || 1800000,
        env: { PATH: process.env.PATH, HOME: '/tmp', BUILDKIT_PROGRESS: 'plain' },
        onLine: (line) => {
          base.logTail = [...base.logTail, scrubLogLine(line)].slice(-200);
          if (++lines % 25 === 0) writeSelfSwapState(cfg.journalDir, base);
        } });
    const img = await this.docker.inspectImage(tag);
    if (!img?.Id) throw new Error(`candidate updater image ${tag} not found after build`);
    if (img.Config?.Labels?.['org.opencontainers.image.revision'] !== candidateCommit) {
      throw new Error('candidate updater image revision label mismatch; refusing swap');
    }
    base.candidateImageId = img.Id;
    base.candidateImageEnv = img.Config?.Env || [];
    base.candidateImageLabels = img.Config?.Labels || {};
    const intent = this.journal.intent('selfswap', {
      operationId, candidateCommit, candidateImageId: img.Id,
      oldContainerId: old.Id, oldImageId: old.Image,
      containerName: base.containerName, previousName: base.previousName,
      configHash: base.configHash, approver });
    base.journalSeqAtIntent = intent.seq;
    save('intent-prepared', `intent journaled seq ${intent.seq}; spawning helper`);
    const journalVolume = cfg.journalVolumeName ||
      `${cfg.projectName}_molecule-updater-journal`;
    const internalNetwork = Object.keys(old.NetworkSettings?.Networks || {})
      .find((n) => n.includes('molecule-internal')) || null;
    const helperName = `molecule-updater-selfswap-${operationId.slice(0, 8)}`;
    const created = await createSelfSwapHelper({
      docker: this.docker, name: helperName, operationId, candidateImageId: img.Id,
      spec: helperSpec({
        candidateImageId: img.Id, operationId, journalVolume,
        projectDirectory: cfg.projectDirectory,
        socketGid: (old.HostConfig?.GroupAdd || [])[0] || null,
        internalNetwork }) });
    base.helperContainerId = created.Id;
    save('helper-started', `helper ${base.helperContainerId} `
      + `${created.adopted ? 'adopted after create timeout/conflict' : created.retried ? 'created on retry' : 'created'}; starting`);
    // New operation: clear any stale attempt counter before the
    // helper can record its first exception (#80 round 3).
    resetHelperAttempts(cfg.journalDir, operationId);
    // Fail-closed arming before start/accept, adopted or new: on
    // failure the helper is NOT started (a running adopted helper
    // is not stopped — it may be mid-mutation — but the swap is
    // not accepted) and launchInner settles operator-recovery.
    try {
      await armHelperRestartPolicy(this.docker, base.helperContainerId);
    } catch (e) {
      this.journal.observation('selfswap-helper-arm-failed', {
        operationId, helperContainerId: base.helperContainerId,
        adopted: !!created.adopted, running: !!created.running, error: e.message });
      throw e;
    }
    if (!created.running) await this.docker.startContainer(base.helperContainerId);
    return { accepted: true, selfswap: base };
  }
}

// Fold a terminal state file into the journal exactly once (the
// surviving sidecar is the only journal writer after the swap).
export function reconcileSelfSwapJournal(journal, journalDir) {
  const state = readSelfSwapState(journalDir);
  if (!state || !SELFSWAP_TERMINAL_PHASES.includes(state.phase)) return state;
  const already = (journal.records || []).some((r) =>
    r.kind === 'outcome' && r.action === 'selfswap' && r.operationId === state.operationId);
  if (!already && state.phase !== 'skipped') {
    journal.outcome('selfswap', {
      operationId: state.operationId, phase: state.phase,
      candidateCommit: state.candidateCommit ?? null, candidateImageId: state.candidateImageId ?? null,
      oldImageId: state.oldImageId ?? null, newContainerId: state.newContainerId ?? null,
      error: state.error || null, logTail: state.logTail || [] });
  }
  return state;
}

export function selfswapStatus(journalDir) {
  const s = readSelfSwapState(journalDir);
  if (!s) return null;
  const { oldInspect, ...rest } = s;
  return { ...rest, active: SELFSWAP_ACTIVE_PHASES.includes(s.phase) };
}
