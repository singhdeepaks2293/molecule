#!/usr/bin/env node
// Operator-present adoption tooling for the Docker updater adapter
// (issue #35 Phase 2, plan D10). Node stdlib only. Every Docker /
// Compose / git invocation is an argv array — never a shell string.
//
//   node scripts/adopt/adopt.mjs plan      --project-dir <dir> --commit <sha> [...]
//   node scripts/adopt/adopt.mjs adopt     --project-dir <dir> --commit <sha> [...]
//   node scripts/adopt/adopt.mjs adopt --resume --project-dir <dir> [...]  (Step 4 done, later step failed; keys never regenerated)
//   node scripts/adopt/adopt.mjs compose-diff --project-dir <dir> --sentinel-dir <dir> [--apply]
//   node scripts/adopt/adopt.mjs backup-verify --backup-dir <dir> [--manifest <file>] [--helper-image <image>]
//   node scripts/adopt/adopt.mjs ownership --project-dir <dir> [--apply --acknowledge-unknown]
//   node scripts/adopt/adopt.mjs helper-load [--updater-image molecule-updater:current]
//   node scripts/adopt/adopt.mjs verify    --project-dir <dir> [--record <file>]
//   node scripts/adopt/adopt.mjs bundle-decrypt --bundle <file> [--out <file>]
//   node scripts/adopt/adopt.mjs manual-gate
//   node scripts/adopt/adopt.mjs update-run --project-dir <dir> --web-url <url> [--bootstrap] [--yes]
//
// Adoption must not silently change the running deployment: `plan`
// changes nothing; `adopt` performs the D10 steps in order, asking
// before each mutating step unless --yes, and the only planned
// interruption is the explicit recreate (--recreate). Compose edits
// are printed as a diff; they are written only with --apply.
// Existing adoption evidence (marker/journal/keys/gate/attestation)
// refuses fresh adoption — that is re-adoption/recovery, see
// docs/docker-updater-recovery.md.
//
// Key generation, marker, journal genesis, bundle and the first
// attestation are produced by the sidecar library
// (scripts/updater/lib/*) running inside a one-off updater container
// with the keys/control/journal volumes mounted (internal-init
// below). If that library is absent or its exports differ, adoption
// refuses with a clear error rather than inventing formats.

import { spawnSync } from "node:child_process";
import { createHash, randomUUID } from "node:crypto";
import {
  copyFileSync, existsSync, mkdirSync, mkdtempSync, readdirSync,
  readFileSync, rmSync, statSync, writeFileSync, chmodSync,
} from "node:fs";
import http from "node:http";
import { tmpdir } from "node:os";
import { basename, dirname, join, resolve } from "node:path";
import { createInterface } from "node:readline";
import { fileURLToPath, pathToFileURL } from "node:url";
import {
  APP_IMAGE_REPO, APP_SERVICE, BACKUP_SCRATCH_FILES, CANONICAL_REMOTE,
  GID_RPC, UID_ENGINE, UID_WEB, VOLUMES, adoptionTags, assessResumeEvidence,
  backupEngineHelpArgs, backupScratchChownArgs, backupScratchEngineArgs,
  backupScratchSqliteArgs, canonicalPathCheck, classifyEvidence,
  commit12, composeFileList, dbEvidenceOwnershipHint, decryptBundle, dekFormatCheck,
  detectExistingAdoption, dockerSocketGidFromStat, isCommit, ownershipApplyArgs,
  ownershipEnumerateArgs, ownershipPlan, parseDbSchemaVersionOutput,
  peerCredAssessment,
  privilegeAssessment, renderedConfigMirror, scrubComposeEnv, seedRepoScript,
  sentinelAssessment, sessionFromLogin, sha256Hex, sidecarExecArgs,
  bootstrapComposeEnv, bootstrapUpArgs,
  decideUpdateRun, gatedRecoveryDecision, isBootstrapWitnessFailure, isGatedLoginError,
  loginWithRestartPoll,
  operationFromStatus, transformCompose, unwrapRpc,
  unifiedDiff, verifyInventory, writeEnvPreservingOwnership,
} from "./lib.mjs";

const HERE = dirname(fileURLToPath(import.meta.url));

// ---------------------------------------------------------------------------
// Small utilities
// ---------------------------------------------------------------------------

function parseOpts(argv) {
  const opts = { _: [] };
  for (let i = 0; i < argv.length; i++) {
    const a = argv[i];
    if (a.startsWith("--")) {
      const key = a.slice(2);
      if (i + 1 < argv.length && !argv[i + 1].startsWith("--")) opts[key] = argv[++i];
      else opts[key] = true;
    } else opts._.push(a);
  }
  return opts;
}

function run(argv, { cwd = null, env = null, timeoutMs = 600_000, input = null } = {}) {
  const res = spawnSync(argv[0], argv.slice(1), {
    cwd: cwd ?? undefined,
    env: env ?? process.env, // given env REPLACES (controlled), never merges shell leakage in
    encoding: "utf8",
    timeout: timeoutMs,
    input: input ?? undefined,
    maxBuffer: 64 * 1024 * 1024,
  });
  return { status: res.status, stdout: res.stdout ?? "", stderr: res.stderr ?? "", error: res.error ?? null };
}

function runChecked(argv, opts) {
  const res = run(argv, opts);
  if (res.error) throw new Error(`${argv[0]} unavailable: ${res.error.message}`);
  if (res.status !== 0) {
    throw new Error(`command failed (${res.status}): ${argv.join(" ")}\n${res.stderr.trim() || res.stdout.trim()}`);
  }
  return res.stdout;
}

/** Streamed variant: build/compose output live to the operator terminal. */
function runStreamed(argv, { cwd = null, env = null, timeoutMs = 600_000 } = {}) {
  console.log(`$ ${argv.join(" ")}`);
  const res = spawnSync(argv[0], argv.slice(1), {
    cwd: cwd ?? undefined, env: env ?? process.env,
    stdio: "inherit", timeout: timeoutMs,
  });
  if (res.error) throw new Error(`${argv[0]} unavailable: ${res.error.message}`);
  if (res.status !== 0) throw new Error(`command failed (${res.status}): ${argv.join(" ")}`);
}

function dockerAvailable() {
  const res = run(["docker", "version", "--format", "{{.Server.Version}}"], { timeoutMs: 30_000 });
  return res.status === 0 ? res.stdout.trim() : null;
}

function requireDocker() {
  const v = dockerAvailable();
  if (!v) throw new Error("Docker daemon unavailable (no socket / not running): adapter unavailable, adoption cannot proceed. Manual path remains: git pull + docker compose up --build.");
  return v;
}

async function confirm(opts, question) {
  if (opts.yes) { console.log(`[confirmed --yes] ${question}`); return true; }
  const rl = createInterface({ input: process.stdin, output: process.stdout });
  const answer = await new Promise((res) => rl.question(`${question} [y/N] `, res));
  rl.close();
  return /^y(es)?$/i.test(answer.trim());
}

function printJson(obj) { console.log(JSON.stringify(obj, null, 2)); }

function composeProjectName(opts, projectDir) {
  if (opts.project) return opts.project;
  // Compose default: sanitized basename of the project directory.
  return basename(resolve(projectDir)).toLowerCase().replace(/[^a-z0-9_-]/g, "");
}

/** Resolve a logical volume name to the actual (project-prefixed) name. */
function resolveVolume(logical, project) {
  const out = run(["docker", "volume", "ls", "--format", "{{.Name}}",
    "--filter", `label=com.docker.compose.volume=${logical}`]);
  const names = out.stdout.split("\n").map((s) => s.trim()).filter(Boolean);
  if (names.length === 1) return names[0];
  const prefixed = `${project}_${logical}`;
  if (names.includes(prefixed)) return prefixed;
  if (names.length > 1) throw new Error(`multiple volumes for ${logical}: ${names.join(", ")}; pass --project`);
  return prefixed; // may not exist yet; caller checks existence
}

function volumeExists(name) {
  return run(["docker", "volume", "inspect", name]).status === 0;
}

/** List a volume's top-level entries via a throwaway updater one-off. */
function volumeEntries(volume, updaterImage) {
  if (!volumeExists(volume)) return null;
  const out = run(["docker", "run", "--rm", "--network", "none", "--read-only",
    "--cap-drop", "ALL", "--security-opt", "no-new-privileges",
    "-v", `${volume}:/vol:ro`, "--entrypoint", "ls", updaterImage, "-A", "/vol"]);
  if (out.status !== 0) return null;
  return out.stdout.split("\n").map((s) => s.trim()).filter(Boolean);
}

function inspectJson(argv) {
  const out = run(argv);
  if (out.status !== 0) return null;
  try { return JSON.parse(out.stdout)[0] ?? null; } catch { return null; }
}

// ---------------------------------------------------------------------------
// Evidence gathering (D10 step 1)
// ---------------------------------------------------------------------------

function appContainerId(opts, projectDir) {
  if (opts.container) return opts.container;
  const out = run(composeArgv(opts, projectDir, ["ps", "-q", APP_SERVICE]),
    { cwd: projectDir, env: hostComposeEnv() });
  const id = out.stdout.trim().split("\n")[0];
  return id || null;
}

function commitOnCanonicalMain(commit, opts) {
  if (opts["skip-canonical-check"]) return null;
  const remote = opts["test-remote"] ?? CANONICAL_REMOTE;
  if (opts["test-remote"]) console.error(`WARNING: using test remote ${remote}; never in production adoption`);
  const tmp = mkdtempSync(join(tmpdir(), "molecule-adopt-clone-"));
  try {
    runChecked(["git", "clone", "--quiet", "--filter=blob:none", "--no-checkout", remote, tmp],
      { timeoutMs: 300_000 });
    const isAncestor = run(["git", "-C", tmp, "merge-base", "--is-ancestor", commit, "origin/main"]);
    if (isAncestor.status === 0) return true;
    if (isAncestor.status === 1) return false;
    // Commit object may not be fetched with blob filter on some servers.
    const cat = run(["git", "-C", tmp, "cat-file", "-e", `${commit}^{commit}`]);
    if (cat.status !== 0) return false;
    return null;
  } finally {
    run(["rm", "-rf", tmp]);
  }
}

function gatherEvidence(opts, projectDir) {
  const containerId = appContainerId(opts, projectDir);
  const container = containerId ? inspectJson(["docker", "inspect", containerId]) : null;
  const imageId = container?.Image ?? opts["image-id"] ?? null;
  const image = imageId ? inspectJson(["docker", "image", "inspect", imageId]) : null;
  const labelRevision = image?.Config?.Labels?.["org.opencontainers.image.revision"] || null;
  let independentRevision = opts["independent-commit"] ?? null;
  if (!independentRevision && existsSync(join(projectDir, ".git"))) {
    const head = run(["git", "-C", projectDir, "rev-parse", "HEAD"]);
    if (head.status === 0 && isCommit(head.stdout.trim())) independentRevision = head.stdout.trim();
  }
  const declaredCommit = opts.commit ?? labelRevision ?? independentRevision;
  const onMain = declaredCommit && isCommit(declaredCommit)
    ? commitOnCanonicalMain(declaredCommit, opts) : null;
  const classification = classifyEvidence({
    labelRevision, independentRevision, declaredCommit,
    commitOnCanonicalMain: onMain, imageId,
    freshBuildFromDeclared: Boolean(opts["fresh-build"]),
    tier3Attested: Boolean(opts["attest-unverified-baseline"]),
  });
  return {
    containerId, imageId, labelRevision, independentRevision, declaredCommit,
    commitOnCanonicalMain: onMain, ...classification,
  };
}

function existingAdoptionEvidence(opts, projectDir, updaterImage) {
  const project = composeProjectName(opts, projectDir);
  const control = volumeEntries(resolveVolume(VOLUMES.control, project), updaterImage) ?? [];
  const journal = volumeEntries(resolveVolume(VOLUMES.journal, project), updaterImage) ?? [];
  const keys = volumeEntries(resolveVolume(VOLUMES.keys, project), updaterImage) ?? [];
  return detectExistingAdoption({
    marker: control.includes("adoption-marker.json"),
    attestation: control.includes("startup-attestation.json"),
    gate: control.includes("update-gate.json"),
    journal: journal.length > 0,
    keys: keys.length > 0,
  });
}

function sentinelCheck(opts) {
  const dir = opts["sentinel-dir"];
  if (!dir) return { ok: false, problems: ["--sentinel-dir is required (empty dir on the daemon filesystem, operator-created)"], diskPreflightAvailable: false };
  const canon = canonicalPathCheck(resolve(dir));
  let entryCount = null, device = null;
  if (existsSync(dir) && statSync(dir).isDirectory()) {
    entryCount = readdirSync(dir).length;
    device = statSync(dir).dev;
  }
  let daemonDevice = null;
  const info = run(["docker", "info", "--format", "{{.DockerRootDir}}"]);
  if (info.status === 0 && info.stdout.trim() && existsSync(info.stdout.trim())) {
    try { daemonDevice = statSync(info.stdout.trim()).dev; } catch { /* not visible: recorded unavailable */ }
  }
  const assessment = sentinelAssessment({
    exists: existsSync(dir),
    isDirectory: existsSync(dir) && statSync(dir).isDirectory(),
    entryCount: entryCount ?? 0, device, daemonDevice,
  });
  return { ...assessment, path: resolve(dir), canonicalProblems: canon.problems, ok: assessment.ok && canon.ok };
}

// ---------------------------------------------------------------------------
// Subcommands: plan / compose-diff
// ---------------------------------------------------------------------------

async function cmdPlan(opts) {
  const projectDir = resolve(opts["project-dir"] ?? ".");
  const updaterImage = opts["updater-image"] ?? "molecule-updater:current";
  const dockerVersion = requireDocker();
  const evidence = gatherEvidence(opts, projectDir);
  const existing = existingAdoptionEvidence(opts, projectDir, updaterImage);
  const sentinel = sentinelCheck(opts);
  const projectPath = canonicalPathCheck(projectDir);
  printJson({
    dockerVersion, projectDir, project: composeProjectName(opts, projectDir),
    evidence, existingAdoption: existing, sentinel,
    projectPathMirroring: projectPath,
    tagsThatWouldBeCreated: evidence.anchorCommit ? adoptionTags(evidence.anchorCommit) : [],
    note: "plan changes nothing. Adoption refuses if tier is null or existing adoption evidence is present.",
  });
  if (!evidence.tier || existing.refuseFresh) process.exitCode = 2;
}

function composeFilePath(opts, projectDir) {
  return opts["compose-file"] ?? join(projectDir, "docker-compose.web.yml");
}

/**
 * Exact -f list for EVERY compose invocation in this tool: base file
 * plus operator docker-compose.override.yml when present (explicit
 * -f disables Compose's automatic override loading; omitting it
 * silently dropped the operator's port publish from renders,
 * recreate and verify).
 */
function composeFiles(opts, projectDir) {
  return composeFileList(projectDir, {
    composeFile: opts["compose-file"] ?? null,
    exists: existsSync,
  });
}

function composeArgv(opts, projectDir, args, { profile = false } = {}) {
  const argv = ["docker", "compose"];
  for (const f of composeFiles(opts, projectDir)) argv.push("-f", f);
  if (profile) argv.push("--profile", "updater");
  return [...argv, ...args];
}

/** Host compose runs with shell leakage scrubbed (see lib COMPOSE_ENV_SCRUB). */
function hostComposeEnv() {
  return scrubComposeEnv(process.env);
}

async function cmdComposeDiff(opts) {
  const projectDir = resolve(opts["project-dir"] ?? ".");
  const sentinelDir = opts["sentinel-dir"] ? resolve(opts["sentinel-dir"]) : null;
  if (!sentinelDir) throw new Error("--sentinel-dir is required to render the updater service");
  const file = composeFilePath(opts, projectDir);
  const original = readFileSync(file, "utf8");
  const result = transformCompose(original, { projectDir, sentinelDir });
  console.log(unifiedDiff(original, result.text, basename(file)));
  console.log("\nChanges:");
  for (const c of result.changes) console.log(`  - ${c}`);
  for (const w of result.warnings) console.log(`  WARNING: ${w}`);
  console.log("\nOperator port overrides belong in docker-compose.override.yml (operator-owned; the adapter never edits it).");
  if (result.alreadyApplied) { console.log("Already adopted shape; nothing to apply."); return result; }
  if (opts.apply) {
    if (!(await confirm(opts, `Write these edits to ${file}? (backup kept alongside)`))) {
      console.log("Not applied."); return result;
    }
    const backup = `${file}.pre-adoption-${new Date().toISOString().replace(/[:.]/g, "-")}`;
    copyFileSync(file, backup);
    writeFileSync(file, result.text);
    console.log(`Applied. Backup: ${backup}`);
  } else {
    console.log("\nNot applied. Re-run with --apply, or apply the diff by hand.");
  }
  return result;
}

// ---------------------------------------------------------------------------
// Helper image load (D1: bundled tar, pinned by exact ID)
// ---------------------------------------------------------------------------

/** POST /images/load over the Docker socket; returns loaded image ID. */
function loadImageTarOverSocket(tarBuffer, socketPath = "/var/run/docker.sock") {
  return new Promise((resolvePromise, reject) => {
    const req = http.request({
      socketPath, path: "/images/load?quiet=0", method: "POST",
      headers: { "Content-Type": "application/x-tar", "Content-Length": tarBuffer.length },
    }, (res) => {
      let body = "";
      res.on("data", (d) => { body += d; });
      res.on("end", () => {
        if (res.statusCode >= 400) return reject(new Error(`docker /images/load ${res.statusCode}: ${body}`));
        resolvePromise(body);
      });
    });
    req.on("error", reject);
    req.end(tarBuffer);
  });
}

async function loadHelper(opts) {
  const updaterImage = opts["updater-image"] ?? "molecule-updater:current";
  // Extract the bundled tar + metadata from the sidecar image without
  // running sidecar code: create (not start) a container and cp out.
  const created = runChecked(["docker", "create", updaterImage]).trim();
  const tmp = mkdtempSync(join(tmpdir(), "molecule-helper-"));
  try {
    runChecked(["docker", "cp", `${created}:/opt/helper.tar`, join(tmp, "helper.tar")]);
    runChecked(["docker", "cp", `${created}:/opt/helper.json`, join(tmp, "helper.json")]);
  } finally {
    run(["docker", "rm", "-f", created]);
  }
  const meta = JSON.parse(readFileSync(join(tmp, "helper.json"), "utf8"));
  const tar = readFileSync(join(tmp, "helper.tar"));
  let loadOutput;
  try {
    loadOutput = await loadImageTarOverSocket(tar, opts["docker-socket"] ?? "/var/run/docker.sock");
  } catch (err) {
    // Fallback: docker CLI load (same daemon, argv only).
    console.error(`socket load failed (${err.message}); falling back to docker load`);
    loadOutput = runChecked(["docker", "load", "-i", join(tmp, "helper.tar")]);
  }
  const inspected = inspectJson(["docker", "image", "inspect", meta.repoTag]);
  const loadedId = inspected?.Id ?? null;
  if (!loadedId) throw new Error(`helper image ${meta.repoTag} not present after load: ${loadOutput}`);
  if (meta.imageId && loadedId !== meta.imageId) {
    throw new Error(`helper image ID mismatch: bundled metadata ${meta.imageId}, loaded ${loadedId}; refusing to pin`);
  }
  return { helperImageId: loadedId, repoTag: meta.repoTag, loadOutput: loadOutput.trim() };
}

async function cmdHelperLoad(opts) {
  requireDocker();
  printJson(await loadHelper(opts));
}

// ---------------------------------------------------------------------------
// Backup verification (D10 step 6: two separate claims)
// ---------------------------------------------------------------------------

function inventoryDir(dir) {
  const entries = [];
  const walk = (cur, rel) => {
    for (const name of readdirSync(cur).sort()) {
      const full = join(cur, name);
      const relPath = rel ? `${rel}/${name}` : name;
      const st = statSync(full);
      if (st.isDirectory()) walk(full, relPath);
      else entries.push({
        path: relPath, size: st.size,
        sha256: createHash("sha256").update(readFileSync(full)).digest("hex"),
      });
    }
  };
  walk(dir, "");
  return entries;
}

function sqliteStandaloneCheck(dbPath) {
  const results = {};
  for (const pragma of ["integrity_check", "foreign_key_check"]) {
    const res = run(["sqlite3", "-readonly", "-batch", "-noheader", dbPath, `PRAGMA ${pragma};`]);
    if (res.error) return { available: false, source: "host-sqlite3", note: `sqlite3 CLI unavailable on host (${res.error.message}); pass --helper-image <helper> to verify inside the helper image instead` };
    results[pragma] = res.stdout.trim();
  }
  return {
    available: true, source: "host-sqlite3",
    integrityOk: results.integrity_check === "ok",
    foreignKeyOk: results.foreign_key_check === "",
    detail: results,
  };
}

/**
 * Helper-image backup verification on a scratch copy. The backup dir
 * is operator-owned 0700/0600: neither the helper engine UID nor
 * cap-dropped root can traverse a bind mount of it (the live Step 6
 * failure), and the host may have no sqlite3 at all. So: copy
 * db+wal+shm+dek to a host scratch dir (0700), chown the copy to the
 * engine UID via explicit-path root one-offs (CAP_CHOWN only; a
 * recursive chown cannot read the 0700 scratch dir), then run sqlite3
 * pragmas and the engine checks as the engine UID on the disposable
 * copy. The backup is never mounted or modified. Claims stay
 * separate: inventory (host), database integrity (helper sqlite3 on
 * the copy, WAL included), dek format (host), dek correspondence
 * (only if the engine exposes --verify-dek; otherwise recorded gap).
 */
function helperScratchBackupCheck(backupDir, helperImage) {
  const tmp = mkdtempSync(join(tmpdir(), "molecule-backup-scratch-"));
  chmodSync(tmp, 0o700);
  const copied = [];
  try {
    for (const name of BACKUP_SCRATCH_FILES) {
      const src = join(backupDir, name);
      if (!existsSync(src)) continue;
      copyFileSync(src, join(tmp, name));
      chmodSync(join(tmp, name), 0o600);
      copied.push(name);
    }
    // Explicit-path chown sequence (dir to root, known files, dir to
    // engine): `chown -R` cannot read the 0700 operator-owned
    // scratch dir as cap-dropped root. Stop at the first failure.
    let chown = { status: 0, stdout: "", stderr: "" };
    for (const args of backupScratchChownArgs(tmp, helperImage, UID_ENGINE, UID_ENGINE, copied)) {
      chown = run(args);
      if (chown.status !== 0) break;
    }
    if (chown.status !== 0) {
      const detail = (chown.stderr || chown.stdout).trim().slice(0, 300);
      return {
        dbCheck: { available: false, source: "helper-sqlite3-scratch-copy", note: `could not chown scratch copy to engine UID: ${detail}` },
        scratch: { attempted: true, copied, error: detail, dekCorrespondenceProven: false },
      };
    }
    const results = {};
    for (const pragma of ["integrity_check", "foreign_key_check"]) {
      const res = run(backupScratchSqliteArgs(tmp, helperImage, pragma));
      if (res.status !== 0) {
        const detail = (res.stderr || res.stdout).trim().slice(0, 300);
        return {
          dbCheck: { available: false, source: "helper-sqlite3-scratch-copy", note: `helper sqlite3 ${pragma} failed: ${detail}` },
          scratch: { attempted: true, copied, error: detail, dekCorrespondenceProven: false },
        };
      }
      results[pragma] = res.stdout.trim();
    }
    const dbCheck = {
      available: true, source: "helper-sqlite3-scratch-copy",
      integrityOk: results.integrity_check === "ok",
      foreignKeyOk: results.foreign_key_check === "",
      detail: results,
      note: "integrity/foreign-key pragmas ran via helper-image sqlite3 on a scratch copy (db+wal+shm); backup untouched, host sqlite3 not required",
    };
    const help = run(backupEngineHelpArgs(helperImage));
    const hasVerifyDek = /--verify-dek/.test(help.stdout + help.stderr);
    const verifyDb = run(backupScratchEngineArgs(tmp, helperImage, "verify-db"));
    const scratch = {
      attempted: true, copied,
      engineVerifyDbOk: verifyDb.status === 0,
      engineVerifyDbOutput: (verifyDb.stdout + verifyDb.stderr).trim().slice(0, 500),
      dekCorrespondenceProven: false,
      note: hasVerifyDek
        ? "engine exposes --verify-dek; run it against the scratch copy to prove correspondence"
        : "engine has no --verify-dek/key-load CLI: dek correspondence is format-checked only, NOT cryptographically proven (recorded gap)",
    };
    if (hasVerifyDek) {
      const verifyDek = run(backupScratchEngineArgs(tmp, helperImage, "verify-dek"));
      scratch.dekCorrespondenceProven = verifyDek.status === 0;
      scratch.note = verifyDek.status === 0
        ? "engine key-load against scratch copy succeeded: dek corresponds to backed-up database"
        : `engine key-load failed: ${(verifyDek.stdout + verifyDek.stderr).trim().slice(0, 300)}`;
    }
    return { dbCheck, scratch };
  } finally {
    // Chown the copy back to the operator so host cleanup can remove
    // it; if that fails, still try (parent dir is operator-owned).
    // Same explicit sequence, best-effort: pass every name the
    // sqlite/engine runs may have created on the copy (wal/shm even
    // if not copied, plus a rollback journal) — missing operands
    // make that one chown exit non-zero but the rest still apply,
    // and the final dir hand-over runs regardless.
    if (typeof process.getuid === "function") {
      const cleanupNames = [...BACKUP_SCRATCH_FILES, "molecule.db-journal"];
      for (const args of backupScratchChownArgs(tmp, helperImage, process.getuid(), process.getgid(), cleanupNames)) {
        run(args);
      }
    }
    rmSync(tmp, { recursive: true, force: true });
  }
}

async function cmdBackupVerify(opts) {
  const backupDir = resolve(opts["backup-dir"] ?? "");
  if (!opts["backup-dir"] || !existsSync(backupDir)) throw new Error("--backup-dir <dir> with the full data-volume backup is required");
  const actual = inventoryDir(backupDir);
  let manifest = actual;
  if (opts.manifest) manifest = JSON.parse(readFileSync(opts.manifest, "utf8"));
  const inventory = verifyInventory(actual, manifest);
  const dbPath = join(backupDir, "molecule.db");
  let dek = { ok: false, note: "dek.key missing" };
  const dekPath = join(backupDir, "dek.key");
  if (existsSync(dekPath)) dek = dekFormatCheck(readFileSync(dekPath, "utf8"));

  // With a helper image, database integrity + engine checks run in
  // the helper on a scratch copy (see helperScratchBackupCheck) —
  // the host needs no sqlite3 and the operator-owned backup dir is
  // never bind-mounted. Without one, fall back to host sqlite3 and
  // report unavailable honestly if it is missing.
  let dbCheck = { available: false, note: "molecule.db missing" };
  let scratch = { attempted: false };
  if (existsSync(dbPath) && opts["helper-image"]) {
    ({ dbCheck, scratch } = helperScratchBackupCheck(backupDir, opts["helper-image"]));
  } else if (existsSync(dbPath)) {
    dbCheck = sqliteStandaloneCheck(dbPath);
  }

  const report = {
    backupDir, inventory, databaseVerification: dbCheck, dekFormat: dek, scratch,
    claim: "inventory + database integrity + dek presence/format are separate claims; --verify-db alone never verifies the whole volume (plan D10 step 6)",
  };
  printJson(report);
  const ok = inventory.ok && dbCheck.integrityOk && dbCheck.foreignKeyOk && dek.ok;
  if (!ok) process.exitCode = 2;
  return report;
}

// ---------------------------------------------------------------------------
// Ownership migration (D2 correction 2, D10)
// ---------------------------------------------------------------------------

async function cmdOwnership(opts) {
  requireDocker();
  const projectDir = resolve(opts["project-dir"] ?? ".");
  const project = composeProjectName(opts, projectDir);
  const dataVolume = resolveVolume(VOLUMES.data, project);
  const helperImage = opts["helper-image"] ?? "molecule-helper:bundled";
  // Root one-off, read-only: a legacy root-owned 0700 volume root is
  // not traversable by the helper's engine UID, so enumeration as
  // that UID cannot even list what it would migrate.
  const listing = runChecked(ownershipEnumerateArgs(dataVolume, helperImage));
  const entries = listing.split("\n").filter(Boolean).map((line) => {
    const [type, ...rest] = line.split(" ");
    return { type: type === "d" ? "dir" : "file", path: rest.join(" ").replace(/^\/data\//, "") };
  });
  const plan = ownershipPlan(entries);
  printJson({ dataVolume, entries, plan });
  if (!opts.apply) {
    console.log("Report only. The app entrypoint chowns known paths at recreate; --apply here chowns known files only, via a root one-off, after operator review.");
    return plan;
  }
  if (plan.refuseApply && !opts["acknowledge-unknown"]) {
    throw new Error(`unknown files present (${plan.reportUnknown.join(", ")}): review them, then re-run with --acknowledge-unknown. Unknown files are never chowned.`);
  }
  if (!(await confirm(opts, `Chown data dir (0700) and known Molecule files (0600) in ${dataVolume} to ${UID_ENGINE}? Unknown files untouched.`))) return plan;
  for (const item of plan.chown) {
    runChecked(ownershipApplyArgs(dataVolume, helperImage, item, "chown"));
    runChecked(ownershipApplyArgs(dataVolume, helperImage, item, "chmod"));
  }
  console.log("Known files chowned. Unknown files reported above were not touched.");
  return plan;
}

// ---------------------------------------------------------------------------
// Internal init: runs INSIDE a one-off updater container (keys/control/
// journal volumes mounted). Imports the sidecar library defensively.
// ---------------------------------------------------------------------------

async function loadSidecarLib() {
  const candidates = [
    process.env.MOLECULE_UPDATER_LIB,
    join(HERE, "..", "updater", "lib"),
    "/opt/updater/lib",
  ].filter(Boolean);
  for (const dir of candidates) {
    if (existsSync(join(dir, "adoption.mjs"))) {
      const adoption = await import(pathToFileURL(join(dir, "adoption.mjs")).href);
      const journal = await import(pathToFileURL(join(dir, "journal.mjs")).href);
      const attestation = await import(pathToFileURL(join(dir, "attestation.mjs")).href);
      const config = await import(pathToFileURL(join(dir, "config.mjs")).href);
      const keybundle = await import(pathToFileURL(join(dir, "keybundle.mjs")).href);
      for (const [name, fn] of [
        ["adoption.createAdoption", adoption.createAdoption],
        ["journal.Journal", journal.Journal],
        ["attestation.GateManager", attestation.GateManager],
        ["config.loadConfig", config.loadConfig],
        ["keybundle.KeyMaterial", keybundle.KeyMaterial],
      ]) {
        if (typeof fn !== "function") throw new Error(`sidecar library at ${dir} lacks ${name}; adoption refuses rather than inventing formats`);
      }
      return { dir, adoption, journal, attestation, config, keybundle };
    }
  }
  throw new Error(
    "sidecar library scripts/updater/lib/* not found (looked in " +
    candidates.join(", ") + "). Key/marker/attestation generation is " +
    "the sidecar's; adoption cannot complete until it exists.");
}

async function cmdInternalInit(opts) {
  const lib = await loadSidecarLib();
  const cfg = lib.config.loadConfig({
    ...process.env,
    MOLECULE_UPDATER_KEYS_DIR: opts["keys-dir"] ?? "/keys",
    MOLECULE_UPDATER_JOURNAL_DIR: opts["journal-dir"] ?? "/journal",
    MOLECULE_UPDATER_CONTROL_DIR: opts["control-dir"] ?? "/control",
    COMPOSE_PROJECT_NAME: opts.project ?? process.env.COMPOSE_PROJECT_NAME ?? "",
    MOLECULE_PROJECT_DIR: opts["project-dir"] ?? process.env.MOLECULE_PROJECT_DIR ?? "",
  });
  const journalFile = join(cfg.journalDir, "journal.jsonl");
  const journal = new lib.journal.Journal(journalFile).load();
  if (journal.records.length > 0) {
    throw new Error("journal already has records: re-adoption/recovery, never fresh adoption (see docs/docker-updater-recovery.md)");
  }
  for (const [label, path] of [
    ["marker", join(cfg.controlDir, "adoption-marker.json")],
    ["attestation", join(cfg.controlDir, "startup-attestation.json")],
    ["gate", join(cfg.controlDir, "update-gate.json")],
  ]) {
    if (existsSync(path)) throw new Error(`${label} already present in control volume: re-adoption/recovery, refusing fresh adoption`);
  }
  const dbEvidence = JSON.parse(opts["db-evidence"] ?? "null");
  if (!dbEvidence) throw new Error("--db-evidence JSON required for the first attestation (helper-readonly read of the existing database)");

  const deploymentId = opts["deployment-id"] ?? randomUUID();
  const created = lib.adoption.createAdoption({
    cfg, journal, deploymentId,
    deployedImageId: opts["deployed-image-id"],
    deployedCommit: opts["deployed-commit"],
    helperImageId: opts["helper-image-id"],
    composeContext: JSON.parse(opts["compose-context"] ?? "{}"),
    passphrase: opts.passphrase ?? null,
  });

  // First signed startup-consistency attestation: seq 1, gate absent,
  // operation null/none/terminal (plan D10 step 4).
  const gate = new lib.attestation.GateManager({
    journal, keys: created.keys, controlDir: cfg.controlDir,
    identity: {
      deploymentId,
      adoptionRecordHash: created.record.adoptionRecordHash,
      controlVolumeId: created.record.controlVolumeId,
    },
  });
  const att = gate.issue({
    operationId: null, operationState: "none", operationTerminal: true,
    dbOperationEvidence: dbEvidence, gateState: "absent",
  });

  // Re-read and verify our own marker + attestation against the
  // journal chain before declaring adoption complete.
  const marker = lib.adoption.readMarker(cfg.controlDir);
  const reread = gate.readAttestation();
  const chain = new lib.journal.Journal(journalFile).load();
  const verified =
    marker?.adoptionRecordHash === created.record.adoptionRecordHash &&
    marker?.publicKeyFingerprint === created.keys.fingerprint &&
    reread?.attestationSeq === 1 && reread?.gateState === "absent" &&
    chain.records.length >= 3;
  if (!verified) throw new Error("post-adoption self-verification failed (marker/attestation/journal); adoption NOT complete");

  // Bundle + passphrase go to stdout ONCE for the operator to store
  // separately. The host side never writes the passphrase to disk.
  printJson({
    deploymentId,
    record: created.record,
    marker,
    attestationSeq: att.attestationSeq,
    publicKeyFingerprint: created.keys.fingerprint,
    bundleHash: created.bundleHash,
    bundleText: created.bundleText,
    passphrase: created.passphrase,
    journalHead: chain.head(),
    selfVerified: true,
  });
}

/**
 * Internal resume read: runs INSIDE a one-off updater container with
 * keys/control/journal mounted read-only. Verifies the completed
 * Step 4 state (adoption record hash, marker, journal chain,
 * adoption + key-bundle-created records, first attestation, key
 * fingerprint) and prints only non-secret record fields. It never
 * generates keys, a bundle, or a passphrase.
 */
async function cmdInternalResumeRead(opts) {
  const lib = await loadSidecarLib();
  for (const [name, fn] of [
    ["adoption.readAdoption", lib.adoption.readAdoption],
    ["adoption.readMarker", lib.adoption.readMarker],
    ["adoption.adoptionRecordHash", lib.adoption.adoptionRecordHash],
    ["keybundle.KeyMaterial.loadFrom", lib.keybundle.KeyMaterial.loadFrom],
  ]) {
    if (typeof fn !== "function") throw new Error(`sidecar library lacks ${name}; resume refuses rather than guessing`);
  }
  const cfg = lib.config.loadConfig({
    ...process.env,
    MOLECULE_UPDATER_KEYS_DIR: opts["keys-dir"] ?? "/keys",
    MOLECULE_UPDATER_JOURNAL_DIR: opts["journal-dir"] ?? "/journal",
    MOLECULE_UPDATER_CONTROL_DIR: opts["control-dir"] ?? "/control",
    COMPOSE_PROJECT_NAME: opts.project ?? process.env.COMPOSE_PROJECT_NAME ?? "",
    MOLECULE_PROJECT_DIR: opts["project-dir"] ?? process.env.MOLECULE_PROJECT_DIR ?? "",
  });
  const record = lib.adoption.readAdoption(cfg);
  if (!record) throw new Error("no adoption record in journal volume: Step 4 did not complete; this is recovery, not resume");
  if (lib.adoption.adoptionRecordHash(record) !== record.adoptionRecordHash) {
    throw new Error("adoption record hash mismatch; resume refuses");
  }
  const marker = lib.adoption.readMarker(cfg.controlDir);
  if (!marker) throw new Error("no adoption marker in control volume; resume refuses");
  if (marker.adoptionRecordHash !== record.adoptionRecordHash ||
      marker.deploymentId !== record.deploymentId ||
      marker.publicKeyFingerprint !== record.publicKeyFingerprint ||
      marker.controlVolumeId !== record.controlVolumeId) {
    throw new Error("marker does not match adoption record; resume refuses");
  }
  const journal = new lib.journal.Journal(join(cfg.journalDir, "journal.jsonl")).load();
  const adoptionRec = journal.last((r) => r.kind === "adoption");
  if (!adoptionRec || adoptionRec.adoptionRecordHash !== record.adoptionRecordHash ||
      adoptionRec.publicKeyFingerprint !== record.publicKeyFingerprint) {
    throw new Error("journal has no matching adoption record; resume refuses");
  }
  const bundleRec = journal.last((r) => r.kind === "key-bundle-created" &&
    r.publicKeyFingerprint === record.publicKeyFingerprint);
  if (!bundleRec?.bundleHash) throw new Error("journal has no key-bundle-created record for this fingerprint; resume refuses");
  const keys = lib.keybundle.KeyMaterial.loadFrom(cfg.keysDir);
  if (keys.fingerprint !== record.publicKeyFingerprint) {
    throw new Error("signing key fingerprint does not match adoption record; resume refuses");
  }
  const gate = new lib.attestation.GateManager({
    journal, keys, controlDir: cfg.controlDir,
    identity: {
      deploymentId: record.deploymentId,
      adoptionRecordHash: record.adoptionRecordHash,
      controlVolumeId: record.controlVolumeId,
    },
  });
  if (gate.gatePresent()) throw new Error("update gate present: recovery, not adoption resume");
  const att = gate.readAttestation();
  if (!att || !(att.attestationSeq >= 1)) throw new Error("no valid first attestation in control volume; resume refuses");
  printJson({
    record, marker,
    bundleHash: bundleRec.bundleHash,
    publicKeyFingerprint: keys.fingerprint,
    attestationSeq: att.attestationSeq,
    journalHead: journal.head(),
    selfVerified: true,
  });
}

// ---------------------------------------------------------------------------
// Adoption orchestration (D10 steps 1-8)
// ---------------------------------------------------------------------------

/**
 * `adopt --resume`: Step 4 (keys/marker/journal/bundle/first
 * attestation) completed but a later step failed — backup
 * verification, mirror proof, or the operator stopped before the
 * recreate. Resume re-reads and verifies the Step 4 state from the
 * volumes (read-only one-off), re-verifies tags, then runs steps
 * 5-8. It NEVER regenerates keys, a bundle, or a passphrase, and
 * refuses partial evidence or a set gate (that is recovery).
 * Rebuild the updater image first if it predates this tool version:
 * internal-resume-read runs inside it. A changed helper pin (from
 * that rebuild) is logged and recorded, not silently swapped.
 */
async function cmdAdoptResume(opts) {
  const projectDir = resolve(opts["project-dir"] ?? ".");
  const updaterImage = opts["updater-image"] ?? "molecule-updater:current";
  const project = composeProjectName(opts, projectDir);
  requireDocker();
  if (!inspectJson(["docker", "image", "inspect", updaterImage])) {
    throw new Error(`updater image ${updaterImage} not built. Build it first with pinned CLI checksums (see Dockerfile.updater header / runbook), then re-run resume.`);
  }
  const existing = existingAdoptionEvidence(opts, projectDir, updaterImage);
  const assessment = assessResumeEvidence(
    Object.fromEntries(existing.present.map((k) => [k, true])));
  if (!assessment.resumable) {
    throw new Error(
      "adoption resume refused: " +
      (assessment.missing.length ? `missing Step 4 evidence (${assessment.missing.join(", ")}); ` : "") +
      assessment.blockers.join("; ") +
      " Partial adoption state is recovery (docs/docker-updater-recovery.md), never resume and never fresh adoption over it.");
  }
  const projectPath = canonicalPathCheck(projectDir);
  if (!projectPath.ok) throw new Error(`project path cannot be mirrored: ${projectPath.problems.join("; ")}`);
  const sentinel = sentinelCheck(opts);
  printJson({ sentinel });
  if (!sentinel.ok) throw new Error(`sentinel check failed: ${[...sentinel.problems, ...sentinel.canonicalProblems].join("; ")}`);

  const helper = await loadHelper(opts);
  console.log(`Trusted helper loaded and pinned: ${helper.helperImageId}`);
  const readOut = runChecked(["docker", "run", "--rm", "--network", "none", "--read-only",
    "--cap-drop", "ALL", "--security-opt", "no-new-privileges", "--tmpfs", "/tmp",
    "-v", `${resolveVolume(VOLUMES.keys, project)}:/keys:ro`,
    "-v", `${resolveVolume(VOLUMES.control, project)}:/control:ro`,
    "-v", `${resolveVolume(VOLUMES.journal, project)}:/journal:ro`,
    "--entrypoint", "node", updaterImage, "/opt/adopt/adopt.mjs", "internal-resume-read",
    "--project", project, "--project-dir", projectDir,
  ], { timeoutMs: 300_000 });
  const state = JSON.parse(readOut);
  const record = state.record;
  console.log(`Resume: Step 4 state verified (fingerprint ${state.publicKeyFingerprint}, attestationSeq ${state.attestationSeq}, journal seq ${state.journalHead.seq}). Keys/bundle/passphrase are reused as-is; nothing is regenerated or re-shown.`);
  if (opts.commit && opts.commit !== record.deployedCommit) {
    throw new Error(`--commit ${opts.commit} does not match the adoption record's deployed commit ${record.deployedCommit}; resume refuses`);
  }
  if (opts["bundle-out"]) {
    console.log("NOTE: --bundle-out ignored on resume: the original bundle from Step 4 remains the bundle; resume never creates a new one.");
  }
  if (helper.helperImageId !== record.helperImageId) {
    console.log(`NOTE: helper pin changed since Step 4 (adoption: ${record.helperImageId}, now: ${helper.helperImageId}) — expected after rebuilding the updater image. The new pin is written to .env and recorded as helperImageId; the original is kept as adoptionHelperImageId.`);
  }
  // Step 2 re-verify: tags must resolve to the recorded image ID.
  if (!(await confirm(opts, `Verify tags ${adoptionTags(record.deployedCommit).join(", ")} resolve to ${record.deployedImageId} (re-tag if needed)?`))) throw new Error("aborted");
  for (const tag of adoptionTags(record.deployedCommit)) runChecked(["docker", "tag", record.deployedImageId, tag]);
  for (const tag of adoptionTags(record.deployedCommit)) {
    const id = inspectJson(["docker", "image", "inspect", tag])?.Id;
    if (id !== record.deployedImageId) throw new Error(`tag ${tag} resolves to ${id}, not ${record.deployedImageId}`);
  }
  console.log("Step 2 re-verified: tags resolve to the recorded deployed image ID.");

  await finishAdoption(opts, {
    project, projectDir, updaterImage, helper, sentinel,
    evidenceTier: record.composeContext?.evidenceTier ?? null,
    baselineUnverified: record.composeContext?.baselineUnverified ?? false,
    deployedCommit: record.deployedCommit,
    deployedImageId: record.deployedImageId,
    publicKeyFingerprint: state.publicKeyFingerprint,
    bundleHash: state.bundleHash, deploymentId: record.deploymentId,
    adoptionRecordHash: record.adoptionRecordHash,
    adoptionHelperImageId: record.helperImageId,
    adoptionCreatedAt: record.createdAt ?? null,
    resumed: true,
  });
}

async function cmdAdopt(opts) {
  if (opts.resume) return cmdAdoptResume(opts);
  const projectDir = resolve(opts["project-dir"] ?? ".");
  const updaterImage = opts["updater-image"] ?? "molecule-updater:current";
  const project = composeProjectName(opts, projectDir);
  requireDocker();

  // Step 1: deployed truth.
  const evidence = gatherEvidence(opts, projectDir);
  printJson({ step: 1, evidence });
  if (!evidence.tier) throw new Error(`evidence below Tier 3: ${evidence.refusals.join("; ")}`);
  const existing = existingAdoptionEvidence(opts, projectDir, updaterImage);
  if (existing.refuseFresh) throw new Error(existing.message);
  const projectPath = canonicalPathCheck(projectDir);
  if (!projectPath.ok) throw new Error(`project path cannot be mirrored: ${projectPath.problems.join("; ")}`);
  const sentinel = sentinelCheck(opts);
  printJson({ sentinel });
  if (!sentinel.ok) throw new Error(`sentinel check failed: ${[...sentinel.problems, ...sentinel.canonicalProblems].join("; ")}`);
  if (!sentinel.diskPreflightAvailable) {
    console.log(`NOTE: ${sentinel.note}`);
  }

  let deployedImageId = evidence.imageId;
  const anchorCommit = evidence.anchorCommit;

  // Tier 2: fresh build from the declared commit, redeployed in the
  // planned recreate; baseline verified by construction.
  if (evidence.tier === 2) {
    if (!(await confirm(opts, `Build fresh image from declared commit ${anchorCommit} (Tier 2)?`))) throw new Error("aborted");
    const tmp = mkdtempSync(join(tmpdir(), "molecule-adopt-build-"));
    try {
      runChecked(["git", "clone", "--quiet", opts["test-remote"] ?? CANONICAL_REMOTE, tmp], { timeoutMs: 300_000 });
      runChecked(["git", "-C", tmp, "checkout", "--quiet", anchorCommit]);
      runChecked(["docker", "build", "-f", "Dockerfile.web",
        "--build-arg", `MOLECULE_COMMIT=${anchorCommit}`,
        "-t", `${APP_IMAGE_REPO}:${commit12(anchorCommit)}`, tmp],
        { timeoutMs: 1_800_000 });
    } finally { run(["rm", "-rf", tmp]); }
    deployedImageId = inspectJson(["docker", "image", "inspect", `${APP_IMAGE_REPO}:${commit12(anchorCommit)}`])?.Id;
    if (!deployedImageId) throw new Error("Tier 2 build did not produce an image");
  }

  // Step 2: tag current/previous/<commit12> to the exact image ID.
  if (!(await confirm(opts, `Tag ${deployedImageId} as ${adoptionTags(anchorCommit).join(", ")}?`))) throw new Error("aborted");
  for (const tag of adoptionTags(anchorCommit)) runChecked(["docker", "tag", deployedImageId, tag]);
  for (const tag of adoptionTags(anchorCommit)) {
    const id = inspectJson(["docker", "image", "inspect", tag])?.Id;
    if (id !== deployedImageId) throw new Error(`tag ${tag} resolves to ${id}, not ${deployedImageId}`);
  }
  console.log("Step 2 done: tags verified against exact image ID.");

  // Build/load helper (sidecar image must exist; build is operator's
  // explicit step because it needs the pinned CLI checksums).
  if (!inspectJson(["docker", "image", "inspect", updaterImage])) {
    throw new Error(`updater image ${updaterImage} not built. Build it first with pinned CLI checksums (see Dockerfile.updater header / runbook), then re-run adoption.`);
  }
  const helper = await loadHelper(opts);
  console.log(`Trusted helper loaded and pinned: ${helper.helperImageId}`);

  // Step 3: seed the repo volume at the deployed commit.
  const repoVolume = resolveVolume(VOLUMES.repo, project);
  if (!(await confirm(opts, `Seed repo volume ${repoVolume} by cloning canonical repo at ${anchorCommit}?`))) throw new Error("aborted");
  const seed = run(["docker", "run", "--rm", "--cap-drop", "ALL",
    "--security-opt", "no-new-privileges",
    "-v", `${repoVolume}:/repo`, "--entrypoint", "sh", updaterImage, "-c",
    // argv-built script with values passed as positional parameters,
    // never interpolated into the shell string. Resume-idempotent:
    // already seeded at the anchor commit clean is accepted.
    seedRepoScript(),
    "seed", opts["test-remote"] ?? CANONICAL_REMOTE, anchorCommit],
    { timeoutMs: 300_000 });
  if (seed.status !== 0) throw new Error(`repo volume seeding failed: ${seed.stderr.trim() || seed.stdout.trim()}`);
  console.log(`Step 3 done: repo volume at ${seed.stdout.trim()}`);

  // Database evidence for the first attestation (helper-readonly).
  const dataVolume = resolveVolume(VOLUMES.data, project);
  const schemaOut = run(["docker", "run", "--rm", "--network", "none", "--read-only",
    "--cap-drop", "ALL", "--security-opt", "no-new-privileges",
    "-v", `${dataVolume}:/data:ro`, helper.helperImageId,
    "--db-schema-version", "/data/molecule.db"]);
  // Engine prints JSON {"ok":true,"schemaVersion":<int>}, not a bare
  // integer. Fall back to a read-only sqlite3 query via the helper
  // entrypoint (same route as instance_id below) if that fails.
  let schemaVersion = schemaOut.status === 0
    ? parseDbSchemaVersionOutput(schemaOut.stdout) : null;
  let schemaFallback = null;
  if (schemaVersion === null) {
    schemaFallback = run(["docker", "run", "--rm", "--network", "none", "--read-only",
      "--cap-drop", "ALL", "--security-opt", "no-new-privileges",
      "-v", `${dataVolume}:/data:ro`, "--entrypoint", "sqlite3", helper.helperImageId,
      "-readonly", "-batch", "-noheader", "/data/molecule.db",
      "SELECT COALESCE(MAX(version),0) FROM schema_migrations;"]);
    schemaVersion = schemaFallback.status === 0
      ? parseDbSchemaVersionOutput(schemaFallback.stdout) : null;
  }
  if (schemaVersion === null) {
    throw new Error(
      "could not read database schema version " +
      `(engine: status=${schemaOut.status} stdout=${schemaOut.stdout.trim().slice(0, 200)} ` +
      `stderr=${schemaOut.stderr.trim().slice(0, 200)}; ` +
      `sqlite3 fallback: status=${schemaFallback?.status} ` +
      `stdout=${(schemaFallback?.stdout ?? "").trim().slice(0, 200)} ` +
      `stderr=${(schemaFallback?.stderr ?? "").trim().slice(0, 200)}); ` +
      "the first attestation must bind real database evidence, not null." +
      dbEvidenceOwnershipHint(schemaOut.stdout, schemaOut.stderr,
        schemaFallback?.stdout, schemaFallback?.stderr));
  }
  let instanceId = opts["instance-id"] ?? null;
  let instanceQuery = null;
  if (!instanceId) {
    instanceQuery = run(["docker", "run", "--rm", "--network", "none", "--read-only",
      "--cap-drop", "ALL", "--security-opt", "no-new-privileges",
      "-v", `${dataVolume}:/data:ro`, "--entrypoint", "sqlite3", helper.helperImageId,
      "-readonly", "-batch", "-noheader", "/data/molecule.db",
      "SELECT value FROM settings WHERE key='instance_id';"]);
    instanceId = instanceQuery.status === 0 ? instanceQuery.stdout.trim() : null;
  }
  if (!instanceId) {
    throw new Error(
      "could not read instance_id from the existing database; supply --instance-id " +
      "(from the app status) — the first attestation must bind real database evidence." +
      dbEvidenceOwnershipHint(instanceQuery?.stdout, instanceQuery?.stderr));
  }
  const dbEvidence = {
    operationId: null, operationState: "none", operationTerminal: true,
    schemaVersion,
    instanceId, source: "helper-readonly",
    observedAt: new Date().toISOString().replace(/\.\d{3}Z$/, "Z"),
  };

  // Step 4: keys + bundle + marker + first attestation, inside a
  // one-off updater container mounting only keys/control/journal.
  if (!(await confirm(opts, "Generate signing keys, marker, journal genesis, key bundle and first attestation?"))) throw new Error("aborted");
  const composeContext = {
    projectName: project, projectDirectory: projectDir,
    composeFiles: composeFiles(opts, projectDir).map((f) => basename(f)), profiles: ["updater"],
    sentinelDir: sentinel.path, diskPreflightAvailable: sentinel.diskPreflightAvailable,
    evidenceTier: evidence.tier, baselineUnverified: evidence.baselineUnverified,
  };
  const initOut = runChecked(["docker", "run", "--rm", "--network", "none", "--read-only",
    "--cap-drop", "ALL", "--security-opt", "no-new-privileges", "--tmpfs", "/tmp",
    "-v", `${resolveVolume(VOLUMES.keys, project)}:/keys`,
    "-v", `${resolveVolume(VOLUMES.control, project)}:/control`,
    "-v", `${resolveVolume(VOLUMES.journal, project)}:/journal`,
    "--entrypoint", "node", updaterImage, "/opt/adopt/adopt.mjs", "internal-init",
    "--project", project, "--project-dir", projectDir,
    "--deployed-image-id", deployedImageId,
    "--deployed-commit", anchorCommit,
    "--helper-image-id", helper.helperImageId,
    "--compose-context", JSON.stringify(composeContext),
    "--db-evidence", JSON.stringify(dbEvidence),
  ], { timeoutMs: 300_000 });
  const init = JSON.parse(initOut);
  console.log(`Step 4 done. Public-key fingerprint: ${init.publicKeyFingerprint}`);
  console.log("\n=== KEY BUNDLE (store offline, separately from passphrase) ===");
  console.log(init.bundleText.trim());
  console.log("=== BUNDLE PASSPHRASE (shown once; store in password manager / vault, NEVER with the bundle, NEVER in .env/journal/project dir) ===");
  console.log(init.passphrase);
  console.log("================================================================\n");
  if (opts["bundle-out"]) {
    writeFileSync(opts["bundle-out"], init.bundleText, { mode: 0o600 });
    chmodSync(opts["bundle-out"], 0o600);
    console.log(`Bundle also written to ${opts["bundle-out"]} (0600). Passphrase was NOT written anywhere.`);
  }

  await finishAdoption(opts, {
    project, projectDir, updaterImage, helper, sentinel,
    evidenceTier: evidence.tier, baselineUnverified: evidence.baselineUnverified,
    deployedCommit: anchorCommit, deployedImageId,
    publicKeyFingerprint: init.publicKeyFingerprint,
    bundleHash: init.bundleHash, deploymentId: init.deploymentId,
    adoptionRecordHash: init.record.adoptionRecordHash,
    adoptionHelperImageId: helper.helperImageId,
    adoptionCreatedAt: init.record.createdAt ?? null,
    resumed: false,
  });
}

/**
 * D10 steps 5-8, shared by fresh adoption and `adopt --resume`:
 * compose edits, operator .env keys, backup verification, mirror
 * proof, operator record, optional planned recreate + verify.
 * Resume reaches here with the Step 4 record read back from the
 * volumes; keys/bundle/passphrase are never regenerated or re-shown.
 * A Step 6/7 failure here is resumable: fix the cause, re-run
 * `adopt --resume` with the same arguments.
 */
async function finishAdoption(opts, ctx) {
  const { project, projectDir, updaterImage, helper, sentinel } = ctx;
  // Step 5: compose edits (diff printed; written only with --apply).
  console.log("Step 5: compose edits");
  await cmdComposeDiff({ ...opts, "project-dir": projectDir });

  // Operator .env keys adoption owns (helper pin, project dir, socket
  // GID). The sidecar itself writes only its two managed keys.
  const envPath = join(projectDir, ".env");
  // Socket GID from the socket itself, never `getent group docker`
  // (owning group need not be named "docker"; omitting the key left
  // the compose 999 default and the sidecar EACCESed live). Fail
  // closed: an adopted sidecar that cannot open the socket is not
  // adopted. statSync follows symlinks (/var/run -> /run).
  const socketPath = opts["docker-socket"] ?? "/var/run/docker.sock";
  let dockerGid = null;
  try { dockerGid = dockerSocketGidFromStat(statSync(socketPath)); } catch { /* below */ }
  if (dockerGid === null) {
    throw new Error(`could not stat Docker socket ${socketPath} for its owning GID; DOCKER_SOCKET_GID must come from the socket itself, never a guessed default — fix socket access and resume with adopt --resume`);
  }
  const operatorEnv = {
    MOLECULE_HELPER_IMAGE_ID: helper.helperImageId,
    MOLECULE_PROJECT_DIR: projectDir,
    MOLECULE_SENTINEL_DIR: sentinel.path,
    MOLECULE_COMPOSE_FILES: composeFiles(opts, projectDir).join(":"),
    DOCKER_SOCKET_GID: String(dockerGid),
    MOLECULE_OPERATOR_UID: String(process.getuid()),
  };
  console.log("Operator .env keys for adoption:", operatorEnv);
  if (opts["apply-env"]) {
    if (await confirm(opts, `Write operator keys to ${envPath}?`)) {
      let text = existsSync(envPath) ? readFileSync(envPath, "utf8") : "";
      for (const [k, v] of Object.entries(operatorEnv)) {
        const re = new RegExp(`^${k}=.*$`, "m");
        text = re.test(text) ? text.replace(re, `${k}=${v}`) : text + `${k}=${v}\n`;
      }
      writeEnvPreservingOwnership(envPath, text);
      console.log("Operator .env keys written.");
    }
  } else {
    console.log("Not written (re-run with --apply-env or add them by hand).");
  }

  // Step 6: full backup verification (operator took the backup).
  if (opts["backup-dir"]) {
    console.log("Step 6: backup verification");
    await cmdBackupVerify({ ...opts, "helper-image": helper.helperImageId });
    if (process.exitCode === 2) throw new Error("backup verification failed; adoption stops before recreate. Keys/bundle from Step 4 are intact: fix the backup and resume with `adopt --resume` (same arguments) — never re-run fresh adoption, never regenerate keys");
  } else {
    console.log("Step 6 SKIPPED: no --backup-dir. Take a full data-volume backup and verify it (backup-verify) BEFORE the recreate. Adoption does not recreate without it unless --recreate is passed with that risk accepted by the operator.");
  }

  // Step 7: path-mirroring proof — host vs sidecar rendered config.
  console.log("Step 7: path-mirroring proof");
  // Semantic compare: JSON both sides, host shell env scrubbed,
  // sidecar one-off gets no shell env at all; both read the same
  // project .env through the mirrored path. Raw-text hashing broke
  // on Compose version differences (key order, bind defaults).
  const hostRendered = runChecked(
    composeArgv(opts, projectDir, ["config", "--format", "json"], { profile: true }),
    { cwd: projectDir, env: hostComposeEnv() });
  const sidecarCompose = composeArgv(opts, projectDir, ["config", "--format", "json"], { profile: true });
  const sidecarRendered = runChecked(["docker", "run", "--rm", "--read-only",
    "--cap-drop", "ALL", "--security-opt", "no-new-privileges",
    "-v", "/var/run/docker.sock:/var/run/docker.sock",
    "-v", `${projectDir}:${projectDir}`,
    "-w", projectDir, "--entrypoint", "docker", updaterImage,
    ...sidecarCompose.slice(1)]);
  const mirror = renderedConfigMirror(hostRendered, sidecarRendered);
  printJson({ renderedConfigMirror: mirror });
  if (!mirror.match) throw new Error("rendered compose config canonical hash mismatch host vs sidecar: path mirroring NOT proven, adoption fails closed before recreate");

  const record = {
    format: "molecule-adoption-operator-record", version: 1,
    project, projectDir, evidenceTier: ctx.evidenceTier,
    baselineUnverified: ctx.baselineUnverified,
    deployedCommit: ctx.deployedCommit, deployedImageId: ctx.deployedImageId,
    helperImageId: helper.helperImageId,
    adoptionHelperImageId: ctx.adoptionHelperImageId ?? helper.helperImageId,
    publicKeyFingerprint: ctx.publicKeyFingerprint,
    bundleHash: ctx.bundleHash, deploymentId: ctx.deploymentId,
    adoptionRecordHash: ctx.adoptionRecordHash,
    adoptionCreatedAt: ctx.adoptionCreatedAt ?? null,
    resumed: ctx.resumed === true,
    sentinel, renderedConfigHash: mirror.hostHash,
    composeFiles: composeFiles(opts, projectDir),
    createdAt: new Date().toISOString(),
  };
  if (opts["record-out"]) {
    writeFileSync(opts["record-out"], JSON.stringify(record, null, 2) + "\n");
    console.log(`Operator adoption record written to ${opts["record-out"]} (no secrets).`);
  }
  printJson({ adoptionRecord: record });

  // Step 8: one planned recreate + acceptance verification.
  if (opts.recreate) {
    if (!opts["backup-dir"] && !opts["accept-no-backup"]) {
      throw new Error("--recreate requires a verified --backup-dir (or explicit --accept-no-backup)");
    }
    if (!(await confirm(opts, "Recreate app + start sidecar (the one planned interruption)?"))) throw new Error("aborted before recreate");
    runChecked(composeArgv(opts, projectDir, ["up", "-d"], { profile: true }),
      { cwd: projectDir, env: hostComposeEnv(), timeoutMs: 600_000 });
    await cmdVerify({ ...opts, "project-dir": projectDir, record: opts["record-out"] });
  } else {
    console.log(`Step 8 not run: recreate explicitly with --recreate, or run ${composeArgv(opts, projectDir, ["up", "-d"], { profile: true }).join(" ")} yourself, then \`adopt.mjs verify\`.`);
  }
}

// ---------------------------------------------------------------------------
// Post-recreate acceptance verification (D10 step 8 + privilege boundary)
// ---------------------------------------------------------------------------

const PEERCRED_PY = [
  "import socket,struct,sys",
  "s=socket.socket(socket.AF_UNIX,socket.SOCK_STREAM)",
  "s.settimeout(5); s.connect(sys.argv[1])",
  "cred=s.getsockopt(socket.SOL_SOCKET,socket.SO_PEERCRED,struct.calcsize('3i'))",
  "pid,uid,gid=struct.unpack('3i',cred)",
  "print(uid)",
].join(";");

async function cmdVerify(opts) {
  requireDocker();
  const projectDir = resolve(opts["project-dir"] ?? ".");
  const project = composeProjectName(opts, projectDir);
  const updaterImage = opts["updater-image"] ?? "molecule-updater:current";
  const record = opts.record && existsSync(opts.record)
    ? JSON.parse(readFileSync(opts.record, "utf8")) : null;
  const checks = [];
  const add = (name, ok, detail = "") => checks.push({ name, ok, detail });

  const psOut = run(composeArgv(opts, projectDir, ["ps", "-q"], { profile: true }),
    { cwd: projectDir, env: hostComposeEnv() });
  const containerIds = psOut.stdout.split("\n").map((s) => s.trim()).filter(Boolean);
  const containers = containerIds.map((id) => inspectJson(["docker", "inspect", id])).filter(Boolean);
  const app = containers.find((c) => c.Config?.Labels?.["com.docker.compose.service"] === APP_SERVICE);
  const sidecar = containers.find((c) => c.Config?.Labels?.["com.docker.compose.service"] === "molecule-updater");
  add("app container running", app?.State?.Running === true, app?.Id ?? "not found");
  add("sidecar container running", sidecar?.State?.Running === true, sidecar?.Id ?? "not found");

  const mountsOf = (c) => (c?.Mounts ?? []).map((m) => ({ source: m.Source, dest: m.Destination, rw: m.RW }));
  const appMounts = mountsOf(app);
  const sidecarMounts = mountsOf(sidecar);
  add("app has NO docker socket", !appMounts.some((m) => m.dest === "/var/run/docker.sock"));
  for (const dest of ["/keys", "/journal", "/backups", "/build", "/sentinel"]) {
    add(`app has no ${dest} mount`, !appMounts.some((m) => m.dest === dest));
  }
  const controlMount = appMounts.find((m) => m.dest === "/control");
  add("app control mount is read-only", controlMount != null && controlMount.rw === false,
    JSON.stringify(controlMount ?? null));
  add("sidecar has docker socket", sidecarMounts.some((m) => m.dest === "/var/run/docker.sock"));
  // Socket GID: sidecar supplementary groups must include the GID
  // that actually owns the host socket (stat, symlinks followed) —
  // the compose 999 placeholder EACCESed live where the socket gid
  // was 992 with no "docker" group. Adoption writes the stat value
  // to .env DOCKER_SOCKET_GID; verify proves it reached the sidecar.
  let hostSocketGid = null;
  try { hostSocketGid = dockerSocketGidFromStat(statSync(opts["docker-socket"] ?? "/var/run/docker.sock")); } catch { /* check fails below */ }
  const groupAdd = (sidecar?.HostConfig?.GroupAdd ?? []).map(String);
  add("sidecar group_add includes host docker socket GID",
    hostSocketGid !== null && groupAdd.includes(String(hostSocketGid)),
    `socket gid ${hostSocketGid}, group_add ${JSON.stringify(groupAdd)}`);
  // Sentinel: mirrored bind (host path == sidecar path), read-only,
  // at the path adoption recorded / .env names. A fixed /sentinel or
  // /daemon-sentinel target is the old disagreement — fail it.
  const envText = existsSync(join(projectDir, ".env")) ? readFileSync(join(projectDir, ".env"), "utf8") : "";
  const sentinelDir = record?.sentinel?.path
    ?? envText.match(/^MOLECULE_SENTINEL_DIR=(.*)$/m)?.[1]?.trim()
    ?? process.env.MOLECULE_SENTINEL_DIR ?? "/var/lib/molecule-sentinel";
  const sentinelMount = sidecarMounts.find((m) => m.dest === sentinelDir);
  add("sidecar sentinel bind mirrored read-only at MOLECULE_SENTINEL_DIR",
    sentinelMount != null && sentinelMount.source === sentinelDir && sentinelMount.rw === false,
    JSON.stringify(sentinelMount ?? { expected: sentinelDir, mounts: sidecarMounts }));
  add("app has no sentinel mount", !appMounts.some((m) => m.dest === sentinelDir));
  const sidecarPorts = sidecar?.NetworkSettings?.Ports ?? {};
  add("sidecar publishes no ports", Object.values(sidecarPorts).every((v) => !v),
    JSON.stringify(sidecarPorts));
  add("sidecar rootfs read-only + cap_drop ALL",
    sidecar?.HostConfig?.ReadonlyRootfs === true &&
    (sidecar?.HostConfig?.CapDrop ?? []).includes("ALL"));

  // Control volume state + fingerprint.
  const controlEntries = volumeEntries(resolveVolume(VOLUMES.control, project), updaterImage) ?? [];
  add("adoption marker present", controlEntries.includes("adoption-marker.json"), controlEntries.join(","));
  add("startup attestation present", controlEntries.includes("startup-attestation.json"));
  add("gate absent after adoption", !controlEntries.includes("update-gate.json"));
  if (record?.publicKeyFingerprint) {
    const markerOut = run(["docker", "run", "--rm", "--network", "none", "--read-only",
      "-v", `${resolveVolume(VOLUMES.control, project)}:/control:ro`,
      "--entrypoint", "cat", updaterImage, "/control/adoption-marker.json"]);
    let marker = null;
    try { marker = JSON.parse(markerOut.stdout); } catch { /* checked below */ }
    add("marker fingerprint matches adoption record",
      marker?.publicKeyFingerprint === record.publicKeyFingerprint,
      marker?.publicKeyFingerprint ?? "unreadable");
  }
  if (record?.helperImageId) {
    const helper = inspectJson(["docker", "image", "inspect", record.helperImageId]);
    add("trusted helper image ID present and exact", helper?.Id === record.helperImageId);
  }
  if (record?.deployedCommit) {
    const currentId = inspectJson(["docker", "image", "inspect", `${APP_IMAGE_REPO}:current`])?.Id;
    // Post-promotion current legitimately points at the promoted
    // candidate, not the adopted baseline. The invariant is that
    // current resolves to the image actually running (or the adopted
    // image pre-promotion), never a third image.
    const runningId = app?.Image ?? null;
    add("current alias resolves to adopted or running promoted image",
      !!currentId && (currentId === record.deployedImageId || currentId === runningId),
      `current=${currentId ?? ""} adopted=${record.deployedImageId ?? ""} running=${runningId ?? ""}`);
  }

  // Sentinel statvfs from inside the sidecar.
  if (sidecar) {
    const statvfs = run(["docker", "exec", sidecar.Id, "python3", "-c",
      "import os,sys; st=os.statvfs(sys.argv[1]); print(st.f_bavail*st.f_frsize)",
      sentinelDir]);
    add("sentinel statvfs readable in sidecar", statvfs.status === 0 && Number(statvfs.stdout.trim()) >= 0,
      statvfs.stdout.trim() || statvfs.stderr.trim());
  }

  // Live UID/GID mapping verification (correction 3): peer cred,
  // socket gid/mode, web denial, fake-listener rejection.
  let peerUid = null, socketGid = null, socketMode = null;
  if (sidecar) {
    const stat = run(["docker", "exec", sidecar.Id, "python3", "-c",
      "import os,sys; st=os.stat(sys.argv[1]); print(st.st_gid, oct(st.st_mode & 0o777))",
      "/rpc/engine.sock"]);
    if (stat.status === 0) {
      const [gid, mode] = stat.stdout.trim().split(/\s+/);
      socketGid = Number(gid); socketMode = Number.parseInt(mode.replace(/^0o/, ""), 8);
    }
    const peer = run(["docker", "exec", sidecar.Id, "python3", "-c", PEERCRED_PY, "/rpc/engine.sock"]);
    if (peer.status === 0) peerUid = Number(peer.stdout.trim());
  }
  let webCanConnect = null, webCanTraverse = null;
  if (app) {
    const connect = run(["docker", "exec", "--user", String(UID_WEB), app.Id, "python3", "-c",
      "import socket; s=socket.socket(socket.AF_UNIX); s.settimeout(3); s.connect('/rpc/engine.sock'); print('connected')"]);
    webCanConnect = connect.status === 0;
    const traverse = run(["docker", "exec", "--user", String(UID_WEB), app.Id, "ls", "/rpc"]);
    webCanTraverse = traverse.status === 0;
    const readDb = run(["docker", "exec", "--user", String(UID_WEB), app.Id, "head", "-c", "1", "/app/data/molecule.db"]);
    add("web UID cannot read engine database", readDb.status !== 0);
    const readDek = run(["docker", "exec", "--user", String(UID_WEB), app.Id, "head", "-c", "1", "/app/data/dek.key"]);
    add("web UID cannot read dek.key", readDek.status !== 0);
    const ps = run(["docker", "exec", app.Id, "ps", "-eo", "uid,comm"]);
    add("engine and web run as distinct UIDs 10002/10001",
      ps.status === 0 && new RegExp(`^\\s*${UID_ENGINE}\\s`, "m").test(ps.stdout) &&
      new RegExp(`^\\s*${UID_WEB}\\s`, "m").test(ps.stdout),
      ps.stdout.trim().split("\n").slice(0, 6).join(" | "));
  }
  // Fake listener: a wrong-UID listener on a scratch volume must be
  // identifiable (and thus rejected) by SO_PEERCRED.
  let fakeListenerUid = null;
  const scratchVolume = `molecule-adopt-fake-${randomUUID().slice(0, 8)}`;
  try {
    runChecked(["docker", "volume", "create", scratchVolume]);
    // Volume root is root-owned 0755: the wrong-UID listener cannot
    // bind in it until ownership is handed over.
    run(["docker", "run", "--rm", "-v", `${scratchVolume}:/rpc`,
      "--entrypoint", "chown", updaterImage, `${UID_WEB}:${UID_WEB}`, "/rpc"]);
    const listener = run(["docker", "run", "-d", "--rm", "--network", "none",
      "--user", String(UID_WEB), "-v", `${scratchVolume}:/rpc`,
      "--entrypoint", "python3", updaterImage, "-c",
      "import socket,time; s=socket.socket(socket.AF_UNIX); s.bind('/rpc/engine.sock'); s.listen(1); time.sleep(30)"]);
    if (listener.status === 0) {
      run(["sleep", "1"]);
      const peer = run(["docker", "run", "--rm", "--network", "none",
        "-v", `${scratchVolume}:/rpc`, "--entrypoint", "python3", updaterImage,
        "-c", PEERCRED_PY, "/rpc/engine.sock"]);
      if (peer.status === 0) fakeListenerUid = Number(peer.stdout.trim());
      run(["docker", "rm", "-f", listener.stdout.trim()]);
    }
  } finally {
    run(["docker", "volume", "rm", "-f", scratchVolume]);
  }
  const peerAssessment = peerCredAssessment({
    peerUid, socketGid, socketMode, webCanConnect, webCanTraverse, fakeListenerUid,
  });
  checks.push(...peerAssessment.checks);

  if (opts["health-url"]) {
    const health = run(["curl", "-fsS", "--max-time", "10", opts["health-url"]]);
    add(`health endpoint ${opts["health-url"]}`, health.status === 0, health.stdout.trim().slice(0, 200));
  }

  const assessment = privilegeAssessment(checks);
  printJson({ project, assessment });
  if (!assessment.ok) process.exitCode = 2;
  return assessment;
}

// ---------------------------------------------------------------------------
// Standalone bundle decrypt + manual gate procedure pointer
// ---------------------------------------------------------------------------

async function readPassphrase(opts) {
  if (opts["passphrase-env"]) {
    const value = process.env[opts["passphrase-env"]];
    if (!value) throw new Error(`environment variable ${opts["passphrase-env"]} is empty`);
    return value;
  }
  const rl = createInterface({ input: process.stdin, output: process.stderr });
  const value = await new Promise((res) => rl.question("Bundle passphrase (not echoed by your terminal history; input is visible): ", res));
  rl.close();
  return value.trim();
}

async function cmdBundleDecrypt(opts) {
  if (!opts.bundle) throw new Error("--bundle <file> required");
  const text = readFileSync(opts.bundle, "utf8");
  const passphrase = await readPassphrase(opts);
  // Prefer the sidecar library when present (same format; cross-checked
  // in tests). Standalone lib.mjs decrypt is the no-app path.
  let result = null;
  try {
    const lib = await loadSidecarLib();
    const restored = lib.keybundle.restoreKeyBundle(text, passphrase, {
      revokedFingerprints: (opts["revoked-fingerprint"] ? [opts["revoked-fingerprint"]] : []),
    });
    result = {
      via: "sidecar library",
      publicKeyFingerprint: restored.keys.fingerprint,
      snapshotKeyFingerprint: restored.keys.snapshotFingerprint,
      adoptionRecordHash: restored.adoptionRecordHash,
      createdAt: restored.createdAt,
      plaintext: {
        privateKeyPem: restored.keys.privatePem(),
        snapshotKeyHex: restored.keys.snapshotKey.toString("hex"),
      },
    };
  } catch (err) {
    if (!/not found/.test(err.message)) throw err;
    const dec = decryptBundle(text, passphrase);
    result = {
      via: "standalone (scripts/adopt/lib.mjs)",
      publicKeyFingerprint: dec.header.publicKeyFingerprint,
      snapshotKeyFingerprint: dec.header.snapshotKeyFingerprint,
      adoptionRecordHash: dec.plaintext.adoptionRecordHash,
      createdAt: dec.header.createdAt,
      plaintext: dec.plaintext,
    };
  }
  const { plaintext, ...summary } = result;
  printJson(summary);
  if (opts.out) {
    writeFileSync(opts.out, JSON.stringify(plaintext, null, 2) + "\n", { mode: 0o600 });
    chmodSync(opts.out, 0o600);
    console.error(`Plaintext key material written to ${opts.out} (0600). Treat as the private key itself; delete after restore.`);
  } else {
    console.error("Key material NOT printed. Use --out <file> (0600) only when restoring into a fresh signing-key volume.");
  }
}

function cmdManualGate() {
  console.log([
    "Manual gate procedure (plan D6) — summary; full text in docs/docker-updater-recovery.md.",
    "",
    "There is NO manual ungating by deleting the gate file. Hand-removing",
    "/control/update-gate.json creates the ambiguous gate-absent/no-outcome",
    "state; the engine stays fail-closed and the sidecar must recreate the",
    "gate and run operator-acknowledged reconciliation. With the sidecar",
    "unavailable there is no manual ungating at all.",
    "",
    "The only exit: verify no update is in flight, stop the app, then",
    "operator-acknowledged sidecar reconciliation — the sidecar verifies",
    "terminal/database/journal/health evidence and performs a fresh",
    "two-phase clear (attestation A -> intent -> removal -> durable",
    "gate-cleared outcome -> attestation B), then restart.",
    "",
    "This tool deliberately has no gate-delete operation.",
  ].join("\n"));
}

// ---------------------------------------------------------------------------


// ---------------------------------------------------------------------------
// update-run: operator trigger when the running web image predates
// app.updateRun (bootstrap). Real Admin login via web RPC; approval
// is sidecar-witnessed exactly as the UI path (POST /approval with
// the live session token, then POST /run) via docker exec into the
// updater (no published port; token via stdin only). If the old
// engine cannot be witnessed (no /rpc socket / nonce echo — the
// pre-adapter bootstrap case), --bootstrap performs the documented
// manual promotion instead: build candidate from the checked-out
// candidate commit, verified backup first, ownership migration,
// compose up, health poll, rollback to previous tag on failure.
// Approval is never invented: bootstrap requires the same verified
// Admin (update:admin) session and explicit --yes/confirmation.
// ---------------------------------------------------------------------------

async function promptHidden(question) {
  if (!process.stdin.isTTY) throw new Error("password required: set MOLECULE_ADMIN_PASSWORD or run in a terminal");
  process.stderr.write(question);
  process.stdin.setRawMode(true);
  return new Promise((resolve, reject) => {
    let buf = "";
    const onData = (chunk) => {
      for (const ch of chunk.toString()) {
        if (ch === "\r" || ch === "\n") { cleanup(); process.stderr.write("\n"); resolve(buf); return; }
        if (ch === "\u0003") { cleanup(); reject(new Error("interrupted")); return; }
        if (ch === "\u007f") buf = buf.slice(0, -1); else buf += ch;
      }
    };
    const cleanup = () => { process.stdin.setRawMode(false); process.stdin.off("data", onData); process.stdin.pause(); };
    process.stdin.resume(); process.stdin.on("data", onData);
  });
}

async function webRpc(webUrl, method, params) {
  const res = await fetch(`${webUrl}/api/rpc`, {
    method: "POST", headers: { "content-type": "application/json" },
    body: JSON.stringify({ method, params }),
  });
  const body = await res.json().catch(() => ({}));
  if (!res.ok && !body.result && !body.error) throw new Error(`${method}: HTTP ${res.status}`);
  return unwrapRpc(body);
}

function sidecarPost(container, path, payload) {
  const out = run(sidecarExecArgs(container, path), { input: JSON.stringify(payload), timeoutMs: 60_000 });
  const line = out.stdout.trim().split("\n").pop();
  try { return JSON.parse(line); } catch { throw new Error(`sidecar ${path}: unparseable response (${out.stderr.trim()})`); }
}

async function cmdUpdateRun(opts) {
  const projectDir = resolve(opts["project-dir"] || ".");
  const webUrl = (opts["web-url"] || (opts["health-url"] ? new URL(opts["health-url"]).origin : "http://127.0.0.1:8080")).replace(/\/$/, "");
  const container = opts["updater-container"] || `${composeProjectName(opts, projectDir)}-molecule-updater-1`;
  let username = opts.username || process.env.MOLECULE_ADMIN_USER;
  if (!username) {
    const rl = createInterface({ input: process.stdin, output: process.stderr });
    username = (await new Promise((r) => rl.question("Admin username: ", r))).trim(); rl.close();
  }
  const password = process.env.MOLECULE_ADMIN_PASSWORD || await promptHidden(`Password for ${username} (hidden): `);
  let login;
  try {
    login = await webRpc(webUrl, "auth.login", { username, password });
  } catch (e) {
    // Already-promoted-but-gated recovery: a prior bootstrap promoted
    // the candidate but never re-attested, so the engine refuses
    // auth.login (write) with MAINTENANCE_MODE and no session can be
    // obtained. The operator terminal + docker exec into the sidecar
    // is the trust boundary here (internal endpoint, explicit ack):
    // complete the promotion attestation, then retry login once.
    if ((!opts.bootstrap && !opts["reattest-deployed"]) || !isGatedLoginError(e.message)) throw e;
    console.error(`Login gated (${e.message}); completing operator gate recovery via sidecar endpoint (bootstrap promotion attestation, or terminal-gate reconcile after a rollback)`);
    if (!await confirm(opts, "Complete operator gate recovery (promotion attestation / terminal-gate reconcile + fresh attestation)?"))
      throw new Error("not confirmed");
    // --reattest-deployed routes on the DB latest terminal
    // operation in the sidecar (promoted, failed, rolled_back,
    // cancelled, or recovery), not the attested older operation.
    const rec = sidecarPost(container, "/operator/bootstrap-promoted",
      opts["reattest-deployed"] ? { acknowledge: true, reattestOnly: true } : { acknowledge: true });
    if (rec.status >= 400 || rec.status === 0)
      throw new Error(`bootstrap-promoted recovery refused: ${rec.body?.error || rec.status} (is the updater image rebuilt with this endpoint? rebuild molecule-updater and recreate it first)`);
    printJson({ bootstrapPromotedRecovery: rec.body });
    try {
      // Terminal-gate reconcile recreates the app ungated: poll
      // login through the container swap instead of failing on
      // the first connection-refused / still-gated answer from
      // the old container.
      login = await loginWithRestartPoll(
        () => webRpc(webUrl, "auth.login", { username, password }),
        { timeoutMs: Number(opts["login-timeout-sec"] || 120) * 1000,
          restartExpected: !!(rec.body.ungatedRestart?.ok || rec.body.reconciledTerminalGate),
          onRetry: (err) => console.log(`login retry after restart: ${err.message}`) });
    } catch (e2) {
      // Still gated after a valid absent attestation: the RUNNING
      // engine predates a gate-evaluate fix (live 2026-12-07:
      // candidate 72aff1f required marker.deploymentId == database
      // instance_id; attestationSeq 2 could never ungate it, restart
      // included). No gate-file deletion exists or helps — the exit
      // is promoting an engine containing the fix. Bootstrap manual
      // promotion to checkout HEAD (backup, ownership, force-
      // recreate, health, rollback), then re-attest the terminal
      // operation on fresh evidence and retry login.
      if (!isGatedLoginError(e2.message)) throw e2;
      // Still gated after re-attestation, terminal reconcile
      // included: manual promotion helps exactly when checkout
      // HEAD differs from the RUNNING commit (the running engine
      // predates the gate fix). HEAD == running has nothing newer
      // to promote and surfaces the gate reasons instead.
      const head = runChecked(["git", "-C", projectDir, "rev-parse", "HEAD"]).trim();
      const decision = gatedRecoveryDecision({
        loginError: e2.message, headCommit: head,
        runningCommit: rec.body.runningCommit || null,
        promotedCandidate: rec.body.candidateCommit || null,
      });
      if (decision.action !== "manual-promote")
        throw new Error(`${decision.reason}; engine gate: ${JSON.stringify(rec.body.engineGate ?? null)}`);
      console.error(`Login still gated after re-attestation (running engine predates the gate fix); bootstrap-promoting checkout HEAD ${head.slice(0, 12)}`);
      if (!await confirm(opts, `Bootstrap-promote ${head.slice(0, 12)} over gated running ${String(rec.body.runningCommit || rec.body.candidateCommit).slice(0, 12)} (backup, recreate, health-check, rollback on failure)?`))
        throw new Error("not confirmed");
      await bootstrapPromote(opts, projectDir, webUrl,
        { operationId: rec.body.operationId, candidateCommit: head },
        { container, reattestOnly: true, rollbackOwnership: "engine" });
      login = await loginWithRestartPoll(
        () => webRpc(webUrl, "auth.login", { username, password }),
        { timeoutMs: Number(opts["login-timeout-sec"] || 120) * 1000,
          restartExpected: true,
          onRetry: (err) => console.log(`login retry after restart: ${err.message}`) });
    }
  }
  const sessionId = sessionFromLogin(login);
  const me = await webRpc(webUrl, "auth.me", { sessionId });
  if (!(me.permissions || []).includes("update:admin"))
    throw new Error(`user ${me.username} lacks update:admin; refusing`);
  console.log(`Admin verified: ${me.username} (update:admin)`);
  if (opts["reattest-deployed"]) {
    // Operator recovery after a manual/bootstrap promotion (or a
    // GUI run that failed on stale deployed records): re-attest
    // the DB latest terminal operation (promoted or
    // failed/rolled_back/cancelled/recovery — the sidecar routes
    // on latest), journal the running commit as deployed truth
    // where it proves one, and advance the repo volume to it, so
    // a fresh GUI check/prepare/update can proceed.
    if (!await confirm(opts, "Re-attest deployed running commit (journal deployed truth + advance repo volume)?"))
      throw new Error("not confirmed");
    const rec = sidecarPost(container, "/operator/bootstrap-promoted",
      { acknowledge: true, reattestOnly: true, sessionToken: sessionId });
    if (rec.status >= 400 || rec.status === 0)
      throw new Error(`reattest-deployed refused: ${rec.body?.error || rec.status}`);
    printJson({ reattestDeployed: rec.body });
    return;
  }
  // Check FIRST: a verifying operation from an earlier check is
  // stale the moment origin moves. Reuse it only when its
  // candidate exactly matches the fresh check candidate;
  // otherwise prepare a new operation, which supersedes the
  // stale one in the engine.
  const existingOp = operationFromStatus(await webRpc(webUrl, "update.status", { sessionId }));
  const check = await webRpc(webUrl, "update.check", { sessionId });
  const decision = decideUpdateRun(check, existingOp);
  if (decision.action === "error")
    throw new Error(`update.check failed: ${decision.reason}`);
  if (decision.action === "none") { printJson({ available: false, ...check }); return; }
  let op;
  if (decision.action === "reuse") {
    op = decision.operation;
  } else {
    if (decision.staleOperation)
      console.log(`Stale operation ${decision.staleOperation.operationId} candidate ${decision.staleOperation.candidateCommit} superseded by check candidate ${decision.candidateCommit}; preparing new operation`);
    const prep = await webRpc(webUrl, "update.prepare", { sessionId });
    if (prep.available === false) { printJson({ available: false, ...prep }); return; }
    op = operationFromStatus(prep) || operationFromStatus(await webRpc(webUrl, "update.status", { sessionId }));
    if (op?.candidateCommit !== decision.candidateCommit)
      throw new Error(`prepared candidate ${op?.candidateCommit} != checked candidate ${decision.candidateCommit} (origin moved during prepare?); re-run update-run`);
  }
  if (!op?.candidateCommit) throw new Error("no verifying operation with candidate; check/prepare in UI first");
  console.log(`Operation ${op.operationId} candidate ${op.candidateCommit} state ${op.state}`);
  if (!await confirm(opts, `Run update to ${op.candidateCommit.slice(0, 12)}?`)) throw new Error("not confirmed");
  const approval = sidecarPost(container, "/approval",
    { operationId: op.operationId, candidateCommit: op.candidateCommit, sessionToken: sessionId });
  if (approval.status >= 400 || approval.status === 0) {
    const msg = approval.body?.error || `HTTP ${approval.status}`;
    if (opts.bootstrap && isBootstrapWitnessFailure(msg)) {
      console.error(`Sidecar witness unavailable (pre-adapter engine): ${msg}`);
      return bootstrapPromote(opts, projectDir, webUrl, op, { sessionId, container });
    }
    throw new Error(`approval refused: ${msg}${isBootstrapWitnessFailure(msg) ? " — pre-adapter engine cannot be witnessed; re-run with --bootstrap for documented manual promotion" : ""}`);
  }
  printJson({ approval: approval.body });
  const runRes = sidecarPost(container, "/run", { operationId: op.operationId });
  if (runRes.status >= 400 || runRes.status === 0) throw new Error(`run refused: ${runRes.body?.error || runRes.status}`);
  printJson({ run: runRes.body });
  // Poll operation + health until terminal or timeout.
  const deadline = Date.now() + Number(opts["timeout-min"] || 30) * 60_000;
  while (Date.now() < deadline) {
    await new Promise((r) => setTimeout(r, 10_000));
    try {
      const st = operationFromStatus(await webRpc(webUrl, "update.status", { sessionId, operationId: op.operationId }));
      console.log(`state=${st?.state}`);
      if (["promoted", "completed", "failed", "rolled_back", "cancelled"].includes(st?.state)) { printJson(st); return; }
    } catch { console.log("engine unreachable (container swap in progress)"); }
  }
  throw new Error("poll timeout; check updater logs / update.status");
}

async function bootstrapPromote(opts, projectDir, webUrl, op,
  { sessionId = null, container = null, reattestOnly = false, rollbackOwnership = "root" } = {}) {
  const head = runChecked(["git", "-C", projectDir, "rev-parse", "HEAD"]).trim();
  if (head !== op.candidateCommit)
    throw new Error(`bootstrap requires checkout at candidate: HEAD ${head} != ${op.candidateCommit}; git pull first`);
  const project = composeProjectName(opts, projectDir);
  const tag = `molecule-web:${op.candidateCommit.slice(0, 12)}`;
  const appContainer = `${project}-${APP_SERVICE}-1`;
  console.log(`Bootstrap manual promotion (documented recovery): build ${tag}, backup, migrate ownership, recreate, health-check, rollback on failure.`);
  // Pin previous to the image actually running before any retag.
  const runningImage = run(["docker", "inspect", "-f", "{{.Image}}", appContainer]).stdout.trim();
  if (runningImage) runChecked(["docker", "tag", runningImage, "molecule-web:previous"]);
  runStreamed(["docker", "build", "-f", join(projectDir, "Dockerfile.web"),
    "--build-arg", `MOLECULE_COMMIT=${op.candidateCommit}`, "-t", tag, projectDir],
    { cwd: projectDir, timeoutMs: 3_600_000 });
  runChecked(["docker", "tag", tag, "molecule-web:current"]);
  const setManagedImage = (image) => {
    const envPath = join(projectDir, ".env");
    let text = existsSync(envPath) ? readFileSync(envPath, "utf8") : "";
    for (const [k, v] of [["MOLECULE_IMAGE", image], ["MOLECULE_START_MAINTENANCE", ""]]) {
      const re = new RegExp(`^${k}=.*$`, "m");
      text = re.test(text) ? text.replace(re, `${k}=${v}`) : text + `${k}=${v}
`;
    }
    writeEnvPreservingOwnership(envPath, text);
  };
  // Force-recreate is mandatory (see bootstrapUpArgs): retag alone
  // restarts the old container/image. MOLECULE_IMAGE selects exact tag.
  const composeUp = (image) => {
    setManagedImage(image);
    runStreamed(composeArgv(opts, projectDir, ["up", "-d", "--no-build", "molecule-updater"], { profile: true }),
      { cwd: projectDir, env: bootstrapComposeEnv(process.env, image), timeoutMs: 300_000 });
    runStreamed(composeArgv(opts, projectDir, bootstrapUpArgs(), { profile: true }),
      { cwd: projectDir, env: bootstrapComposeEnv(process.env, image), timeoutMs: 300_000 });
  };
  const captureLogs = (label) => {
    console.error(`--- ${label}: docker ps ---`);
    console.error(run(["docker", "ps", "-a", "--filter", `name=${project}-`,
      "--format", "{{.Names}} {{.Image}} {{.Status}}"]).stdout);
    for (const c of [appContainer, `${project}-molecule-updater-1`]) {
      console.error(`--- ${label}: logs ${c} (tail 80) ---`);
      const r = run(["docker", "logs", "--tail", "80", c]);
      console.error(r.stdout + r.stderr);
    }
  };
  let stopped = false;
  try {
    runStreamed(composeArgv(opts, projectDir, ["stop", APP_SERVICE], { profile: true }),
      { cwd: projectDir, env: hostComposeEnv() });
    stopped = true;
    // Verified backup of data volume (app stopped: consistent copy).
    const backupDir = opts["backup-dir"] || join(projectDir, "..", `molecule-backup-bootstrap-${Date.now()}`);
    mkdirSync(backupDir, { recursive: true, mode: 0o700 });
    runStreamed(["docker", "run", "--rm", "-v", `${project}_molecule-data:/data:ro`,
      "-v", `${resolve(backupDir)}:/backup`, "alpine:3.19", "sh", "-c", "cp -a /data/. /backup/ && ls -la /backup"]);
    console.log(`Backup: ${backupDir}`);
    // Pre-chown every volume the candidate entrypoint prepares, rpc
    // included: /rpc must arrive 10002:10003 mode 2710, otherwise
    // entrypoint chmod after chown needs CAP_FOWNER and a candidate
    // under cap_drop ALL restart-loops on EPERM chmod '/rpc'.
    runStreamed(["docker", "run", "--rm", "-v", `${project}_molecule-data:/data`,
      "-v", `${project}_molecule-repo:/repo`,
      "-v", `${project}_molecule-updater-rpc:/rpc`, "alpine:3.19", "sh", "-c",
      "chown -R 10002:10002 /data && chmod 700 /data && chown -R 10002:10003 /repo && chmod 2770 /repo && chown 10002:10003 /rpc && chmod 2710 /rpc && ls -lan /data /repo /rpc | head -20"]);
    composeUp(tag);
    const started = Date.now();
    const deadline = started + Number(opts["health-timeout-sec"] || 300) * 1000;
    while (Date.now() < deadline) {
      await new Promise((r) => setTimeout(r, 5_000));
      const elapsed = Math.round((Date.now() - started) / 1000);
      let h;
      try {
        h = await (await fetch(`${webUrl}/health`)).json();
      } catch (e) {
        console.log(`health +${elapsed}s unreachable: ${e.cause?.code || e.message}`);
        continue;
      }
      console.log(`health +${elapsed}s ${JSON.stringify(h)}`);
      if (h.ok && h.engine === "up") {
        // Health alone is not promotion: without the sidecar
        // re-attestation the candidate engine is gated-inconsistent
        // (attestation schema/operation lag) and refuses writes
        // incl. auth.login. Complete it now, witnessed by the
        // pre-promotion Admin session. reattestOnly: terminal
        // operation already promoted, newer engine manually promoted
        // over it (gated-login recovery); fresh attestation binds
        // terminal operation + fresh DB evidence. Attestation
        // refusal is fatal (rollback), never a health retry.
        const rec = sidecarPost(container || `${project}-molecule-updater-1`,
          "/operator/bootstrap-promoted",
          reattestOnly
            // candidateCommit names the manually promoted running
            // commit (checkout HEAD); the sidecar proves
            // running == candidateCommit and routes on the latest
            // terminal operation, promoted or not.
            ? { acknowledge: true, operationId: op.operationId, reattestOnly: true, candidateCommit: op.candidateCommit }
            : { acknowledge: true, operationId: op.operationId, candidateCommit: op.candidateCommit, sessionToken: sessionId });
        if (rec.status >= 400 || rec.status === 0)
          throw new Error(`bootstrap-promoted attestation refused: ${rec.body?.error || rec.status}`);
        printJson({ bootstrapped: true, candidateCommit: op.candidateCommit, backupDir, attestation: rec.body });
        return;
      }
    }
    throw new Error("candidate health timeout");
  } catch (e) {
    captureLogs("candidate failure (before rollback)");
    // Rollback ownership must match the PREVIOUS image: pre-adapter
    // root engine needs root-owned data; an adapter-era previous
    // (gated-login recovery over a promoted candidate) needs
    // engine ownership or its entrypoint/engine cannot read data.
    console.error(`Bootstrap failed (${e.message}); rolling back to molecule-web:previous, restoring ${rollbackOwnership} ownership`);
    run(["docker", "tag", "molecule-web:previous", "molecule-web:current"]);
    if (stopped) run(composeArgv(opts, projectDir, ["stop", APP_SERVICE], { profile: true }), { cwd: projectDir, env: hostComposeEnv() });
    run(["docker", "run", "--rm", "-v", `${project}_molecule-data:/data`, "-v", `${project}_molecule-repo:/repo`,
      "-v", `${project}_molecule-updater-rpc:/rpc`, "alpine:3.19", "sh", "-c",
      rollbackOwnership === "engine"
        ? "chown -R 10002:10002 /data && chmod 700 /data && chown -R 10002:10003 /repo && chmod 2770 /repo && chown 10002:10003 /rpc && chmod 2710 /rpc"
        : "chown -R 0:0 /data /repo"]);
    composeUp("molecule-web:previous");
    throw e;
  }
}


const USAGE = `Usage: adopt.mjs <plan|adopt|compose-diff|backup-verify|ownership|helper-load|verify|bundle-decrypt|manual-gate|update-run> [options]
See docs/docker-updater-adoption.md for the operator runbook.`;

async function main() {
  const [command, ...rest] = process.argv.slice(2);
  const opts = parseOpts(rest);
  switch (command) {
    case "plan": await cmdPlan(opts); break;
    case "adopt": await cmdAdopt(opts); break;
    case "compose-diff": await cmdComposeDiff(opts); break;
    case "backup-verify": await cmdBackupVerify(opts); break;
    case "ownership": await cmdOwnership(opts); break;
    case "helper-load": await cmdHelperLoad(opts); break;
    case "verify": await cmdVerify(opts); break;
    case "bundle-decrypt": await cmdBundleDecrypt(opts); break;
    case "manual-gate": cmdManualGate(); break;
    case "update-run": await cmdUpdateRun(opts); break;
    case "internal-init": await cmdInternalInit(opts); break;
    case "internal-resume-read": await cmdInternalResumeRead(opts); break;
    default:
      console.error(USAGE);
      process.exitCode = command ? 2 : 0;
  }
}

if (import.meta.url === pathToFileURL(process.argv[1]).href) {
  main().catch((err) => {
    console.error(`ERROR: ${err.message}`);
    process.exit(1);
  });
}

export { loadSidecarLib, gatherEvidence, sentinelCheck };
