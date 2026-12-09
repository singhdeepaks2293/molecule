// .env managed-key compare-and-swap protocol (plan D3, v0.4 corr. 7).
// Only the managed keys below are ever written; all other content is
// preserved byte-for-byte. Protocol: read+hash -> apply managed keys
// -> temp+fsync -> re-read, hash must match the start hash (else
// discard temp and retry from new content, bounded) -> rename ->
// fsync dir -> re-read and verify unmanaged content hash.
// Honest narrowing: a writer racing the rename instant itself can
// still lose an edit; cooperating tools take the advisory lock file,
// which the sidecar honours.
import fs from 'node:fs';
import path from 'node:path';
import { sha256hex, fsyncDir } from './canonical.mjs';
import { randomBytes } from 'node:crypto';

// MOLECULE_HELPER_IMAGE_ID: written at adoption, advanced by the
// sidecar when its bundled trusted-helper image changes (the helper
// runs baked-in scripts; a frozen pin freezes them — live op 0d2bbee1).
export const MANAGED_KEYS = ['MOLECULE_IMAGE', 'MOLECULE_START_MAINTENANCE', 'MOLECULE_HELPER_IMAGE_ID', 'DOCKER_CLI_SHA256', 'COMPOSE_CLI_SHA256'];
export const ENV_LOCK_FILE = '.molecule-updater.lock';
// Ownership contract: the project .env belongs to the exact host
// operator uid recorded at adoption (MOLECULE_OPERATOR_UID), group
// 10003, mode 0640. There is NO 0644/other-readable fallback: .env
// may carry operator secrets, and widening it to world-readable to
// paper over an ownership failure is a security regression. Any
// inability to land exactly operator:10003 0640 refuses the write
// before rename, leaving the existing file untouched.
export const ENV_FILE_GID = 10003;
export const ENV_FILE_MODE = 0o640;
export const ENV_LOCK_TTL_MS = 10 * 60 * 1000;

export function assertExactOperatorUid(operatorUid) {
  if (!Number.isSafeInteger(operatorUid) || operatorUid < 0 || operatorUid === ENV_FILE_GID) {
    throw new EnvCasError(
      `exact operator uid required for .env writes (MOLECULE_OPERATOR_UID=${operatorUid ?? 'unset'}); refusing without a recorded non-sidecar operator`);
  }
  return operatorUid;
}

export function applyEnvOwnership(file, ownerUid, { gid = ENV_FILE_GID, operatorUid = null, journal = null, operationId = null } = {}) {
  const exactUid = assertExactOperatorUid(operatorUid ?? ownerUid);
  if (ownerUid !== null && ownerUid !== undefined && ownerUid !== exactUid) {
    throw new EnvCasError(
      `.env owner ${ownerUid} != exact operator uid ${exactUid}; refusing to rewrite another owner's .env (chown it to the operator, group ${gid}, mode 0640)`);
  }
  fs.chmodSync(file, ENV_FILE_MODE);
  try {
    fs.chownSync(file, exactUid, gid);
  } catch (e) {
    throw new EnvCasError(
      `cannot chown .env temp to exact operator ${exactUid}:${gid} (${e.message}); refusing 0644 fallback — fix sidecar CHOWN/ownership and retry`);
  }
  const st = fs.lstatSync(file);
  if (st.uid !== exactUid || st.gid !== gid || (st.mode & 0o777) !== ENV_FILE_MODE) {
    throw new EnvCasError(
      `.env temp ownership ${st.uid}:${st.gid} mode ${(st.mode & 0o777).toString(8)} != exact ${exactUid}:${gid} 0640; refusing rename`);
  }
  return { uid: st.uid, gid: st.gid, mode: ENV_FILE_MODE, fallback: null };
}

// Pre-gate .env write probe (live e0168488): stat arithmetic cannot
// prove CAP_CHOWN is effective — Compose cap_add CHOWN with a
// non-root `user:` clears permitted/effective on exec, and the
// first real chown EPERM'd after gate+drain+old-stop. Actually
// create a temp in the project dir, chown it to exact
// operator:10003 0640, verify by lstat, and clean up. Any failure
// refuses BEFORE build/gate. The probe never touches .env itself.
//
// Rename semantics (DeepSeek E2E audit A2): chown/unlink of a
// self-owned temp does not prove the real CAS rename over the
// operator-owned .env — in a sticky project directory a non-owner
// sidecar can do the former yet EPERM on rename-over-non-owned.
// So the probe also creates a target file, chowns IT to exact
// operator:10003 0640 (owned like .env), and renames the temp
// over it, verifying ownership after the rename.
export function probeEnvWrite(envPath, { operatorUid = null, gid = ENV_FILE_GID } = {}) {
  const exactUid = assertExactOperatorUid(operatorUid);
  const dir = path.dirname(envPath);
  const nonce = randomBytes(6).toString('hex');
  const tmp = path.join(dir, `.env.probe-${nonce}`);
  const target = path.join(dir, `.env.probe-target-${nonce}`);
  let fd;
  try {
    // Target owned exactly like .env.
    fd = fs.openSync(target, 'wx', ENV_FILE_MODE);
    fs.writeSync(fd, 'molecule-env-write-probe-target\n');
    fs.fsyncSync(fd);
    fs.closeSync(fd); fd = undefined;
    applyEnvOwnership(target, exactUid, { operatorUid: exactUid, gid });
    fd = fs.openSync(tmp, 'wx', ENV_FILE_MODE);
    fs.writeSync(fd, 'molecule-env-write-probe\n');
    fs.fsyncSync(fd);
    fs.closeSync(fd); fd = undefined;
    const ownership = applyEnvOwnership(tmp, exactUid, { operatorUid: exactUid, gid });
    fs.renameSync(tmp, target);
    fsyncDir(dir);
    const st = fs.lstatSync(target);
    if (st.uid !== exactUid || st.gid !== gid || (st.mode & 0o777) !== ENV_FILE_MODE) {
      throw new EnvCasError(
        `probe rename landed ${st.uid}:${st.gid} mode ${(st.mode & 0o777).toString(8)} != exact ${exactUid}:${gid} 0640`);
    }
    return { ...ownership, probe: true, renameVerified: true };
  } catch (e) {
    throw new EnvCasError(
      `.env write probe failed in ${dir}: ${e.message}; refusing before build/gate — ` +
      'the sidecar needs effective CAP_CHOWN (ambient via entrypoint.sh; Compose cap_add alone with a non-root user: is ineffective) ' +
      'and rename-over-operator-owned-file rights in the project directory (sticky-bit directories refuse non-owner rename)');
  } finally {
    if (fd !== undefined) { try { fs.closeSync(fd); } catch {} }
    try { fs.unlinkSync(tmp); } catch { /* renamed / never created */ }
    try { fs.unlinkSync(target); } catch { /* never created / already gone */ }
    try { fsyncDir(dir); } catch { /* probe verdict already decided */ }
  }
}

const lineKey = (line) => {
  const m = line.match(/^\s*(?:export\s+)?([A-Za-z_][A-Za-z0-9_]*)\s*=/);
  return m ? m[1] : null;
};

export function parseManaged(content) {
  const out = {};
  for (const line of content.split('\n')) {
    const k = lineKey(line);
    if (k && MANAGED_KEYS.includes(k)) out[k] = line.slice(line.indexOf('=') + 1).trim();
  }
  return out;
}

// Content with managed-key lines removed: the "unmanaged" identity
// whose hash must survive every update.
export function unmanagedContent(content) {
  return content.split('\n').filter((line) => {
    const k = lineKey(line);
    return !(k && MANAGED_KEYS.includes(k));
  }).join('\n');
}
export const unmanagedHash = (content) => sha256hex(unmanagedContent(content));

export function applyManaged(content, updates) {
  for (const k of Object.keys(updates)) {
    if (!MANAGED_KEYS.includes(k)) throw new Error(`refusing to write unmanaged .env key ${k}`);
  }
  const seen = new Set();
  const lines = content.split('\n').map((line) => {
    const k = lineKey(line);
    if (k && k in updates) {
      if (seen.has(k)) return null; // drop duplicate managed lines
      seen.add(k);
      return updates[k] === null ? null : `${k}=${updates[k]}`;
    }
    return line;
  }).filter((l) => l !== null);
  let out = lines.join('\n');
  for (const [k, v] of Object.entries(updates)) {
    if (v !== null && !seen.has(k)) {
      if (out && !out.endsWith('\n')) out += '\n';
      out += `${k}=${v}\n`;
    }
  }
  return out;
}

export class EnvCasError extends Error {}

// hooks.beforeRename(attempt) exists for tests to inject a concurrent
// operator edit between read and rename.
export function updateEnvCas(envPath, updates, { maxRetries = 5, hooks = {}, journal = null, operationId = null, operatorUid = null, gid = ENV_FILE_GID, lockTtlMs = ENV_LOCK_TTL_MS, now = () => Date.now() } = {}) {
  const exactUid = assertExactOperatorUid(operatorUid);
  const dir = path.dirname(envPath);
  const releaseLock = acquireEnvLock(dir, { journal, operationId, lockTtlMs, now });
  try {
    return updateEnvCasLocked(envPath, updates, { maxRetries, hooks, journal, operationId, operatorUid: exactUid, gid });
  } finally { releaseLock(); }
}

// Advisory lock with TTL: a cooperating writer holds
// .molecule-updater.lock (JSON {pid, token, createdAt}); a fresh
// lock defers, a lock older than the TTL is stale (crashed writer)
// and is taken over only if its inode/mtime are unchanged across
// the check, journaled. Our own lock is O_EXCL-created and removed
// only while it still carries our token.
export function acquireEnvLock(dir, { journal = null, operationId = null, lockTtlMs = ENV_LOCK_TTL_MS, now = () => Date.now() } = {}) {
  const lockPath = path.join(dir, ENV_LOCK_FILE);
  const token = randomBytes(8).toString('hex');
  for (let attempt = 0; attempt < 3; attempt++) {
    try {
      const fd = fs.openSync(lockPath, 'wx', 0o600);
      try {
        fs.writeSync(fd, JSON.stringify({ pid: process.pid, token, createdAt: new Date(now()).toISOString() }) + '\n');
        fs.fsyncSync(fd);
      } finally { fs.closeSync(fd); }
      fsyncDir(dir);
      return () => {
        try {
          const cur = JSON.parse(fs.readFileSync(lockPath, 'utf8'));
          if (cur.token === token) { fs.unlinkSync(lockPath); fsyncDir(dir); }
        } catch { /* already gone/replaced: never remove another writer's lock */ }
      };
    } catch (e) {
      if (e.code !== 'EEXIST') throw e;
      let st;
      try { st = fs.lstatSync(lockPath); } catch { continue; }
      const ageMs = now() - st.mtimeMs;
      if (st.isSymbolicLink() || !st.isFile() || ageMs <= lockTtlMs) {
        throw new EnvCasError(`advisory lock ${ENV_LOCK_FILE} present (age ${Math.max(0, Math.round(ageMs))}ms, TTL ${lockTtlMs}ms); deferring .env update`);
      }
      const again = fs.lstatSync(lockPath);
      if (again.ino !== st.ino || again.mtimeMs !== st.mtimeMs) continue;
      fs.unlinkSync(lockPath);
      fsyncDir(dir);
      if (journal) journal.observation('env-lock-stale-takeover', {
        operationId, lockAgeMs: Math.round(ageMs), lockTtlMs,
      });
    }
  }
  throw new EnvCasError(`advisory lock ${ENV_LOCK_FILE} kept changing; deferring .env update`);
}

function updateEnvCasLocked(envPath, updates, { maxRetries, hooks, journal, operationId, operatorUid, gid }) {
  const dir = path.dirname(envPath);
  for (let attempt = 1; attempt <= maxRetries; attempt++) {
    const before = fs.existsSync(envPath) ? fs.readFileSync(envPath, 'utf8') : '';
    const beforeHash = sha256hex(before);
    const after = applyManaged(before, updates);
    const intent = journal ? journal.intent('env-update', {
      operationId,
      oldManaged: parseManaged(before),
      newManaged: updates,
      unmanagedHash: unmanagedHash(before),
      newContentHash: sha256hex(after),
      attempt,
    }) : null;
    const ownerUid = fs.existsSync(envPath) ? fs.statSync(envPath).uid : null;
    const tmp = path.join(dir, `.env.tmp-${randomBytes(6).toString('hex')}`);
    const fd = fs.openSync(tmp, 'w', ENV_FILE_MODE);
    try { fs.writeSync(fd, after); fs.fsyncSync(fd); } finally { fs.closeSync(fd); }
    let ownership;
    try { ownership = applyEnvOwnership(tmp, ownerUid, { journal, operationId, operatorUid, gid }); }
    catch (e) { try { fs.unlinkSync(tmp); } catch {} throw e; }
    try {
      if (hooks.beforeRename) hooks.beforeRename(attempt);
      const current = fs.existsSync(envPath) ? fs.readFileSync(envPath, 'utf8') : '';
      if (sha256hex(current) !== beforeHash) {
        fs.unlinkSync(tmp);
        if (journal) journal.observation('env-update-cas-retry', {
          operationId, intentSeq: intent.seq, attempt,
          observedUnmanagedHash: unmanagedHash(current),
        });
        continue; // retry from the operator's new content
      }
      // Owner may have changed without content changing; re-apply
      // against the live owner so the rename never steals the file.
      const liveUid = fs.existsSync(envPath) ? fs.statSync(envPath).uid : null;
      if (liveUid !== ownerUid) ownership = applyEnvOwnership(tmp, liveUid, { journal, operationId, operatorUid, gid });
      fs.renameSync(tmp, envPath);
      fsyncDir(dir);
    } catch (e) {
      try { fs.unlinkSync(tmp); } catch { /* already renamed */ }
      throw e;
    }
    const final = fs.readFileSync(envPath, 'utf8');
    const unmanagedOk = unmanagedHash(final) === unmanagedHash(before);
    if (journal) journal.outcome('env-update', {
      operationId, intentSeq: intent.seq, attempt,
      managed: parseManaged(final), unmanagedPreserved: unmanagedOk,
      contentHash: sha256hex(final), ownership,
    });
    if (!unmanagedOk) {
      throw new EnvCasError('.env unmanaged content changed across rename; journaled for reconciliation');
    }
    return { attempts: attempt, managed: parseManaged(final), contentHash: sha256hex(final), ownership };
  }
  throw new EnvCasError(`.env kept changing across ${maxRetries} CAS attempts; refusing to force`);
}
