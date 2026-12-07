// Backup verification by the sidecar itself (plan D1/D4 step 7):
// bundled pinned sqlite3 CLI, read-only integrity_check +
// foreign_key_check, plus SHA-256. The helper's say-so is never the
// verification record. Structural integrity of the file is what this
// proves; consistency/currency come from the Backup API method and
// the no-writer precondition.
import fs from 'node:fs';
import path from 'node:path';
import { fsyncDir } from './canonical.mjs';
import { runArgv } from './compose.mjs';
import { sha256File } from './canonical.mjs';

export async function verifyBackupFile(file, { sqliteBin = 'sqlite3', runner = runArgv, expectedHash = null } = {}) {
  const stat = fs.statSync(file);
  const hash = sha256File(file);
  if (expectedHash && hash !== expectedHash) {
    throw new Error(`backup hash ${hash} != journaled ${expectedHash}`);
  }
  const uri = `file:${file}?mode=ro`;
  const integrity = await runner([sqliteBin, '-readonly', uri, 'PRAGMA integrity_check;'],
    { timeoutMs: 120000 });
  if (integrity.code !== 0 || integrity.stdout.trim() !== 'ok') {
    throw new Error(`backup integrity_check failed: ${integrity.stdout.trim()} ${integrity.stderr.trim()}`);
  }
  const fk = await runner([sqliteBin, '-readonly', uri, 'PRAGMA foreign_key_check;'],
    { timeoutMs: 120000 });
  if (fk.code !== 0 || fk.stdout.trim() !== '') {
    throw new Error(`backup foreign_key_check failed: ${fk.stdout.trim()} ${fk.stderr.trim()}`);
  }
  const schema = await runner([sqliteBin, '-readonly', uri,
    'SELECT COALESCE(MAX(version),0) FROM schema_migrations;'], { timeoutMs: 30000 });
  const schemaVersion = schema.code === 0 ? Number(schema.stdout.trim()) : null;
  // Durability before the journal calls this backup verified: the
  // helper fsyncs on create, but the sidecar re-fsyncs file + dir
  // so a host crash after backup-verified cannot lose the artifact
  // the journal (itself fsynced) claims exists.
  const fd = fs.openSync(file, 'r');
  try { fs.fsyncSync(fd); } finally { fs.closeSync(fd); }
  fsyncDir(path.dirname(file));
  return { path: file, sha256: hash, size: stat.size, schemaVersion,
    integrity: 'ok', foreignKeys: 'ok', fsynced: true };
}
