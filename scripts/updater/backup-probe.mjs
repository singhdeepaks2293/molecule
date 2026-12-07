#!/usr/bin/env node
// Real trusted-helper backup-volume probe. Run ONLY inside the
// helper one-off (10002:10003) with /backups mounted RW. Creates a
// nonce probe file O_EXCL mode 0640, fsyncs file+dir, lstats it and
// prints JSON; it deliberately does NOT delete the probe — the
// sidecar lstats/reads the same path (proving same volume, helper
// create, group inheritance and sidecar read) and unlinks it.
// Usage: backup-probe.mjs /backups/.backup-probe-<op>-<rand> <nonce>
import fs from 'node:fs';
import path from 'node:path';

const [file, nonce] = process.argv.slice(2);
if (!file || !nonce || path.dirname(file) !== '/backups' ||
    !/^\.backup-probe-[A-Za-z0-9][A-Za-z0-9._-]*$/.test(path.basename(file))) {
  console.error(JSON.stringify({ ok: false, error: 'usage: backup-probe.mjs /backups/.backup-probe-<id> <nonce>' }));
  process.exit(2);
}
try {
  const dirStat = fs.lstatSync('/backups');
  if (dirStat.isSymbolicLink() || !dirStat.isDirectory()) {
    throw new Error('/backups is not a real directory (symlink/non-dir refused)');
  }
  const fd = fs.openSync(file, 'wx', 0o640);
  try {
    fs.writeSync(fd, nonce + '\n');
    fs.fchmodSync(fd, 0o640);
    try { fs.fchownSync(fd, -1, 10003); } catch { /* lstat below is the verdict */ }
    fs.fsyncSync(fd);
  } finally { fs.closeSync(fd); }
  const dirFd = fs.openSync('/backups', 'r');
  try { fs.fsyncSync(dirFd); } finally { fs.closeSync(dirFd); }
  const st = fs.lstatSync(file);
  console.log(JSON.stringify({
    ok: true, path: file, uid: st.uid, gid: st.gid,
    mode: st.mode & 0o777, size: st.size,
    dirUid: dirStat.uid, dirGid: dirStat.gid, dirMode: dirStat.mode & 0o7777,
  }));
} catch (e) {
  console.error(JSON.stringify({ ok: false, error: e.message }));
  process.exit(1);
}
