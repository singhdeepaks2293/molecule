#!/usr/bin/env node
// Trusted-helper atomic restore (plan D1 correction 3, D4 step 11,
// correction 8). Runs ONLY inside the trusted helper image
// (Dockerfile.helper), networkless, as UID 10002, with the data volume
// read-write (the only RW data mount besides the app) and the
// backup-artifact volume read-only. Never run from a candidate image.
//
//   node /opt/molecule-helper/restore.mjs \
//     --backup /backups/backup-<operationId>.db \
//     --data-dir /data \
//     [--expected-sha256 <hex>] [--verify-only]
//
// Protocol (crash-safe at every point):
//   1. hash the backup; refuse on expected-hash mismatch.
//   2. integrity_check + foreign_key_check the backup standalone
//      (bundled sqlite3, read-only). A backup that does not pass is
//      never installed.
//   3. copy to a temp file ON the data volume (same filesystem),
//      fsync, re-hash + re-check the temp copy, chmod 0600.
//   4. atomic rename over molecule.db; remove stale -wal/-shm;
//      fsync the directory.
//   5. re-verify in place (integrity/FK on the installed file).
// Crash before rename: live DB untouched, temp discarded/re-copied
// idempotently. Crash after rename before WAL/SHM removal:
// reconciliation removes stale files and re-verifies before any
// engine start. There is no window without a complete database.
//
// Ownership: the helper runs as the engine UID (10002), so the
// installed file is engine-owned by construction. If the data
// directory is not writable by 10002 this refuses honestly; it does
// not escalate (no root, cap_drop ALL, no-new-privileges).

import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import {
  chmodSync, closeSync, copyFileSync, existsSync, fsyncSync,
  openSync, readFileSync, renameSync, rmSync, statSync,
} from "node:fs";
import { join } from "node:path";

function parseArgs(argv) {
  const out = {};
  for (let i = 0; i < argv.length; i++) {
    const a = argv[i];
    if (a === "--verify-only") out.verifyOnly = true;
    else if (a.startsWith("--")) out[a.slice(2)] = argv[++i];
    else throw new Error(`unexpected argument: ${a}`);
  }
  return out;
}

function sha256File(path) {
  return createHash("sha256").update(readFileSync(path)).digest("hex");
}

function sqliteCheck(path) {
  // Read-only standalone checks via bundled sqlite3. argv only.
  for (const pragma of ["integrity_check", "foreign_key_check"]) {
    const res = spawnSync("sqlite3", ["-readonly", "-batch", "-noheader", path, `PRAGMA ${pragma};`], {
      encoding: "utf8", timeout: 120_000,
    });
    if (res.error) throw new Error(`sqlite3 unavailable: ${res.error.message}`);
    const out = (res.stdout ?? "").trim();
    if (pragma === "integrity_check" && out !== "ok") {
      throw new Error(`integrity_check failed for ${path}: ${out || res.stderr}`);
    }
    if (pragma === "foreign_key_check" && out !== "") {
      throw new Error(`foreign_key_check failed for ${path}: ${out}`);
    }
    if (res.status !== 0) throw new Error(`sqlite3 ${pragma} exited ${res.status}: ${res.stderr}`);
  }
}

function fsyncFile(path) {
  const fd = openSync(path, "r");
  try { fsyncSync(fd); } finally { closeSync(fd); }
}
function fsyncDir(path) {
  const fd = openSync(path, "r");
  try { fsyncSync(fd); } finally { closeSync(fd); }
}

export function restore({ backup, dataDir, expectedSha256 = null, verifyOnly = false }) {
  if (!backup || !existsSync(backup)) throw new Error(`backup not found: ${backup}`);
  if (!dataDir || !existsSync(dataDir) || !statSync(dataDir).isDirectory()) {
    throw new Error(`data dir not found: ${dataDir}`);
  }
  const hash = sha256File(backup);
  if (expectedSha256 && hash !== expectedSha256) {
    throw new Error(`backup sha256 ${hash} does not match journal-recorded ${expectedSha256}; refusing`);
  }
  sqliteCheck(backup);
  const report = { backup, sha256: hash, size: statSync(backup).size, verifiedStandalone: true };
  if (verifyOnly) return { ...report, installed: false };

  const target = join(dataDir, "molecule.db");
  const temp = join(dataDir, `.molecule.db.restore-${process.pid}.tmp`);
  try {
    copyFileSync(backup, temp);
    chmodSync(temp, 0o600);
    fsyncFile(temp);
    if (sha256File(temp) !== hash) throw new Error("temp copy hash mismatch; live DB untouched");
    sqliteCheck(temp);
    renameSync(temp, target); // atomic, same filesystem
  } catch (err) {
    rmSync(temp, { force: true });
    throw err;
  }
  // No stale WAL/SHM is ever carried into a restored database.
  for (const suffix of ["-wal", "-shm"]) rmSync(`${target}${suffix}`, { force: true });
  chmodSync(target, 0o600);
  fsyncFile(target);
  fsyncDir(dataDir);
  sqliteCheck(target); // verify in place
  return { ...report, installed: true, target, verifiedInPlace: true };
}

if (import.meta.url === `file://${process.argv[1]}`) {
  try {
    const args = parseArgs(process.argv.slice(2));
    const result = restore({
      backup: args.backup,
      dataDir: args["data-dir"],
      expectedSha256: args["expected-sha256"] ?? null,
      verifyOnly: Boolean(args.verifyOnly),
    });
    console.log(JSON.stringify(result));
  } catch (err) {
    console.error(JSON.stringify({ error: err.message }));
    process.exit(1);
  }
}
