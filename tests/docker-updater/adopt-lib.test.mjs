// Unit tests for adoption pure functions (plan D10). Always run:
//   node --test tests/docker-updater/adopt-lib.test.mjs
import { test } from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import {
  BACKUP_SCRATCH_FILES, adoptionTags, assessResumeEvidence,
  backupEngineHelpArgs, backupScratchChownArgs, backupScratchEngineArgs,
  backupScratchSqliteArgs, canonicalPathCheck, classifyDataInventory,
  classifyEvidence, composeFileList, dbEvidenceOwnershipHint, dekFormatCheck,
  detectExistingAdoption, dockerSocketGidFromStat, ownershipApplyArgs, ownershipEnumerateArgs,
  ownershipPlan, parseDbSchemaVersionOutput, peerCredAssessment,
  renderedConfigMirror, scrubComposeEnv, seedRepoScript, sentinelAssessment,
  transformCompose, unifiedDiff, verifyInventory,
  unwrapRpc, sessionFromLogin, operationFromStatus, decideUpdateRun, sidecarExecArgs, isBootstrapWitnessFailure,
  gatedRecoveryDecision, isGatedLoginError,
  bootstrapUpArgs, bootstrapComposeEnv, updaterServiceBlock, writeEnvPreservingOwnership,
} from "../../scripts/adopt/lib.mjs";

const COMMIT = "a".repeat(40);
const OTHER = "b".repeat(40);
const IMAGE_ID = "sha256:" + "c".repeat(64);

test("evidence tier 1: label agrees with independent source", () => {
  const r = classifyEvidence({
    labelRevision: COMMIT, independentRevision: COMMIT,
    declaredCommit: COMMIT, commitOnCanonicalMain: null, imageId: IMAGE_ID,
  });
  assert.equal(r.tier, 1);
  assert.equal(r.baselineUnverified, false);
  assert.equal(r.anchorCommit, COMMIT);
});

test("evidence: disagreeing sources stop adoption", () => {
  const r = classifyEvidence({
    labelRevision: COMMIT, independentRevision: OTHER,
    declaredCommit: COMMIT, commitOnCanonicalMain: true, imageId: IMAGE_ID,
  });
  assert.equal(r.tier, null);
  assert.match(r.refusals.join(" "), /disagrees/);
});

test("evidence tier 2: fresh build from declared commit on main", () => {
  const r = classifyEvidence({
    declaredCommit: COMMIT, commitOnCanonicalMain: true,
    imageId: IMAGE_ID, freshBuildFromDeclared: true,
  });
  assert.equal(r.tier, 2);
  assert.equal(r.baselineUnverified, false);
});

test("evidence tier 3 requires explicit attestation and flags baseline", () => {
  const refused = classifyEvidence({
    declaredCommit: COMMIT, commitOnCanonicalMain: true, imageId: IMAGE_ID,
  });
  assert.equal(refused.tier, null);
  const r = classifyEvidence({
    declaredCommit: COMMIT, commitOnCanonicalMain: true,
    imageId: IMAGE_ID, tier3Attested: true,
  });
  assert.equal(r.tier, 3);
  assert.equal(r.baselineUnverified, true);
});

test("evidence below tier 3: not on main / unchecked / no exact image id", () => {
  for (const input of [
    { declaredCommit: COMMIT, commitOnCanonicalMain: false, imageId: IMAGE_ID, tier3Attested: true },
    { declaredCommit: COMMIT, commitOnCanonicalMain: null, imageId: IMAGE_ID, tier3Attested: true },
    { declaredCommit: COMMIT, commitOnCanonicalMain: true, imageId: "molecule-web:latest", tier3Attested: true },
    { declaredCommit: "not-a-commit", commitOnCanonicalMain: true, imageId: IMAGE_ID, tier3Attested: true },
    { imageId: IMAGE_ID },
  ]) {
    assert.equal(classifyEvidence(input).tier, null, JSON.stringify(input));
  }
});

test("adoption tags are commit12 + current + previous", () => {
  assert.deepEqual(adoptionTags(COMMIT), [
    `molecule-web:${COMMIT.slice(0, 12)}`,
    "molecule-web:current",
    "molecule-web:previous",
  ]);
});

test("re-adoption evidence refuses fresh adoption", () => {
  assert.equal(detectExistingAdoption({}).refuseFresh, false);
  for (const key of ["marker", "journal", "keys", "gate", "attestation"]) {
    const r = detectExistingAdoption({ [key]: true });
    assert.equal(r.refuseFresh, true, key);
    assert.match(r.message, /re-adoption\/recovery/);
  }
});

test("resume only with complete Step 4 evidence and no gate", () => {
  const complete = { marker: true, attestation: true, journal: true, keys: true };
  assert.equal(assessResumeEvidence(complete).resumable, true);
  // Partial state (e.g. failed internal-init) is recovery, not resume.
  for (const drop of Object.keys(complete)) {
    const partial = { ...complete, [drop]: false };
    const r = assessResumeEvidence(partial);
    assert.equal(r.resumable, false, drop);
    assert.deepEqual(r.missing, [drop]);
  }
  const gated = assessResumeEvidence({ ...complete, gate: true });
  assert.equal(gated.resumable, false);
  assert.match(gated.blockers.join(" "), /gate/);
  // Fresh adoption still refuses, but complete evidence points at resume.
  const existing = detectExistingAdoption(complete);
  assert.equal(existing.refuseFresh, true);
  assert.equal(existing.resumable, true);
  assert.match(existing.message, /adopt --resume/);
  assert.match(existing.message, /never regenerates/);
  assert.equal(detectExistingAdoption({ keys: true }).resumable, false);
});

test("backup scratch: chown copy to engine UID, helper sqlite3/engine on copy", () => {
  // Backup dir is operator-owned 0700/0600: helper UID (and
  // cap-dropped root) cannot traverse it bind-mounted, and the host
  // may have no sqlite3. Scratch copy is chowned, backup untouched.
  // Explicit-path sequence, never `chown -R`: cap-dropped root
  // (CHOWN only, no DAC_OVERRIDE) cannot READ the 0700
  // operator-owned scratch dir to recurse, nor search it to reach
  // the files. Dir to root first (root then owns the 0700 dir),
  // known files explicitly, dir itself to the target UID last.
  const copied = ["molecule.db", "dek.key"]; // wal/shm absent
  const sequence = backupScratchChownArgs("/tmp/scratch", "helper:img", 10002, 10002, copied);
  assert.equal(sequence.length, 3);
  for (const chown of sequence) {
    assert.equal(chown[chown.indexOf("--user") + 1], "0:0");
    assert.equal(chown[chown.indexOf("--cap-drop") + 1], "ALL");
    assert.equal(chown[chown.indexOf("--cap-add") + 1], "CHOWN");
    assert.ok(!chown.includes("DAC_OVERRIDE"));
    assert.ok(!chown.includes("-R"));
    assert.ok(chown.includes("/tmp/scratch:/scratch"));
    assert.equal(chown[chown.indexOf("--entrypoint") + 1], "chown");
  }
  assert.deepEqual(sequence[0].slice(-2), ["0:0", "/scratch"]);
  assert.deepEqual(sequence[1].slice(-3),
    ["10002:10002", "/scratch/molecule.db", "/scratch/dek.key"]);
  assert.deepEqual(sequence[2].slice(-2), ["10002:10002", "/scratch"]);
  // Default file list is the full known set; cleanup direction
  // (back to the operator) is the same shape with operator IDs.
  assert.deepEqual([...BACKUP_SCRATCH_FILES],
    ["molecule.db", "molecule.db-wal", "molecule.db-shm", "dek.key"]);
  const back = backupScratchChownArgs("/tmp/scratch", "helper:img", 1000, 1000);
  assert.deepEqual(back[1].slice(-5),
    ["1000:1000", ...BACKUP_SCRATCH_FILES.map((n) => `/scratch/${n}`)]);
  assert.deepEqual(back[2].slice(-2), ["1000:1000", "/scratch"]);
  // No files copied: dir hand-over only, no empty-operand chown.
  assert.equal(backupScratchChownArgs("/tmp/scratch", "helper:img", 10002, 10002, []).length, 2);
  // Names are basenames only — no escaping the scratch dir.
  for (const bad of ["../dek.key", "sub/dek.key", ".", "..", ""]) {
    assert.throws(
      () => backupScratchChownArgs("/tmp/scratch", "helper:img", 10002, 10002, [bad]),
      /plain basename/, bad);
  }

  const sqlite = backupScratchSqliteArgs("/tmp/scratch", "helper:img", "integrity_check");
  assert.ok(!sqlite.includes("--user")); // engine UID, owner of the copy
  assert.ok(sqlite.includes("/tmp/scratch:/scratch"));
  assert.equal(sqlite[sqlite.indexOf("--entrypoint") + 1], "sqlite3");
  assert.deepEqual(sqlite.slice(-4),
    ["-batch", "-noheader", "/scratch/molecule.db", "PRAGMA integrity_check;"]);
  assert.ok(!sqlite.includes("-readonly")); // disposable copy: WAL recovery may write -shm

  const verifyDb = backupScratchEngineArgs("/tmp/scratch", "helper:img", "verify-db");
  assert.deepEqual(verifyDb.slice(-2), ["--verify-db", "/scratch/molecule.db"]);
  const verifyDek = backupScratchEngineArgs("/tmp/scratch", "helper:img", "verify-dek");
  assert.deepEqual(verifyDek.slice(-2), ["--verify-dek", "/scratch"]);
  for (const args of [sqlite, verifyDb, backupEngineHelpArgs("helper:img")]) {
    assert.ok(args.includes("--network") && args.includes("none"));
    assert.ok(args.includes("--read-only"));
    assert.equal(args[args.indexOf("--cap-drop") + 1], "ALL");
    assert.ok(!args.includes("--cap-add"));
  }
});

test("canonical path check refuses symlink components and relative paths", () => {
  const fakeLstat = (p) => ({ isSymbolicLink: () => p === "/srv/link" });
  assert.equal(canonicalPathCheck("/srv/molecule", fakeLstat).ok, true);
  assert.equal(canonicalPathCheck("/srv/link/molecule", fakeLstat).ok, false);
  assert.equal(canonicalPathCheck("relative/path", fakeLstat).ok, false);
});

test("rendered config mirror is semantic across Compose versions", () => {
  // Host Compose v5.x shape vs pinned sidecar v2.32 shape of the
  // same project: key order, bind {} vs bind.create_host_path
  // (default spelled out), empty-string build args present/absent.
  const host = JSON.stringify({ services: { web: {
    image: "molecule-web:current",
    build: { context: "/home/end/molecule", args: { MOLECULE_COMMIT: "" } },
    volumes: [{ type: "bind", source: "/home/end/molecule", target: "/x", bind: {} }],
    ports: [{ published: "7689", target: 8080 }],
  } } });
  const sidecar = JSON.stringify({ services: { web: {
    ports: [{ target: 8080, published: "7689" }],
    volumes: [{ bind: { create_host_path: true }, target: "/x", source: "/home/end/molecule", type: "bind" }],
    build: { args: { DOCKER_CLI_SHA256: "" }, context: "/home/end/molecule" },
    image: "molecule-web:current",
  } } });
  const m = renderedConfigMirror(host, sidecar);
  assert.equal(m.canonical, true);
  assert.equal(m.match, true);
  assert.equal(m.hostHash, m.sidecarHash);
  // Real differences still mismatch; unparseable never matches.
  const diff = JSON.parse(sidecar);
  diff.services.web.ports[0].published = "8080";
  assert.equal(renderedConfigMirror(host, JSON.stringify(diff)).match, false);
  assert.equal(renderedConfigMirror("a: 1\n", "a: 1\n").match, false);
  assert.equal(renderedConfigMirror("", "").match, false);
  // Non-default bind options are semantic and kept.
  const bindDiff = JSON.parse(sidecar);
  bindDiff.services.web.volumes[0].bind = { create_host_path: false };
  assert.equal(renderedConfigMirror(host, JSON.stringify(bindDiff)).match, false);
});

test("compose file list includes operator override when present", () => {
  const present = new Set(["/home/end/molecule/docker-compose.override.yml"]);
  assert.deepEqual(
    composeFileList("/home/end/molecule", { exists: (p) => present.has(p) }),
    ["/home/end/molecule/docker-compose.web.yml",
     "/home/end/molecule/docker-compose.override.yml"]);
  assert.deepEqual(
    composeFileList("/home/end/molecule", { exists: () => false }),
    ["/home/end/molecule/docker-compose.web.yml"]);
});

test("compose env scrub removes shell leakage, keeps the rest", () => {
  const out = scrubComposeEnv({
    PATH: "/usr/bin", DOCKER_CLI_SHA256: "x", COMPOSE_CLI_SHA256: "y",
    MOLECULE_COMMIT: "", MOLECULE_IMAGE: "molecule-web:evil",
  });
  assert.deepEqual(out, { PATH: "/usr/bin" });
});

test("sentinel: non-empty or wrong filesystem refuses preflight", () => {
  const good = sentinelAssessment({ exists: true, isDirectory: true, entryCount: 0, device: 10, daemonDevice: 10 });
  assert.equal(good.diskPreflightAvailable, true);
  const nonEmpty = sentinelAssessment({ exists: true, isDirectory: true, entryCount: 2, device: 10, daemonDevice: 10 });
  assert.equal(nonEmpty.ok, false);
  const wrongFs = sentinelAssessment({ exists: true, isDirectory: true, entryCount: 0, device: 11, daemonDevice: 10 });
  assert.equal(wrongFs.diskPreflightAvailable, false);
  const unknown = sentinelAssessment({ exists: true, isDirectory: true, entryCount: 0, device: 10, daemonDevice: null });
  assert.equal(unknown.diskPreflightAvailable, false);
  assert.match(unknown.note, /unavailable/);
});

test("ownership plan chowns known files only, reports unknown", () => {
  const plan = ownershipPlan([
    { path: "molecule.db", type: "file" },
    { path: "dek.key", type: "file" },
    { path: "evidence/x.bin", type: "file" },
    { path: "mystery.txt", type: "file" },
  ]);
  // "." (volume root, 0700) first: without it the engine UID cannot
  // traverse a legacy root-owned 0700 root to reach the known files.
  assert.deepEqual(plan.chown.map((c) => c.path), [".", "molecule.db", "dek.key"]);
  assert.deepEqual(plan.chown[0], { path: ".", uid: 10002, gid: 10002, mode: "0700" });
  assert.ok(plan.chown.slice(1).every((c) => c.mode === "0600" && c.uid === 10002));
  assert.deepEqual(plan.reportUnknown, ["mystery.txt"]);
  assert.equal(plan.refuseApply, true);
  const clean = ownershipPlan([{ path: "molecule.db-wal", type: "file" }]);
  assert.equal(clean.refuseApply, false);
  assert.deepEqual(clean.chown.map((c) => c.path), [".", "molecule.db-wal"]);
});

test("ownership enumeration runs root read-only; apply chowns root one-off", () => {
  const args = ownershipEnumerateArgs("molecule_molecule-data", "molecule-helper:bundled");
  // Legacy root-owned 0700 volume: engine UID cannot traverse /data,
  // so enumeration must be root — but read-only in every other way.
  assert.ok(args.includes("--user") && args[args.indexOf("--user") + 1] === "0:0");
  assert.ok(args.includes("molecule_molecule-data:/data:ro"));
  assert.ok(args.includes("--read-only") && args.includes("--network"));
  assert.equal(args[args.indexOf("--cap-drop") + 1], "ALL");
  assert.equal(args[args.indexOf("--entrypoint") + 1], "find");

  const root = ownershipApplyArgs("vol", "img",
    { path: ".", uid: 10002, gid: 10002, mode: "0700" }, "chown");
  assert.equal(root[root.indexOf("--user") + 1], "0:0");
  assert.deepEqual(root.slice(-2), ["10002:10002", "/data"]);
  const file = ownershipApplyArgs("vol", "img",
    { path: "dek.key", uid: 10002, gid: 10002, mode: "0600" }, "chmod");
  assert.deepEqual(file.slice(-2), ["0600", "/data/dek.key"]);
  assert.ok(file.includes("vol:/data"));
});

test("db evidence permission failure points at the ownership step", () => {
  const hint = dbEvidenceOwnershipHint(
    '{"error":"cannot open /data/molecule.db read-only: unable to open database file: file:/data/molecule.db?mode=ro","ok":false}');
  assert.match(hint, /ownership --project-dir/);
  assert.match(hint, /--apply/);
  assert.match(dbEvidenceOwnershipHint("find: '/data': Permission denied"), /ownership/);
  assert.equal(dbEvidenceOwnershipHint("no such table: schema_migrations"), "");
  assert.equal(dbEvidenceOwnershipHint(null, undefined, ""), "");
});

test("inventory classification separates known and unknown", () => {
  const { known, unknown } = classifyDataInventory([
    { path: "molecule.db", type: "file" },
    { path: "random", type: "dir" },
  ]);
  assert.equal(known.length, 1);
  assert.equal(unknown.length, 1);
});

test("backup inventory verification is its own claim", () => {
  const manifest = [
    { path: "molecule.db", size: 10, sha256: "a".repeat(64) },
    { path: "dek.key", size: 65, sha256: "b".repeat(64) },
  ];
  assert.equal(verifyInventory(manifest, manifest).ok, true);
  const missingDek = verifyInventory([manifest[0]], manifest);
  assert.equal(missingDek.ok, false);
  assert.equal(missingDek.dekPresent, false);
  const tampered = verifyInventory(
    [{ ...manifest[0], sha256: "c".repeat(64) }, manifest[1]], manifest);
  assert.equal(tampered.ok, false);
});

test("dek format check", () => {
  assert.equal(dekFormatCheck("ab".repeat(32)).ok, true);
  assert.equal(dekFormatCheck("xyz").ok, false);
});

const ORIGINAL_COMPOSE = `services:
  molecule-web:
    build:
      context: .
      dockerfile: Dockerfile.web
    image: molecule-web:2026-12-01
    ports:
      - "127.0.0.1:8080:8080"
    volumes:
      - molecule-data:/app/data
    environment:
      MOLECULE_DATA_DIR: "/app/data"

volumes:
  molecule-data:
`;

test("compose transform adds updater service, mounts, env, network", () => {
  const r = transformCompose(ORIGINAL_COMPOSE, {
    projectDir: "/srv/molecule", sentinelDir: "/var/lib/docker/sentinel",
  });
  assert.equal(r.alreadyApplied, false);
  assert.deepEqual(r.warnings, []);
  for (const needle of [
    "image: ${MOLECULE_IMAGE:-molecule-web:current}",
    "MOLECULE_DEPLOYMENT_MODE",
    "molecule-updater-control:/control:ro",
    "molecule-updater:",
    'profiles: ["updater"]',
    "/var/run/docker.sock:/var/run/docker.sock",
    "/srv/molecule:/srv/molecule",
    '"${MOLECULE_SENTINEL_DIR:-/var/lib/docker/sentinel}:${MOLECULE_SENTINEL_DIR:-/var/lib/docker/sentinel}:ro"',
    'MOLECULE_DAEMON_SENTINEL_DIR: "${MOLECULE_SENTINEL_DIR:-/var/lib/docker/sentinel}"',
    "molecule-internal:",
    "internal: true",
  ]) {
    assert.ok(r.text.includes(needle), needle);
  }
  // Socket appears exactly once: on the sidecar, never the app.
  assert.equal(r.text.split("/var/run/docker.sock").length - 1, 2); // src:dst of one mount
  const appSection = r.text.split("molecule-updater:")[0];
  assert.ok(!appSection.includes("docker.sock"));
});

test("compose transform refuses already-adopted file", () => {
  const once = transformCompose(ORIGINAL_COMPOSE, {
    projectDir: "/srv/molecule", sentinelDir: "/var/lib/docker/sentinel",
  });
  const twice = transformCompose(once.text, {
    projectDir: "/srv/molecule", sentinelDir: "/var/lib/docker/sentinel",
  });
  assert.equal(twice.alreadyApplied, true);
  assert.equal(twice.text, once.text);
});

test("unified diff shows additions and removals", () => {
  const diff = unifiedDiff("a\nb\n", "a\nc\n");
  assert.match(diff, /-b/);
  assert.match(diff, /\+c/);
});

test("peer-cred assessment: unproven is failure, never substitution", () => {
  const good = peerCredAssessment({
    peerUid: 10002, socketGid: 10003, socketMode: 0o660,
    webCanConnect: false, webCanTraverse: false, fakeListenerUid: 10001,
  });
  assert.equal(good.ok, true);
  const unproven = peerCredAssessment({
    peerUid: null, socketGid: 10003, socketMode: 0o660,
    webCanConnect: false, webCanTraverse: false, fakeListenerUid: 10001,
  });
  assert.equal(unproven.ok, false);
  const webCan = peerCredAssessment({
    peerUid: 10002, socketGid: 10003, socketMode: 0o660,
    webCanConnect: true, webCanTraverse: false, fakeListenerUid: 10001,
  });
  assert.equal(webCan.ok, false);
});

test("db schema version: engine JSON output parsed, not parseInt'd to NaN", () => {
  // Exact engine format (rust/src/main.rs --db-schema-version).
  assert.equal(parseDbSchemaVersionOutput('{"ok":true,"schemaVersion":28}\n'), 28);
  assert.equal(parseDbSchemaVersionOutput('{"ok":true,"schemaVersion":0}'), 0);
  assert.equal(parseDbSchemaVersionOutput('log line\n{"ok":true,"schemaVersion":30}\n'), 30);
  assert.equal(parseDbSchemaVersionOutput("28\n"), 28); // bare-int tolerance (sqlite3 fallback)
  assert.equal(parseDbSchemaVersionOutput('{"ok":false,"error":"no db"}'), null);
  assert.equal(parseDbSchemaVersionOutput(""), null);
  assert.equal(parseDbSchemaVersionOutput("garbage"), null);
  assert.equal(parseDbSchemaVersionOutput('{"ok":true,"schemaVersion":null}'), null);
  assert.equal(parseDbSchemaVersionOutput('{"ok":true,"schemaVersion":-1}'), null);
});

test("seed script: resume-idempotent at anchor, refuses other commit/dirty", async () => {
  const { execFileSync, spawnSync } = await import("node:child_process");
  const { mkdtempSync, writeFileSync, rmSync } = await import("node:fs");
  const { tmpdir } = await import("node:os");
  const { join } = await import("node:path");
  const root = mkdtempSync(join(tmpdir(), "mol-seed-test-"));
  const git = (cwd, ...a) => execFileSync("git", a, { cwd, encoding: "utf8" }).trim();
  try {
    const origin = join(root, "origin");
    execFileSync("git", ["init", "-q", "-b", "main", origin]);
    git(origin, "config", "user.email", "t@t"); git(origin, "config", "user.name", "t");
    writeFileSync(join(origin, "f"), "1\n"); git(origin, "add", "."); git(origin, "commit", "-qm", "one");
    const anchor = git(origin, "rev-parse", "HEAD");
    writeFileSync(join(origin, "f"), "2\n"); git(origin, "commit", "-qam", "two");
    const other = git(origin, "rev-parse", "HEAD");
    // Script hardcodes /repo; run a path-substituted copy (same logic).
    const repo = join(root, "repo");
    const script = seedRepoScript().replaceAll("/repo", repo);
    const seed = (commit) => spawnSync("sh", ["-c", script, "seed", origin, commit],
      { encoding: "utf8", env: { ...process.env, HOME: root } });
    let r = seed(anchor);
    assert.equal(r.status, 0, r.stderr); assert.equal(r.stdout.trim(), anchor);
    r = seed(anchor); // rerun after later-step failure: accepted
    assert.equal(r.status, 0, r.stderr); assert.equal(r.stdout.trim(), anchor);
    r = seed(other); // different commit: refuse
    assert.equal(r.status, 4); assert.match(r.stderr, /not anchor/);
    writeFileSync(join(repo, "f"), "dirty\n");
    r = seed(anchor); // dirty at anchor: refuse
    assert.equal(r.status, 5); assert.match(r.stderr, /dirty/);
  } finally { rmSync(root, { recursive: true, force: true }); }
});

test("docker socket GID comes from socket stat, never a group name", () => {
  // Live kiri host: socket gid 992, no "docker" group — getent
  // returned nothing and the 999 compose placeholder EACCESed.
  assert.equal(dockerSocketGidFromStat({ gid: 992 }), 992);
  assert.equal(dockerSocketGidFromStat({ gid: 0 }), 0);
  assert.equal(dockerSocketGidFromStat({ gid: -1 }), null);
  assert.equal(dockerSocketGidFromStat({ gid: 99.5 }), null);
  assert.equal(dockerSocketGidFromStat({}), null);
  assert.equal(dockerSocketGidFromStat(null), null);
});

test("repo compose: sentinel mirrored, socket GID from .env", async () => {
  const { readFileSync } = await import("node:fs");
  const compose = readFileSync(new URL("../../docker-compose.web.yml", import.meta.url), "utf8");
  assert.ok(compose.includes(
    '"${MOLECULE_SENTINEL_DIR:-/var/lib/molecule-sentinel}:${MOLECULE_SENTINEL_DIR:-/var/lib/molecule-sentinel}:ro"'));
  assert.ok(compose.includes(
    'MOLECULE_DAEMON_SENTINEL_DIR: "${MOLECULE_SENTINEL_DIR:-/var/lib/molecule-sentinel}"'));
  assert.ok(!compose.includes("/daemon-sentinel"));
  assert.ok(compose.includes('"${DOCKER_SOCKET_GID:-999}"'));
  const adopt = readFileSync(new URL("../../scripts/adopt/adopt.mjs", import.meta.url), "utf8");
  assert.ok(!adopt.includes('getent", "group", "docker"'),
    "adoption must stat the socket, not look up a group name");
  assert.ok(adopt.includes("dockerSocketGidFromStat(statSync(socketPath))"));
});

test("update-run helpers: envelope, session, operation, stdin token", () => {
  assert.deepEqual(unwrapRpc({result:{ok:true,data:{a:1}}}),{a:1});
  assert.throws(()=>unwrapRpc({result:{ok:false,error:{message:"no"}}}),/no/);
  assert.equal(sessionFromLogin({sessionId:"s1"}),"s1");
  assert.throws(()=>sessionFromLogin({mfaRequired:true,pendingSessionId:"p"}),/MFA/);
  assert.deepEqual(operationFromStatus({operation:{operationId:"op",candidateCommit:COMMIT,state:"verifying"}}),
    {operationId:"op",candidateCommit:COMMIT,state:"verifying"});
  const args=sidecarExecArgs("updater-1","/approval");
  assert.ok(!args.join(" ").includes("sessionToken"));
  assert.equal(args[args.length-1],"/approval");
  assert.ok(isBootstrapWitnessFailure("peercred helper exit 1: engine.sock ENOENT"));
  assert.ok(!isBootstrapWitnessFailure("approver lacks update:admin"));
});

test("update-run checks first and supersedes stale verifying operation", () => {
  const stale = { operationId: "op-stale", candidateCommit: OTHER, state: "verifying" };
  const check = { checked: true, available: true, currentCommit: COMMIT, candidateCommit: "c".repeat(40) };
  // Live 2026-12-07: stale 567acc3 op reused after origin moved.
  const d = decideUpdateRun(check, stale);
  assert.equal(d.action, "prepare");
  assert.equal(d.candidateCommit, check.candidateCommit);
  assert.equal(d.staleOperation, stale);
  // Exact candidate match reuses; no re-prepare churn.
  assert.equal(decideUpdateRun(check,
    { operationId: "op", candidateCommit: check.candidateCommit, state: "verifying" }).action, "reuse");
  // No operation / non-verifying operation prepares fresh.
  assert.equal(decideUpdateRun(check, null).action, "prepare");
  assert.equal(decideUpdateRun(check,
    { operationId: "op", candidateCommit: check.candidateCommit, state: "failed" }).action, "prepare");
  // Up to date wins over a stale verifying operation.
  assert.equal(decideUpdateRun(
    { checked: true, available: false, currentCommit: COMMIT, candidateCommit: COMMIT }, stale).action, "none");
  // Failed check never falls back to the stale operation.
  const err = decideUpdateRun({ checked: false, available: false, reason: "remote unreachable" }, stale);
  assert.equal(err.action, "error");
  assert.match(err.reason, /remote unreachable/);
});

test("bootstrap promotion force-recreates exact candidate image", async () => {
  const { readFileSync } = await import("node:fs");
  // Retagging :current alone restarts old container/image (live timeout).
  assert.deepEqual(bootstrapUpArgs(), ["up","-d","--no-build","--force-recreate","molecule-web"]);
  const env=bootstrapComposeEnv({MOLECULE_IMAGE:"molecule-web:old",MOLECULE_START_MAINTENANCE:"1",DOCKER_CLI_SHA256:"x",PATH:"/bin"},"molecule-web:abc123");
  assert.equal(env.MOLECULE_IMAGE,"molecule-web:abc123");
  assert.equal(env.MOLECULE_START_MAINTENANCE,"");
  assert.equal(env.DOCKER_CLI_SHA256,undefined);
  const adopt=readFileSync(new URL("../../scripts/adopt/adopt.mjs",import.meta.url),"utf8");
  assert.ok(adopt.includes("runStreamed"),"build/compose output streamed live");
  assert.ok(adopt.includes('captureLogs("candidate failure (before rollback)")'));
  assert.ok(adopt.includes("health +${elapsed}s"),"health poll progress printed");
});

test("gated login after re-attestation promotes newer HEAD, never loops", () => {
  // Live 2026-12-07: attestationSeq 2 absent/schema30/promoted, login
  // still gated — running 72aff1f predates the instance-binding fix.
  const gated = "MAINTENANCE_MODE: The engine is gated for a self-update (durable gate set); 'auth.login' is refused";
  assert.ok(isGatedLoginError(gated));
  assert.deepEqual(
    gatedRecoveryDecision({ loginError: gated, headCommit: OTHER, promotedCandidate: COMMIT }),
    { action: "manual-promote", candidateCommit: OTHER });
  // HEAD == running candidate: nothing newer to promote; surface, don't loop.
  const same = gatedRecoveryDecision({ loginError: gated, headCommit: COMMIT, promotedCandidate: COMMIT });
  assert.equal(same.action, "error");
  assert.match(same.reason, /pull a newer main/);
  // Non-gated login failure is not a recovery trigger.
  assert.equal(gatedRecoveryDecision(
    { loginError: "invalid credentials", headCommit: OTHER, promotedCandidate: COMMIT }).action, "error");
});

test("host .env write preserves owner, group 10003 mode 0640 or host-readable", () => {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "adopt-env-"));
  const envPath = path.join(dir, ".env");
  fs.writeFileSync(envPath, "PORT=7689\n");
  try { fs.chownSync(envPath, 1000, 1000); } catch { /* non-root test host */ }
  const before = fs.statSync(envPath);
  const r = writeEnvPreservingOwnership(envPath, "PORT=7689\nMOLECULE_IMAGE=x\n");
  const st = fs.statSync(envPath);
  assert.equal(st.uid, before.uid, "existing owner preserved");
  if (r.fallback === null) {
    assert.equal(st.gid, 10003);
    assert.equal(st.mode & 0o777, 0o640);
  } else {
    assert.ok((st.mode & 0o444) !== 0, "host-readable fallback");
  }
  const block = String(updaterServiceBlock({ projectDir: "/p", sentinelDir: "/s" }));
  assert.match(block, /cap_add: \["SETUID", "SETGID", "CHOWN"\]/,
    "entrypoint drop + ambient CHOWN to preserve .env owner");
  assert.doesNotMatch(block, /user: "10003:10003"/,
    "non-root user pin clears effective CHOWN (live e0168488)");
});
