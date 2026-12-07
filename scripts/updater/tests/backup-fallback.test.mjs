import { test } from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { spawnSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';

const FALLBACK = fileURLToPath(new URL('../backup-fallback.mjs', import.meta.url));

// Regression (#35 live, operation fe78871d): the direct RO backup created
// the destination file and then failed; the fallback's --backup-db then
// refused to overwrite that unverified partial, failing the whole update.
// The fallback must discard the partial and redo the backup.
test('backup fallback replaces unverified partial destination left by failed direct backup', () => {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'backup-fallback-'));
  try {
    const src = path.join(dir, 'molecule.db');
    const dst = path.join(dir, 'backup-op1.db');
    fs.writeFileSync(src, 'source-db-bytes');
    fs.writeFileSync(dst, 'partial-from-failed-direct-backup');
    fs.writeFileSync(dst + '-wal', 'partial-wal');
    // Fake engine mirroring backup_db_cli: refuse existing dst, else write it.
    const engine = path.join(dir, 'fake-engine.mjs');
    fs.writeFileSync(engine, `#!/usr/bin/env node
import fs from 'node:fs';
const [flag, copyDb, out] = process.argv.slice(2);
if (flag !== '--backup-db') process.exit(2);
if (fs.existsSync(out)) {
  console.error(JSON.stringify({ error: 'backup destination already exists; refusing to overwrite', ok: false }));
  process.exit(1);
}
fs.writeFileSync(out, fs.readFileSync(copyDb));
console.log(JSON.stringify({ ok: true }));
`, { mode: 0o755 });

    const r = spawnSync('node', [FALLBACK, src, dst, engine], { encoding: 'utf8' });
    assert.equal(r.status, 0, r.stdout + r.stderr);
    assert.equal(fs.readFileSync(dst, 'utf8'), 'source-db-bytes');
    assert.equal(fs.existsSync(dst + '-wal'), false);
    assert.match(r.stdout, /removedUnverifiedPartial/);
  } finally {
    fs.rmSync(dir, { recursive: true, force: true });
  }
});
