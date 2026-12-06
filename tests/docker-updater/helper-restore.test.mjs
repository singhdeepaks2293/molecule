// Trusted-helper restore unit tests. Uses a real SQLite file via the
// sqlite3 CLI when available; skips honestly when it is not (the
// helper image always bundles sqlite3).
import { test } from "node:test";
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { existsSync, mkdtempSync, readFileSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { restore } from "../../scripts/adopt/helper-restore.mjs";

const hasSqlite = spawnSync("sqlite3", ["--version"], { encoding: "utf8" }).status === 0;

function makeDb(path, value) {
  const res = spawnSync("sqlite3", [path,
    `CREATE TABLE t(v TEXT); INSERT INTO t VALUES('${value}');`], { encoding: "utf8" });
  assert.equal(res.status, 0, res.stderr);
}
const sha256 = (p) => createHash("sha256").update(readFileSync(p)).digest("hex");

test("atomic restore installs verified backup, removes stale wal/shm", (t) => {
  if (!hasSqlite) { t.skip("sqlite3 CLI not available on this host"); return; }
  const dir = mkdtempSync(join(tmpdir(), "helper-restore-"));
  const backup = join(dir, "backup.db");
  makeDb(backup, "restored");
  writeFileSync(join(dir, "molecule.db"), "old");
  writeFileSync(join(dir, "molecule.db-wal"), "stale");
  writeFileSync(join(dir, "molecule.db-shm"), "stale");
  const result = restore({ backup, dataDir: dir, expectedSha256: sha256(backup) });
  assert.equal(result.installed, true);
  assert.equal(result.verifiedInPlace, true);
  assert.equal(existsSync(join(dir, "molecule.db-wal")), false);
  assert.equal(existsSync(join(dir, "molecule.db-shm")), false);
  const q = spawnSync("sqlite3", ["-readonly", join(dir, "molecule.db"), "SELECT v FROM t;"],
    { encoding: "utf8" });
  assert.equal(q.stdout.trim(), "restored");
});

test("hash mismatch refuses and leaves live DB untouched", (t) => {
  if (!hasSqlite) { t.skip("sqlite3 CLI not available on this host"); return; }
  const dir = mkdtempSync(join(tmpdir(), "helper-restore-"));
  const backup = join(dir, "backup.db");
  makeDb(backup, "x");
  writeFileSync(join(dir, "molecule.db"), "live");
  assert.throws(
    () => restore({ backup, dataDir: dir, expectedSha256: "0".repeat(64) }),
    /does not match/);
  assert.equal(readFileSync(join(dir, "molecule.db"), "utf8"), "live");
});

test("corrupt backup is never installed", (t) => {
  if (!hasSqlite) { t.skip("sqlite3 CLI not available on this host"); return; }
  const dir = mkdtempSync(join(tmpdir(), "helper-restore-"));
  const backup = join(dir, "backup.db");
  writeFileSync(backup, "not a database at all");
  writeFileSync(join(dir, "molecule.db"), "live");
  assert.throws(() => restore({ backup, dataDir: dir }), /integrity_check|sqlite3/);
  assert.equal(readFileSync(join(dir, "molecule.db"), "utf8"), "live");
});

test("verify-only does not install", (t) => {
  if (!hasSqlite) { t.skip("sqlite3 CLI not available on this host"); return; }
  const dir = mkdtempSync(join(tmpdir(), "helper-restore-"));
  const backup = join(dir, "backup.db");
  makeDb(backup, "x");
  const result = restore({ backup, dataDir: dir, verifyOnly: true });
  assert.equal(result.verifiedStandalone, true);
  assert.equal(result.installed, false);
  assert.equal(existsSync(join(dir, "molecule.db")), false);
});
