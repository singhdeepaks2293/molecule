#!/usr/bin/env node
// Quiesced-copy WAL fallback (plan D4 step 7, Q-2), run ONLY inside the
// trusted helper one-off. Precondition proven by the sidecar before
// invoking: old engine exited, gate set, no writer can start — so
// molecule.db + molecule.db-wal on the read-only data mount are static
// files. Copies both (hashing each) to the backups volume, then runs
// the engine Online Backup API from that read-write copy. Consistency
// comes from the no-writer precondition; the artifact is still produced
// and verified via the Backup API, never a raw file copy.
// Usage: backup-fallback.mjs <srcDb> <dstBackup> [engineBin]
import fs from 'node:fs';
import path from 'node:path';
import { createHash } from 'node:crypto';
import { spawnSync } from 'node:child_process';

const [src, dst, engineBin = '/usr/local/bin/molecule-engine'] = process.argv.slice(2);
if (!src || !dst) { console.error('usage: backup-fallback.mjs <srcDb> <dstBackup> [engineBin]'); process.exit(2); }
const workDir = path.join(path.dirname(dst), `.quiesced-${process.pid}`);
fs.mkdirSync(workDir, { recursive: true });
try {
  const copyDb = path.join(workDir, 'molecule.db');
  for (const suffix of ['', '-wal']) {
    const from = src + suffix;
    if (!fs.existsSync(from)) {
      if (suffix === '') throw new Error(`source db missing: ${from}`);
      continue;
    }
    const data = fs.readFileSync(from);
    const hash = createHash('sha256').update(data).digest('hex');
    fs.writeFileSync(copyDb + suffix, data, { mode: 0o600 });
    const fd = fs.openSync(copyDb + suffix, 'r'); fs.fsyncSync(fd); fs.closeSync(fd);
    console.log(JSON.stringify({ copied: path.basename(from), sha256: hash, size: data.length }));
  }
  const r = spawnSync(engineBin, ['--backup-db', copyDb, dst], { encoding: 'utf8' });
  process.stdout.write(r.stdout || '');
  process.stderr.write(r.stderr || '');
  process.exit(r.status ?? 1);
} finally {
  fs.rmSync(workDir, { recursive: true, force: true });
}
