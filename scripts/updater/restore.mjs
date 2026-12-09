#!/usr/bin/env node
// Atomic DB restore, executed INSIDE the trusted helper one-off
// (plan D4 step 11, correction 8). Helper image contract:
//   /usr/local/bin/molecule-engine   (engine CLI modes)
//   /opt/updater/restore.mjs         (this file)
//   node + sqlite3 available
// Mounts: data volume RW at /data (only RW data mount in the design),
// backup-artifact volume RO at /backups, network none.
//
// Procedure: copy verified backup to a temp file on the data volume
// (same filesystem), verify temp copy (hash + integrity/FK), 0600,
// fsync temp, atomic rename over molecule.db, remove stale
// -wal/-shm, fsync directory, re-verify in place.
// Crash points: before rename live DB untouched (temp discarded /
// re-copied idempotently); after rename before WAL/SHM removal,
// reconciliation removes stale files and re-verifies before any
// engine start; after removal, verify-in-place gates previous start.
//
// Usage: node restore.mjs --backup /backups/backup-<op>.db \
//          --data-dir /data --expected-sha256 <hex> [--owner-uid 10002]
import fs from 'node:fs';
import path from 'node:path';
import { spawnSync } from 'node:child_process';
import { createHash } from 'node:crypto';

function parseArgs(argv) {
  const out = {};
  for (let i = 0; i < argv.length; i += 2) out[argv[i].replace(/^--/, '')] = argv[i + 1];
  return out;
}
const sha256File = (f) => createHash('sha256').update(fs.readFileSync(f)).digest('hex');
function fsyncDir(dir) {
  const fd = fs.openSync(dir, 'r');
  try { fs.fsyncSync(fd); } finally { fs.closeSync(fd); }
}
function sqliteSchemaVersion(file) {
  const uri = `file:${file.split('/').map(encodeURIComponent).join('/')}?mode=ro`;
  const r = spawnSync('sqlite3', ['-readonly', uri,
    'SELECT COALESCE(MAX(version),0) FROM schema_migrations;'],
    { encoding: 'utf8', timeout: 120000 });
  if (r.status !== 0) throw new Error(`schema read failed on ${file}: ${r.stdout} ${r.stderr}`);
  return Number(r.stdout.trim());
}
function sqliteCheck(file, expectedSchemaVersion = null) {
  const uri = `file:${file.split('/').map(encodeURIComponent).join('/')}?mode=ro`;
  for (const pragma of ['PRAGMA integrity_check;', 'PRAGMA foreign_key_check;']) {
    const r = spawnSync('sqlite3', ['-readonly', uri, pragma], { encoding: 'utf8', timeout: 120000 });
    const ok = pragma.includes('integrity') ? r.stdout.trim() === 'ok' : r.stdout.trim() === '';
    if (r.status !== 0 || !ok) throw new Error(`${pragma} failed on ${file}: ${r.stdout} ${r.stderr}`);
  }
  if (expectedSchemaVersion !== null && expectedSchemaVersion !== undefined) {
    const schema = sqliteSchemaVersion(file);
    if (schema !== Number(expectedSchemaVersion)) {
      throw new Error(`schema version ${schema} != expected ${expectedSchemaVersion} on ${file}`);
    }
  }
}

export function restoreDb({ backup, dataDir, expectedSha256, expectedSchemaVersion = null, ownerUid = null, ownerGid = null, backupGid = 10003, backupMode = 0o640 }) {
  if (!expectedSha256 || !/^[0-9a-f]{64}$/.test(expectedSha256)) {
    throw new Error('expected backup sha256 required; refusing unverified restore');
  }
  // Refuse symlink/traversal backups: the helper mounts /backups RO,
  // but a planted symlink must not redirect restore to another file
  // whose hash an attacker also controls via expected-sha256.
  const lst = fs.lstatSync(backup);
  if (lst.isSymbolicLink() || !lst.isFile()) {
    throw new Error(`backup ${backup} is not a regular file (symlink/non-file refused); live DB untouched`);
  }
  if (!/^backup-[A-Za-z0-9][A-Za-z0-9._-]*\.db$/.test(path.basename(backup)) ||
      path.basename(backup).includes('..')) {
    throw new Error(`refusing unsafe backup name ${path.basename(backup)}; live DB untouched`);
  }
  if ((lst.mode & 0o777) !== backupMode || lst.gid !== backupGid) {
    throw new Error(`backup ${backup} ${lst.uid}:${lst.gid} mode ${(lst.mode & 0o777).toString(8)} != helper:10003 0640; live DB untouched`);
  }
  const backupHash = sha256File(backup);
  if (backupHash !== expectedSha256) {
    throw new Error(`backup hash ${backupHash} != expected ${expectedSha256}; live DB untouched`);
  }
  sqliteCheck(backup, expectedSchemaVersion);
  const live = path.join(dataDir, 'molecule.db');
  const tmp = path.join(dataDir, `.molecule.db.restore-tmp`);
  // Idempotent: a leftover temp from a crashed restore is discarded.
  try { fs.unlinkSync(tmp); } catch { /* absent */ }
  fs.copyFileSync(backup, tmp);
  if (sha256File(tmp) !== expectedSha256) {
    fs.unlinkSync(tmp);
    throw new Error('temp copy hash mismatch; live DB untouched');
  }
  sqliteCheck(tmp, expectedSchemaVersion);
  fs.chmodSync(tmp, 0o600);
  if (ownerUid !== null) {
    // Helper runs 10002:10003: chowning to gid=ownerUid (10002)
    // EPERMs because the helper is not in that group. The DB is
    // 0600 owner-only, so land uid exactly and gid as the rpc
    // group the helper actually carries (or leave gid unchanged
    // when already the owner). Verify by lstat, never assume.
    const gid = ownerGid ?? (typeof process.getgid === 'function' ? process.getgid() : -1);
    try { fs.chownSync(tmp, ownerUid, gid); }
    catch (e) {
      const st = fs.lstatSync(tmp);
      if (st.uid !== ownerUid) {
        throw new Error(`chown temp db to engine uid ${ownerUid} failed: ${e.message}`);
      }
      // Already engine-owned; gid is immaterial at 0600.
    }
    const st = fs.lstatSync(tmp);
    if (st.uid !== ownerUid || (st.mode & 0o777) !== 0o600) {
      throw new Error(`restored temp db ${st.uid}:${st.gid} mode ${(st.mode & 0o777).toString(8)} != engine ${ownerUid} 0600; live DB untouched`);
    }
  }
  const fd = fs.openSync(tmp, 'r');
  try { fs.fsyncSync(fd); } finally { fs.closeSync(fd); }
  fs.renameSync(tmp, live); // atomic, same filesystem
  for (const suffix of ['-wal', '-shm']) {
    try { fs.unlinkSync(live + suffix); } catch { /* absent */ }
  }
  fsyncDir(dataDir);
  sqliteCheck(live, expectedSchemaVersion);
  return { restored: live, sha256: sha256File(live),
    schemaVersion: sqliteSchemaVersion(live) };
}

if (import.meta.url === `file://${process.argv[1]}`) {
  try {
    const args = parseArgs(process.argv.slice(2));
    const result = restoreDb({
      backup: args.backup, dataDir: args['data-dir'] || '/data',
      expectedSha256: args['expected-sha256'],
      expectedSchemaVersion: args['expected-schema-version']
        ? Number(args['expected-schema-version']) : null,
      ownerUid: args['owner-uid'] ? Number(args['owner-uid']) : null,
      ownerGid: args['owner-gid'] ? Number(args['owner-gid']) : null,
    });
    console.log(JSON.stringify({ ok: true, ...result }));
  } catch (e) {
    console.error(JSON.stringify({ ok: false, error: e.message }));
    process.exit(1);
  }
}
