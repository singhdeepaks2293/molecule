// .env managed-key compare-and-swap protocol (plan D3, v0.4 corr. 7).
// Only two managed keys are ever written; all other content is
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

export const MANAGED_KEYS = ['MOLECULE_IMAGE', 'MOLECULE_START_MAINTENANCE'];
export const ENV_LOCK_FILE = '.molecule-updater.lock';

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
    const tmp = path.join(dir, `.env.tmp-${randomBytes(6).toString('hex')}`);
    const fd = fs.openSync(tmp, 'w', 0o600);
    try { fs.writeSync(fd, after); fs.fsyncSync(fd); } finally { fs.closeSync(fd); }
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
      contentHash: sha256hex(final),
    });
    if (!unmanagedOk) {
      throw new EnvCasError('.env unmanaged content changed across rename; journaled for reconciliation');
    }
    return { attempts: attempt, managed: parseManaged(final), contentHash: sha256hex(final) };
  }
  throw new EnvCasError(`.env kept changing across ${maxRetries} CAS attempts; refusing to force`);
}
