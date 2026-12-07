import { test } from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { spawnSync, execFileSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';

const FALLBACK = fileURLToPath(new URL('../backup-fallback.mjs', import.meta.url));

// Quiesced-copy is the PRIMARY backup method (live op13d0dfd2:
// direct RO --backup-db on the WAL database / RO mount failed
// "unable to open database file" — no writable -shm). No direct
// attempt precedes it, so an existing destination is never an
// unverified partial to discard: refuse it untouched.
test('quiesced-copy backup refuses an existing destination untouched', () => {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'backup-fallback-'));
  try {
    const src = path.join(dir, 'molecule.db');
    const dst = path.join(dir, 'backup-op1.db');
    fs.writeFileSync(src, 'source-db-bytes');
    fs.writeFileSync(dst, 'pre-existing');
    fs.writeFileSync(dst + '-wal', 'pre-existing-wal');
    const engine = path.join(dir, 'fake-engine.mjs');
    fs.writeFileSync(engine, '#!/usr/bin/env node\nprocess.exit(9);\n', { mode: 0o755 });
    const r = spawnSync('node', [FALLBACK, src, dst, engine], { encoding: 'utf8' });
    assert.notEqual(r.status, 0);
    assert.match(r.stdout + r.stderr, /already exists; refusing/);
    assert.equal(fs.readFileSync(dst, 'utf8'), 'pre-existing');
    assert.equal(fs.readFileSync(dst + '-wal', 'utf8'), 'pre-existing-wal');
  } finally {
    fs.rmSync(dir, { recursive: true, force: true });
  }
});

// The copy must carry db+wal (WAL frames are live data) and never
// -shm (stale wal-index must not be replayed; the engine recovers
// the WAL from the RW copy and builds its own -shm).
test('quiesced-copy copies db+wal, never -shm, then backs up from copy', () => {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'backup-fallback-'));
  try {
    const src = path.join(dir, 'molecule.db');
    const dst = path.join(dir, 'backup-op1.db');
    fs.writeFileSync(src, 'db-bytes');
    fs.writeFileSync(src + '-wal', 'wal-bytes');
    fs.writeFileSync(src + '-shm', 'stale-shm');
    const engine = path.join(dir, 'fake-engine.mjs');
    fs.writeFileSync(engine, `#!/usr/bin/env node
import fs from 'node:fs';
const [flag, copyDb, out] = process.argv.slice(2);
if (flag !== '--backup-db') process.exit(2);
if (fs.existsSync(copyDb + '-shm')) { console.error('shm copied'); process.exit(9); }
fs.writeFileSync(out, fs.readFileSync(copyDb, 'utf8') + '+' +
  fs.readFileSync(copyDb + '-wal', 'utf8'));
fs.chmodSync(out, 0o640);
try { fs.chownSync(out, -1, 10003); } catch {}
console.log(JSON.stringify({ ok: true }));
`, { mode: 0o755 });
    const r = spawnSync('node', [FALLBACK, src, dst, engine], { encoding: 'utf8' });
    assert.equal(r.status, 0, r.stdout + r.stderr);
    assert.equal(fs.readFileSync(dst, 'utf8'), 'db-bytes+wal-bytes');
    assert.match(r.stdout, /"copied":"molecule.db-wal"/);
    assert.ok(!fs.readdirSync(dir).some((n) => n.startsWith('.quiesced-')),
      'mkdtemp workdir cleaned');
  } finally {
    fs.rmSync(dir, { recursive: true, force: true });
  }
});

// Real WAL shape (live op13d0dfd2): rows live only in -wal, data
// dir read-only. Quiesced-copy + Backup API from the RW copy must
// produce a backup containing the WAL rows, schema intact.
test('quiesced-copy backup incorporates live WAL rows from RO source', () => {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'backup-wal-'));
  try {
    const srcDir = path.join(dir, 'data'); fs.mkdirSync(srcDir);
    const src = path.join(srcDir, 'molecule.db');
    const dst = path.join(dir, 'backup-op1.db');
    const engine = path.join(dir, 'fake-engine.mjs');
    fs.writeFileSync(engine, `#!/usr/bin/env node
import { execFileSync } from 'node:child_process';
import fs from 'node:fs';
const [flag, copyDb, out] = process.argv.slice(2);
if (flag !== '--backup-db') process.exit(2);
execFileSync('sqlite3', [copyDb, '.backup ' + out]);
fs.chmodSync(out, 0o640);
try { fs.chownSync(out, -1, 10003); } catch {}
console.log(JSON.stringify({ ok: true }));
`, { mode: 0o755 });
    // Hold the WAL open (no checkpoint) while the backup runs,
    // with the source directory read-only like the RO mount.
    execFileSync('python3', ['-c', `
import os, sqlite3, subprocess, sys
src, dst, engine, fallback = sys.argv[1:5]
c = sqlite3.connect(src)
c.execute('PRAGMA journal_mode=WAL')
c.execute('PRAGMA wal_autocheckpoint=0')
c.execute('CREATE TABLE schema_migrations(version INTEGER)')
c.execute('INSERT INTO schema_migrations VALUES (30)')
c.execute('CREATE TABLE t(v TEXT)')
c.execute("INSERT INTO t VALUES ('wal-only-row')")
c.commit()
assert os.path.exists(src + '-wal') and os.path.getsize(src + '-wal') > 0
os.chmod(os.path.dirname(src), 0o555)
try:
    r = subprocess.run(['node', fallback, src, dst, engine],
                       capture_output=True, text=True)
finally:
    os.chmod(os.path.dirname(src), 0o755)
print(r.stdout, r.stderr)
sys.exit(r.returncode)
`, src, dst, engine, FALLBACK], { encoding: 'utf8' });
    const out = execFileSync('sqlite3', [dst,
      'SELECT version FROM schema_migrations; SELECT v FROM t;'],
      { encoding: 'utf8' });
    assert.equal(out.trim(), '30\nwal-only-row');
    assert.equal(fs.statSync(dst).mode & 0o777, 0o640);
  } finally {
    fs.rmSync(dir, { recursive: true, force: true });
  }
});

// Regression (#35 live, operation 0d2bbee1): the fallback script runs
// inside the trusted-helper image pinned at adoption. ensureHelperImage
// returned that frozen pin whenever it existed, so helper script fixes
// in rebuilt updater images never took effect. A bundled helper whose
// ID differs from the pin must be loaded and the pin advanced.
test('ensureHelperImage advances a stale adoption pin to the bundled helper', async () => {
  const { ensureHelperImage } = await import('../sidecar.mjs');
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'helper-pin-'));
  try {
    const tar = path.join(dir, 'helper.tar');
    const meta = path.join(dir, 'helper.json');
    fs.writeFileSync(tar, 'tar-bytes');
    const bundled = 'sha256:' + 'b'.repeat(64);
    const stale = 'sha256:' + 'a'.repeat(64);
    fs.writeFileSync(meta, JSON.stringify({ imageId: bundled }));
    fs.writeFileSync(path.join(dir, '.env'), `MOLECULE_HELPER_IMAGE_ID=${stale}\n`);
    const loaded = [];
    const observations = [];
    const sc = {
      cfg: { helperImageId: stale, helperTar: tar, helperMeta: meta, projectDirectory: dir, operatorUid: process.getuid(), expectedRpcGid: process.getgid() },
      docker: {
        inspectImage: async (id) => ({ Id: id }),
        loadImageTar: async (buf) => { loaded.push(buf.toString()); },
        imageIdOf: async () => bundled,
      },
      journal: { observation: (a, d) => observations.push([a, d]), append: () => {}, intent: () => ({ seq: 1 }) },
      journalError: null,
    };
    assert.equal(await ensureHelperImage(sc), bundled);
    assert.deepEqual(loaded, ['tar-bytes']);
    assert.match(fs.readFileSync(path.join(dir, '.env'), 'utf8'),
      new RegExp(`MOLECULE_HELPER_IMAGE_ID=${bundled}`));
    assert.equal(observations.at(-1)[0], 'helper-image-updated');
    // Second call with matching pin: no reload.
    assert.equal(await ensureHelperImage(sc), bundled);
    assert.equal(loaded.length, 1);
  } finally {
    fs.rmSync(dir, { recursive: true, force: true });
  }
});
