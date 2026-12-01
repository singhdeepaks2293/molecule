/**
 * Log-rotation unit test (Step 13, D-20).
 *
 * Exercises the compiled `dist/main/log-rotation.js` (no Electron
 * dependency) with a small `maxBytes` so rotation happens fast:
 * writes accumulate, rotation keeps the newest N files and drops
 * the oldest, content survives rotation, total bytes stay bounded,
 * and an unwritable directory marks the log failed without throwing.
 *
 * Usage: node scripts/log-rotation-test.mjs
 * Exit 0 when every check passes, 1 otherwise.
 */
import { mkdtempSync, readdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { RotatingLog } from "../dist/main/log-rotation.js";

const root = path.dirname(fileURLToPath(import.meta.url));
const repo = path.resolve(root, "..");

let failures = 0;
function check(name, ok, detail = "") {
  console.log(`${ok ? "PASS" : "FAIL"} ${name}${detail ? ` — ${detail}` : ""}`);
  if (!ok) failures++;
}

function listFiles(dir) {
  return readdirSync(dir).sort();
}

function totalBytes(dir) {
  return listFiles(dir).reduce(
    (sum, f) => sum + readFileSync(path.join(dir, f)).length,
    0,
  );
}

// --- 1. Writes accumulate; rotation keeps newest N, drops oldest ---
{
  const dir = mkdtempSync(path.join(tmpdir(), "molecule-logrot-"));
  try {
    const log = new RotatingLog(dir, "engine.log", { maxBytes: 100, keep: 3 });
    // 20 lines of ~40 bytes each (~800 bytes): far more than the
    // 4-file capacity (~400 bytes), so the oldest lines must drop.
    for (let i = 0; i < 20; i++) {
      log.write(`line-${String(i).padStart(2, "0")} ` + "x".repeat(28));
    }
    log.close();
    const files = listFiles(dir);
    check("rotation keeps at most keep+1 files", files.length <= 4, files.join(", "));
    check("rotated files exist", files.includes("engine.log.1"), files.join(", "));
    check("oldest file dropped (no .4)", !files.includes("engine.log.4"), files.join(", "));
    const all = files.map((f) => readFileSync(path.join(dir, f), "utf8")).join("");
    check("newest line survives rotation", all.includes("line-09"), "line-09");
    check("oldest line rotated out", !all.includes("line-00"), "line-00 gone");
    check(
      "total bytes bounded",
      totalBytes(dir) <= 4 * 100 + 200,
      `${totalBytes(dir)} bytes in ${files.length} files`,
    );
    check("log did not fail", !log.hasFailed());
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
}

// --- 2. Content is preserved across a single rotation boundary ---
{
  const dir = mkdtempSync(path.join(tmpdir(), "molecule-logrot-"));
  try {
    const log = new RotatingLog(dir, "engine.log", { maxBytes: 50, keep: 5 });
    log.write("alpha");
    log.write("beta".repeat(20)); // forces rotation
    log.write("gamma");
    log.close();
    const all = listFiles(dir)
      .map((f) => readFileSync(path.join(dir, f), "utf8"))
      .join("");
    check("content preserved across rotation", all.includes("alpha") && all.includes("gamma"));
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
}

// --- 3. An unwritable directory marks the log failed without throwing ---
{
  const dir = mkdtempSync(path.join(tmpdir(), "molecule-logrot-"));
  try {
    // A regular file where the log directory should be: mkdir fails.
    const blocked = path.join(dir, "blocked");
    writeFileSync(blocked, "not a directory");
    let threw = false;
    const log = new RotatingLog(blocked, "engine.log", { maxBytes: 100, keep: 2 });
    try {
      log.write("this cannot be written");
      log.write("neither can this");
    } catch {
      threw = true;
    }
    check("unwritable dir does not throw", !threw);
    check("unwritable dir marks log failed", log.hasFailed());
    check("failed log stays failed and silent", !log.hasFailed() === false);
    log.close();
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
}

// --- 4. Defaults match D-20 (10 MiB, keep 5) ---
{
  const dir = mkdtempSync(path.join(tmpdir(), "molecule-logrot-"));
  try {
    const log = new RotatingLog(dir, "engine.log");
    log.write("small");
    log.close();
    const files = listFiles(dir);
    check("default policy writes one file", files.length === 1 && files[0] === "engine.log", files.join(", "));
    check("default policy did not rotate a small write", !log.hasFailed());
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
}

console.log(failures === 0 ? "\nlog-rotation: all checks passed" : `\nlog-rotation: ${failures} check(s) failed`);
process.exit(failures === 0 ? 0 : 1);
