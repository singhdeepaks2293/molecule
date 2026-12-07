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
export const MANAGED_KEYS = ['MOLECULE_IMAGE', 'MOLECULE_START_MAINTENANCE', 'MOLECULE_HELPER_IMAGE_ID'];
export const ENV_LOCK_FILE = '.molecule-updater.lock';
// Ownership contract: the project .env belongs to the host operator
// (e.g. uid 1000), who runs host-side `docker compose` against it.
// The sidecar (10003:10003) must never rename a 10003:10003 0600
// temp over it — that locked the operator out of their own .env
// (live #35: host compose "permission denied"). Every write lands
// as <existing owner>:10003 mode 0640; where the sidecar cannot
// chown (non-root, no effective CAP_CHOWN) it falls back to
// host-readable 0644 rather than stranding the operator.
export const ENV_FILE_GID = 10003;
export const ENV_FILE_MODE = 0o640;
export const ENV_FILE_FALLBACK_MODE = 0o644;

export function applyEnvOwnership(file, ownerUid, { gid = ENV_FILE_GID, journal = null, operationId = null } = {}) {
  // Owner is the sidecar itself (10003) or unknown (new file the
  // sidecar just created): 10003:10003 mode 0640 would lock the host
  // operator out of their own .env, so go straight to the
  // host-readable 0644 fallback instead of "preserving" ourselves.
  if (ownerUid === null || ownerUid === undefined || ownerUid === ENV_FILE_GID) {
    fs.chmodSync(file, ENV_FILE_FALLBACK_MODE);
    const st = fs.statSync(file);
    if (journal) journal.observation('env-ownership-fallback', {
      operationId, wantedUid: ownerUid ?? null, wantedGid: gid,
      actualUid: st.uid, actualGid: st.gid, mode: ENV_FILE_FALLBACK_MODE,
      reason: ownerUid === ENV_FILE_GID ? 'owner-is-sidecar-uid' : 'owner-unknown',
    });
    return { uid: st.uid, gid: st.gid, mode: ENV_FILE_FALLBACK_MODE, fallback: 'host-readable' };
  }
  fs.chmodSync(file, ENV_FILE_MODE);
  try {
    fs.chownSync(file, ownerUid ?? -1, gid);
    return { uid: ownerUid ?? null, gid, mode: ENV_FILE_MODE, fallback: null };
  } catch { /* non-root sidecar: try preserving owner alone */ }
  if (ownerUid !== null && ownerUid !== undefined) {
    try {
      fs.chownSync(file, ownerUid, -1);
      const st = fs.statSync(file);
      if (st.uid === ownerUid) {
        return { uid: ownerUid, gid: st.gid, mode: ENV_FILE_MODE, fallback: 'group' };
      }
    } catch { /* fall through to host-readable */ }
  }
  fs.chmodSync(file, ENV_FILE_FALLBACK_MODE);
  const st = fs.statSync(file);
  if (journal) journal.observation('env-ownership-fallback', {
    operationId, wantedUid: ownerUid ?? null, wantedGid: gid,
    actualUid: st.uid, actualGid: st.gid, mode: ENV_FILE_FALLBACK_MODE,
  });
  return { uid: st.uid, gid: st.gid, mode: ENV_FILE_FALLBACK_MODE, fallback: 'host-readable' };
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
export function updateEnvCas(envPath, updates, { maxRetries = 5, hooks = {}, journal = null, operationId = null } = {}) {
  const dir = path.dirname(envPath);
  const lockPath = path.join(dir, ENV_LOCK_FILE);
  if (fs.existsSync(lockPath)) {
    throw new EnvCasError(`advisory lock ${ENV_LOCK_FILE} present; deferring .env update`);
  }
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
    let ownership = applyEnvOwnership(tmp, ownerUid, { journal, operationId });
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
      if (liveUid !== ownerUid) ownership = applyEnvOwnership(tmp, liveUid, { journal, operationId });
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
