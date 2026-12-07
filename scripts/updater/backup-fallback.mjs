#!/usr/bin/env node
// Quiesced-copy WAL fallback (plan D4 step 7, Q-2), run ONLY inside the
// trusted helper one-off. Precondition proven by the sidecar before
// invoking: old engine exited, gate set, sole-writer asserted, no
// writer can start — so molecule.db + molecule.db-wal on the
// read-only data mount are static files. Copies both (hashing each)
// to a fresh mkdtemp workdir on the backups volume, then runs the
// engine Online Backup API from that read-write copy. Consistency
// comes from the no-writer precondition; the artifact is still
// produced and verified via the Backup API, never a raw file copy.
// A predictable .quiesced-<pid> dir is never reused: a stale WAL
// from a crashed fallback must not be replayed into a later backup.
// Usage: backup-fallback.mjs <srcDb> <dstBackup> [engineBin]
import fs from 'node:fs';
import path from 'node:path';
import { createHash } from 'node:crypto';
import { spawnSync } from 'node:child_process';

const [src, dst, engineBin = '/usr/local/bin/molecule-engine'] = process.argv.slice(2);
if (!src || !dst) { console.error('usage: backup-fallback.mjs <srcDb> <dstBackup> [engineBin]'); process.exit(2); }

function lstatRegular(file, { required = true } = {}) {
  let st;
  try { st = fs.lstatSync(file); } catch (e) {
    if (e.code === 'ENOENT' && !required) return null;
    throw e;
  }
  if (st.isSymbolicLink() || !st.isFile()) {
    throw new Error(`${file} is not a regular file (symlink/non-file refused)`);
  }
  return st;
}

const dstDir = path.dirname(dst);
const dirStat = fs.lstatSync(dstDir);
if (dirStat.isSymbolicLink() || !dirStat.isDirectory()) {
  console.error(JSON.stringify({ ok: false, error: `${dstDir} is not a real directory` }));
  process.exit(1);
}
const workDir = fs.mkdtempSync(path.join(dstDir, '.quiesced-'));
let exitCode = 1;
try {
  fs.chmodSync(workDir, 0o700);
  const copyDb = path.join(workDir, 'molecule.db');
  for (const suffix of ['', '-wal']) {
    const from = src + suffix;
    const st = lstatRegular(from, { required: suffix === '' });
    if (!st) continue;
    const data = fs.readFileSync(from);
    if (data.length !== st.size) throw new Error(`${from} changed size during quiesced copy; refusing`);
    const hash = createHash('sha256').update(data).digest('hex');
    const fd = fs.openSync(copyDb + suffix, 'wx', 0o600);
    try { fs.writeSync(fd, data); fs.fsyncSync(fd); } finally { fs.closeSync(fd); }
    console.log(JSON.stringify({ copied: path.basename(from), sha256: hash, size: data.length }));
  }
  // The orchestrator invokes this fallback only after the direct backup
  // failed and before any backup-verified journal record, so an existing
  // destination is that attempt's unverified partial file (the engine
  // creates dst, then fails, and --backup-db refuses to overwrite).
  // Discard only a regular file proven by lstat; a symlink/non-file
  // at the destination is refused, never unlinked-and-followed.
  for (const suffix of ['', '-wal', '-shm']) {
    const partial = dst + suffix;
    let st = null;
    try { st = fs.lstatSync(partial); } catch (e) { if (e.code !== 'ENOENT') throw e; }
    if (!st) continue;
    if (st.isSymbolicLink() || !st.isFile()) {
      throw new Error(`partial backup ${partial} is not a regular file; refusing to discard`);
    }
    fs.unlinkSync(partial);
    console.log(JSON.stringify({ removedUnverifiedPartial: path.basename(partial) }));
  }
  const r = spawnSync(engineBin, ['--backup-db', copyDb, dst], { encoding: 'utf8' });
  process.stdout.write(r.stdout || '');
  process.stderr.write(r.stderr || '');
  exitCode = r.status ?? 1;
  if (exitCode === 0) {
    // Artifact contract: helper-owned, rpc group, 0640 so the
    // sidecar can verify/delete. Engine already lands this; assert
    // it here too so a stale helper binary cannot strand verify.
    const st = lstatRegular(dst);
    if ((st.mode & 0o777) !== 0o640 || st.gid !== 10003) {
      try { fs.chownSync(dst, -1, 10003); } catch { /* verdict below */ }
      fs.chmodSync(dst, 0o640);
      const after = fs.lstatSync(dst);
      if ((after.mode & 0o777) !== 0o640 || after.gid !== 10003) {
        console.error(JSON.stringify({ ok: false,
          error: `backup artifact ${after.uid}:${after.gid} mode ${(after.mode & 0o777).toString(8)} != helper:10003 0640` }));
        exitCode = 1;
      }
    }
  }
} catch (e) {
  console.error(JSON.stringify({ ok: false, error: e.message }));
  exitCode = 1;
} finally {
  fs.rmSync(workDir, { recursive: true, force: true });
}
process.exit(exitCode);
