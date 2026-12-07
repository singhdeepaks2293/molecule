#!/usr/bin/env node
// Trusted-helper DB size probe: the sidecar's RO /data mount cannot
// stat molecule.db (0600 engine-owned inside a 0700 dir), so disk
// preflight sizing must come from the helper (engine uid), never a
// guessed 0. lstat only; symlinks refused; missing WAL = 0.
// Usage: db-size.mjs /data/molecule.db
import fs from 'node:fs';

const [db] = process.argv.slice(2);
if (!db) { console.error(JSON.stringify({ ok: false, error: 'usage: db-size.mjs <db>' })); process.exit(2); }
try {
  const sizes = {};
  for (const suffix of ['', '-wal', '-shm']) {
    const file = db + suffix;
    let st = null;
    try { st = fs.lstatSync(file); } catch (e) {
      if (e.code === 'ENOENT' && suffix) { sizes[suffix || 'db'] = 0; continue; }
      throw e;
    }
    if (st.isSymbolicLink() || !st.isFile()) throw new Error(`${file} is not a regular file`);
    sizes[suffix || 'db'] = st.size;
  }
  console.log(JSON.stringify({ ok: true, ...sizes,
    totalBytes: sizes.db + (sizes['-wal'] || 0) }));
} catch (e) {
  console.error(JSON.stringify({ ok: false, error: e.message }));
  process.exit(1);
}
