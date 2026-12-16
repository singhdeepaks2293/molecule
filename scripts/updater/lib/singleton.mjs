// Sidecar singleton via flock(2) on a lock file in the shared
// journal volume. Two sidecars sharing one journal/gate/keys set
// would double-issue attestations and race lifecycle actions; the
// second must refuse to start, not serve operator endpoints.
// Node stdlib has no flock, so a tiny python3 holder (already a
// sidecar dependency for SO_PEERCRED) takes LOCK_EX|LOCK_NB and
// holds it while its stdin pipe stays open. Parent death closes
// the pipe, the holder exits, and the lock releases — no stale
// lock file can strand a restarted sidecar.
import fs from 'node:fs';
import path from 'node:path';
import { spawn } from 'node:child_process';

export const SINGLETON_LOCK_FILE = '.sidecar-singleton.lock';

const HOLDER = `
import fcntl, os, sys
path = sys.argv[1]
fd = os.open(path, os.O_CREAT | os.O_RDWR, 0o600)
try:
    fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
except BlockingIOError:
    print("locked", flush=True)
    sys.exit(3)
os.ftruncate(fd, 0)
os.write(fd, (str(os.getppid()) + "\\n").encode())
os.fsync(fd)
print("acquired", flush=True)
# Hold until parent closes stdin (death or explicit release).
while sys.stdin.buffer.read(4096):
    pass
`;

export async function acquireSingletonLock(dir, { pythonBin = 'python3', spawnFn = spawn } = {}) {
  fs.mkdirSync(dir, { recursive: true });
  const lockPath = path.join(dir, SINGLETON_LOCK_FILE);
  const child = spawnFn(pythonBin, ['-c', HOLDER, lockPath],
    { stdio: ['pipe', 'pipe', 'pipe'] });
  let out = '';
  let err = '';
  child.stdout.on('data', (c) => { out += c; });
  child.stderr.on('data', (c) => { err += c; });
  const verdict = await new Promise((resolve, reject) => {
    const timer = setTimeout(() => reject(new Error('singleton lock holder timed out')), 60000);
    child.stdout.on('data', () => {
      if (out.includes('acquired')) { clearTimeout(timer); resolve('acquired'); }
      if (out.includes('locked')) { clearTimeout(timer); resolve('locked'); }
    });
    child.on('error', (e) => { clearTimeout(timer); reject(e); });
    child.on('exit', (code) => {
      clearTimeout(timer);
      if (out.includes('acquired')) resolve('acquired');
      else if (out.includes('locked') || code === 3) resolve('locked');
      else reject(new Error(`singleton lock holder exited ${code}: ${err.trim()}`));
    });
  }).catch((e) => { try { child.kill(); } catch {} throw e; });
  if (verdict !== 'acquired') {
    try { child.stdin.end(); } catch {}
    throw new Error(
      `another updater sidecar already holds the singleton flock (${lockPath}); refusing to start a second sidecar`);
  }
  let released = false;
  return {
    lockPath,
    child,
    release() {
      if (released) return;
      released = true;
      try { child.stdin.end(); } catch {}
    },
  };
}
