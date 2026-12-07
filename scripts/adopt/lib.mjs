// Pure, unit-testable adoption logic for the Docker updater adapter
// (issue #35 Phase 2, plan D1/D10/Testing).
//
// Everything in this file is deterministic and side-effect free except
// canonicalPathCheck() (stats only) and writeEnvPreservingOwnership()
// (the one .env write both host tools share). The operator CLI in adopt.mjs
// owns all Docker/Compose invocation (argv arrays only, never shell
// strings). Node stdlib only — same rule as scripts/web-server.mjs and
// the sidecar.

import { createCipheriv, createDecipheriv, createHash, randomBytes, scryptSync, timingSafeEqual } from "node:crypto";
import { chmodSync, chownSync, existsSync, lstatSync, statSync, writeFileSync } from "node:fs";
import { isAbsolute, join, parse, sep } from "node:path";

// ---------------------------------------------------------------------------
// Constants (plan D1 mount inventory, D2 identity model)
// ---------------------------------------------------------------------------

export const CANONICAL_REMOTE = "https://github.com/singhdeepaks2293/molecule.git";
export const APP_SERVICE = "molecule-web";
export const UPDATER_SERVICE = "molecule-updater";
export const APP_IMAGE_REPO = "molecule-web";
export const HELPER_IMAGE_TAG = "molecule-helper:bundled";
export const UID_WEB = 10001;
export const UID_ENGINE = 10002;
export const GID_RPC = 10003;
export const UID_UPDATER = 10003; // sidecar runs as 10003:10003 (molecule-rpc)

export const VOLUMES = Object.freeze({
  data: "molecule-data",
  repo: "molecule-repo",
  keys: "molecule-updater-keys",
  journal: "molecule-updater-journal",
  backups: "molecule-updater-backups",
  control: "molecule-updater-control",
  build: "molecule-updater-build",
  rpc: "molecule-updater-rpc",
});

// Volumes adoption creates and seeds itself (docker run -v ...)
// BEFORE the first Compose recreate. They carry no Compose labels,
// so a plain top-level declaration made every `compose up` warn
// "already exists but was not created by Docker Compose" (live
// #35). They are declared external with the explicit
// project-prefixed name adoption seeded; Compose uses them but
// never creates/removes them (down -v leaves them). Fresh
// non-adoption installs must create them once before first `up`
// (docker-compose.web.yml header); data/backups/build/rpc are
// Compose-created and stay plain.
export const EXTERNAL_VOLUMES = Object.freeze([
  VOLUMES.repo, VOLUMES.keys, VOLUMES.journal, VOLUMES.control,
]);

/** Top-level Compose declaration lines for one logical volume. */
export function volumeDeclarationLines(name) {
  if (!EXTERNAL_VOLUMES.includes(name)) return [`  ${name}:`];
  return [
    `  ${name}:`,
    `    external: true`,
    `    name: "\${COMPOSE_PROJECT_NAME:-molecule}_${name}"`,
  ];
}

// Known data-volume files (plan D2 entrypoint contract). Adoption's
// ownership migration chowns ONLY these; anything else is reported as
// unknown and never recursed into silently.
export const KNOWN_DATA_FILES = Object.freeze([
  "molecule.db",
  "molecule.db-wal",
  "molecule.db-shm",
  "dek.key",
]);
// Directories the engine is known to create under the data dir. Kept
// deliberately short: an unlisted directory is "unknown", reported to
// the operator, not silently chowned.
export const KNOWN_DATA_DIRS = Object.freeze(["evidence", "relay", "logs"]);

// ---------------------------------------------------------------------------
// Small helpers
// ---------------------------------------------------------------------------

export function sha256Hex(data) {
  return createHash("sha256").update(data).digest("hex");
}

export function isCommit(value) {
  return typeof value === "string" && /^[0-9a-f]{40}$/.test(value);
}

export function commit12(commit) {
  if (!isCommit(commit)) throw new Error(`not a full 40-hex commit: ${commit}`);
  return commit.slice(0, 12);
}

/** Tags adoption creates for the running image (plan D10 step 2). */
export function adoptionTags(commit) {
  return [
    `${APP_IMAGE_REPO}:${commit12(commit)}`,
    `${APP_IMAGE_REPO}:current`,
    `${APP_IMAGE_REPO}:previous`,
  ];
}

export function isImageId(value) {
  return typeof value === "string" && /^sha256:[0-9a-f]{64}$/.test(value);
}

/**
 * Parse engine `--db-schema-version` stdout. The engine prints one
 * JSON line: {"ok":true,"schemaVersion":<int>} (or {"ok":false,...}
 * on error) — NOT a bare integer (found live, #35: parseInt of the
 * JSON yielded NaN, schemaVersion null reached internal-init and
 * attestation validation refused it). A bare integer is also accepted
 * for tolerance. Returns a non-negative safe integer or null.
 */
export function parseDbSchemaVersionOutput(stdout) {
  const lines = String(stdout ?? "").split("\n").map((l) => l.trim()).filter(Boolean);
  const last = lines[lines.length - 1];
  if (!last) return null;
  if (/^\d+$/.test(last)) {
    const n = Number(last);
    return Number.isSafeInteger(n) ? n : null;
  }
  try {
    const parsed = JSON.parse(last);
    if (parsed?.ok === false) return null;
    const v = parsed?.schemaVersion ?? parsed?.version;
    return Number.isSafeInteger(v) && v >= 0 ? v : null;
  } catch {
    return null;
  }
}

/**
 * Shell script for the repo-volume seed one-off (positional params:
 * $1 = remote, $2 = anchor commit; values never interpolated).
 * Resume-idempotent: a volume already seeded at the anchor commit
 * with a clean tree is accepted (adoption reruns after a later-step
 * failure must not require manual volume clearing); seeded at a
 * different commit or dirty refuses. Prints HEAD on success.
 */
export function seedRepoScript() {
  return [
    "set -eu",
    // Volume root is root-owned, the container runs as the sidecar
    // UID: without safe.directory git refuses the seeded repo as
    // dubious ownership on checkout/status (found live, #35).
    "git config --global --add safe.directory /repo",
    'if [ -e /repo/.git ]; then',
    '  head="$(git -C /repo rev-parse HEAD)"',
    '  if [ "$head" != "$2" ]; then',
    '    echo "repo volume already seeded at $head, not anchor $2; refusing" >&2; exit 4',
    "  fi",
    '  if [ -n "$(git -C /repo status --porcelain)" ]; then',
    '    echo "repo volume seeded at anchor but dirty; refusing" >&2; exit 5',
    "  fi",
    '  echo "$head"; exit 0',
    "fi",
    'git clone --quiet "$1" /repo',
    // Shared checkout: engine (10002, group molecule-rpc) fetches,
    // sidecar (10003) advances. Group-writable .git or engine
    // fetch / sidecar checkout dies on permissions (live #35).
    'git -C /repo config core.sharedRepository group',
    'chmod -R g+rwX /repo/.git',
    'git -C /repo checkout --quiet "$2"',
    'test -z "$(git -C /repo status --porcelain)"',
    "git -C /repo rev-parse HEAD",
  ].join("\n");
}

// ---------------------------------------------------------------------------
// Evidence tiers (plan D10 step 1, v0.5 H-04)
// ---------------------------------------------------------------------------

/**
 * Classify deployed-truth evidence. Never promotes a declaration to
 * verified provenance.
 *
 * input: {
 *   labelRevision: string|null,       // org.opencontainers.image.revision
 *   independentRevision: string|null, // server clone HEAD / build record
 *   declaredCommit: string|null,      // operator declaration
 *   commitOnCanonicalMain: boolean|null, // null = not checked / unknown
 *   imageId: string|null,             // exact sha256: id
 *   freshBuildFromDeclared: boolean,  // Tier 2: rebuild + redeploy declared
 *   tier3Attested: boolean,           // operator explicitly attests Tier 3
 * }
 * Returns { tier: 1|2|3|null, baselineUnverified, anchorCommit,
 *           reasons: [], refusals: [] }.
 * tier null means adoption must stop.
 */
export function classifyEvidence(input) {
  const reasons = [];
  const refusals = [];
  const {
    labelRevision = null,
    independentRevision = null,
    declaredCommit = null,
    commitOnCanonicalMain = null,
    imageId = null,
    freshBuildFromDeclared = false,
    tier3Attested = false,
  } = input ?? {};

  for (const [name, value] of [
    ["labelRevision", labelRevision],
    ["independentRevision", independentRevision],
    ["declaredCommit", declaredCommit],
  ]) {
    if (value !== null && !isCommit(value)) {
      refusals.push(`${name} is not a full 40-hex commit: ${value}`);
    }
  }
  if (refusals.length) return { tier: null, baselineUnverified: false, anchorCommit: null, reasons, refusals };

  if (!isImageId(imageId)) {
    refusals.push("exact image ID (sha256:<64 hex>) is required; a tag is not identity");
  }

  // Tier 1: label present and agreeing with an independent source.
  if (labelRevision && independentRevision) {
    if (labelRevision === independentRevision) {
      if (declaredCommit && declaredCommit !== labelRevision) {
        refusals.push(`declared commit ${declaredCommit} disagrees with label/independent revision ${labelRevision}`);
        return { tier: null, baselineUnverified: false, anchorCommit: null, reasons, refusals };
      }
      if (refusals.length) return { tier: null, baselineUnverified: false, anchorCommit: null, reasons, refusals };
      reasons.push("image revision label agrees with an independent source");
      return { tier: 1, baselineUnverified: false, anchorCommit: labelRevision, reasons, refusals };
    }
    refusals.push(`label revision ${labelRevision} disagrees with independent revision ${independentRevision}; sources disagree, adoption stops`);
    return { tier: null, baselineUnverified: false, anchorCommit: null, reasons, refusals };
  }
  if (labelRevision && declaredCommit && labelRevision !== declaredCommit) {
    refusals.push(`label revision ${labelRevision} disagrees with declared commit ${declaredCommit}`);
    return { tier: null, baselineUnverified: false, anchorCommit: null, reasons, refusals };
  }

  // Tiers 2 and 3 both anchor on a declared commit that must exist on
  // canonical main. Unknown is not "yes".
  if (!declaredCommit) {
    refusals.push("no Tier 1 evidence and no declared commit; adoption never guesses");
    return { tier: null, baselineUnverified: false, anchorCommit: null, reasons, refusals };
  }
  if (commitOnCanonicalMain !== true) {
    refusals.push(
      commitOnCanonicalMain === false
        ? `declared commit ${declaredCommit} is not on canonical main`
        : `declared commit ${declaredCommit} has not been verified against canonical main`,
    );
    return { tier: null, baselineUnverified: false, anchorCommit: null, reasons, refusals };
  }
  if (refusals.length) return { tier: null, baselineUnverified: false, anchorCommit: null, reasons, refusals };

  if (freshBuildFromDeclared) {
    reasons.push("fresh image built from declared commit on canonical main; baseline verified by construction after redeploy");
    return { tier: 2, baselineUnverified: false, anchorCommit: declaredCommit, reasons, refusals };
  }
  if (tier3Attested) {
    reasons.push("operator attested unverified baseline; permanent baseline-unverified flag applies");
    return { tier: 3, baselineUnverified: true, anchorCommit: declaredCommit, reasons, refusals };
  }
  refusals.push("Tier 3 requires explicit operator attestation (--attest-unverified-baseline); Tier 2 requires --fresh-build");
  return { tier: null, baselineUnverified: false, anchorCommit: null, reasons, refusals };
}

// ---------------------------------------------------------------------------
// Re-adoption refusal (plan D10 step 4)
// ---------------------------------------------------------------------------

/**
 * Any pre-existing adoption evidence means this is re-adoption /
 * recovery, never fresh-install initialization.
 * evidence: { marker, journal, keys, gate, attestation } booleans.
 */
export function detectExistingAdoption(evidence) {
  const present = Object.entries(evidence ?? {})
    .filter(([, v]) => v === true)
    .map(([k]) => k);
  const resume = assessResumeEvidence(evidence);
  return {
    present,
    refuseFresh: present.length > 0,
    resumable: resume.resumable,
    message: present.length
      ? `existing adoption evidence present (${present.join(", ")}): this is re-adoption/recovery, ` +
        "never fresh adoption. " +
        (resume.resumable
          ? "Evidence is complete (marker+attestation+journal+keys, no gate): if a later " +
            "adoption step failed (backup verification, mirror proof, recreate), resume " +
            "with `adopt --resume` — it reuses the existing keys/bundle/passphrase and " +
            "never regenerates them. "
          : "") +
        "Follow docs/docker-updater-recovery.md; do not re-run fresh adoption over it."
      : "no existing adoption evidence found",
  };
}

/**
 * Resume assessment (D10): adoption may resume at the post-key steps
 * (compose/env, backup verification, mirror proof, record, recreate)
 * only when Step 4 completed in full — marker, first attestation,
 * journal and keys all present — and no update gate is set (a gate
 * means an operation state machine owns the deployment, which is
 * recovery, not adoption resume). Partial evidence is never resumed
 * over and never silently cleared.
 */
export function assessResumeEvidence(evidence) {
  const required = ["marker", "attestation", "journal", "keys"];
  const missing = required.filter((k) => evidence?.[k] !== true);
  const blockers = evidence?.gate === true
    ? ["update gate present: an operation may be in flight; this is recovery, not adoption resume"]
    : [];
  return { resumable: missing.length === 0 && blockers.length === 0, missing, blockers };
}

// ---------------------------------------------------------------------------
// Path mirroring + sentinel (plan D1 Q-1, D10 step 7)
// ---------------------------------------------------------------------------

/**
 * Canonicalize-check a host path for bind-mount mirroring: must be
 * absolute and no component may be a symlink. Returns
 * { ok, path, problems[] }. Stats only; does not resolve symlinks away
 * (a symlinked component is a refusal, not something to paper over).
 */
export function canonicalPathCheck(path, lstat = lstatSync) {
  const problems = [];
  if (!path || !isAbsolute(path)) {
    return { ok: false, path, problems: [`path is not absolute: ${path}`] };
  }
  const root = parse(path).root;
  const parts = path.slice(root.length).split(sep).filter(Boolean);
  let cur = root;
  for (const part of parts) {
    cur = cur === root ? root + part : `${cur}${sep}${part}`;
    let st;
    try {
      st = lstat(cur);
    } catch (err) {
      problems.push(`cannot stat ${cur}: ${err.code ?? err.message}`);
      break;
    }
    if (st.isSymbolicLink()) problems.push(`path component is a symlink: ${cur}`);
  }
  return { ok: problems.length === 0, path, problems };
}

export const COMPOSE_BASE_FILE = "docker-compose.web.yml";
export const COMPOSE_OVERRIDE_FILE = "docker-compose.override.yml";

/**
 * The exact -f list every compose invocation must use. Passing an
 * explicit `-f docker-compose.web.yml` disables Compose's automatic
 * override loading, so an operator docker-compose.override.yml (e.g.
 * the 7689 port publish) would silently vanish from renders,
 * recreates and updates unless it is listed explicitly after the
 * base file. `exists` is injectable for tests.
 */
export function composeFileList(projectDir, { composeFile = null, exists = null } = {}) {
  const check = exists ?? ((p) => { try { lstatSync(p); return true; } catch { return false; } });
  const files = [composeFile ?? join(projectDir, COMPOSE_BASE_FILE)];
  const override = join(projectDir, COMPOSE_OVERRIDE_FILE);
  if (override !== files[0] && check(override)) files.push(override);
  return files;
}

/**
 * Environment variables that must never leak from the operator's
 * shell into a compose render/recreate: they are build-time or
 * .env-managed values. A shell-exported DOCKER_CLI_SHA256 /
 * COMPOSE_CLI_SHA256 (exported for the sidecar build) or an empty
 * MOLECULE_COMMIT otherwise renders differently host vs sidecar and
 * breaks the mirror proof — and on recreate would silently win over
 * the project .env. The sidecar one-off gets no shell env at all;
 * the host render gets process.env minus these, so both sides read
 * the same project .env.
 */
export const COMPOSE_ENV_SCRUB = Object.freeze([
  "DOCKER_CLI_SHA256", "COMPOSE_CLI_SHA256", "MOLECULE_COMMIT",
  "MOLECULE_IMAGE", "MOLECULE_PROJECT_DIR", "MOLECULE_SENTINEL_DIR",
  "MOLECULE_HELPER_IMAGE_ID", "MOLECULE_COMPOSE_FILES",
  "DOCKER_SOCKET_GID", "MOLECULE_START_MAINTENANCE",
]);

export function scrubComposeEnv(env) {
  const out = { ...env };
  for (const k of COMPOSE_ENV_SCRUB) delete out[k];
  return out;
}

/**
 * Semantic canonicalization of `docker compose config --format json`
 * output. Host Compose (v5.x) and the pinned sidecar Compose (v2.32)
 * render the same project with different key order, `bind: {}` vs
 * `bind: {create_host_path: true}` (the default, spelled out), and
 * empty-string build args present vs absent — raw-text hashing calls
 * that a mismatch. Canonical form: recursively sorted keys, null
 * values dropped, bind.create_host_path dropped when true (default)
 * and an emptied bind object dropped, empty-string build args
 * dropped (and an emptied args object dropped).
 */
export function canonicalizeRenderedConfig(value, key = null) {
  if (Array.isArray(value)) return value.map((v) => canonicalizeRenderedConfig(v));
  if (value === null || typeof value !== "object") return value;
  const out = {};
  for (const k of Object.keys(value).sort()) {
    let v = value[k];
    if (v === null || v === undefined) continue;
    if (k === "bind" && typeof v === "object" && !Array.isArray(v)) {
      v = { ...v };
      if (v.create_host_path === true) delete v.create_host_path;
      if (Object.keys(v).length === 0) continue;
    }
    if (k === "args" && typeof v === "object" && !Array.isArray(v)) {
      v = Object.fromEntries(Object.entries(v).filter(([, av]) => av !== ""));
      if (Object.keys(v).length === 0) continue;
    }
    out[k] = canonicalizeRenderedConfig(v, k);
  }
  return out;
}

/** Canonical JSON string for a rendered config, or null if unparseable. */
export function canonicalRenderedConfigText(text) {
  try {
    const parsed = JSON.parse(text);
    if (parsed === null || typeof parsed !== "object") return null;
    return JSON.stringify(canonicalizeRenderedConfig(parsed));
  } catch { return null; }
}

/**
 * Compare host-rendered vs sidecar-rendered `docker compose config
 * --format json` semantically (see canonicalizeRenderedConfig).
 * Unparseable output never matches: adoption fails closed.
 */
export function renderedConfigMirror(hostText, sidecarText) {
  const hostCanon = canonicalRenderedConfigText(hostText ?? "");
  const sidecarCanon = canonicalRenderedConfigText(sidecarText ?? "");
  const hostHash = sha256Hex(hostCanon ?? hostText ?? "");
  const sidecarHash = sha256Hex(sidecarCanon ?? sidecarText ?? "");
  return {
    hostHash,
    sidecarHash,
    canonical: hostCanon !== null && sidecarCanon !== null,
    match: hostCanon !== null && hostCanon === sidecarCanon,
  };
}

/**
 * Sentinel assessment (empty dir on the daemon data-root filesystem).
 * Where daemon-filesystem residence cannot be shown, disk preflight is
 * recorded unavailable — never measured on the wrong filesystem.
 */
export function sentinelAssessment({ exists, isDirectory, entryCount, device, daemonDevice }) {
  const problems = [];
  if (!exists) problems.push("sentinel directory does not exist (operator creates it, plan D10 step 5)");
  else if (!isDirectory) problems.push("sentinel path is not a directory");
  else if (entryCount > 0) problems.push(`sentinel directory is not empty (${entryCount} entries)`);
  const onDaemonFilesystem =
    device != null && daemonDevice != null ? String(device) === String(daemonDevice) : null;
  return {
    ok: problems.length === 0,
    problems,
    device: device ?? null,
    daemonDevice: daemonDevice ?? null,
    onDaemonFilesystem,
    diskPreflightAvailable: problems.length === 0 && onDaemonFilesystem === true,
    note:
      onDaemonFilesystem === null
        ? "daemon filesystem device identity not established (Docker Desktop / remote daemon?): disk preflight recorded unavailable, updates refuse at preflight rather than measuring the wrong filesystem"
        : onDaemonFilesystem
          ? "sentinel device matches daemon data-root device"
          : "sentinel is NOT on the daemon data-root filesystem: disk preflight unavailable",
  };
}

// ---------------------------------------------------------------------------
// Data-volume inventory / ownership (plan D2 correction 2, D10)
// ---------------------------------------------------------------------------

export function classifyDataInventory(entries) {
  const known = [];
  const unknown = [];
  for (const entry of entries ?? []) {
    const rel = String(entry.path ?? "").replace(/^\.\//, "").replace(/^\//, "");
    const top = rel.split("/")[0];
    const isKnown =
      KNOWN_DATA_FILES.includes(rel) ||
      (entry.type === "dir" && KNOWN_DATA_DIRS.includes(rel)) ||
      KNOWN_DATA_DIRS.includes(top);
    (isKnown ? known : unknown).push({ ...entry, path: rel });
  }
  return { known, unknown };
}

/**
 * Ownership migration plan: known files -> engine UID 0600, data dir
 * itself (".") 0700 engine-owned. The root entry is essential, not
 * cosmetic: a legacy root-owned 0700 volume root blocks the helper /
 * engine UID from even traversing to the chowned files inside.
 * Unknown files are reported, never chowned.
 */
export function ownershipPlan(entries) {
  const { known, unknown } = classifyDataInventory(entries);
  return {
    chown: [
      { path: ".", uid: UID_ENGINE, gid: UID_ENGINE, mode: "0700" },
      ...known
        .filter((e) => KNOWN_DATA_FILES.includes(e.path))
        .map((e) => ({ path: e.path, uid: UID_ENGINE, gid: UID_ENGINE, mode: "0600" })),
    ],
    reportUnknown: unknown.map((e) => e.path),
    refuseApply: unknown.length > 0,
    note: unknown.length
      ? "unknown files present: reported, not chowned; --apply requires --acknowledge-unknown after operator review"
      : "all entries are known Molecule files",
  };
}

/**
 * Docker argv for ownership enumeration. Runs as root (0:0) on
 * purpose: a legacy deployment's data volume is root-owned 0700, so
 * the helper image's engine UID (10002) cannot even traverse /data to
 * list it — the chicken-and-egg that blocked live adoption. Operator
 * Docker access is already root-equivalent; the run stays read-only
 * in every other respect (volume :ro, --read-only rootfs, no network,
 * all capabilities dropped, no-new-privileges). Root as owner of the
 * 0700 legacy tree needs no DAC_OVERRIDE for find to traverse it.
 */
export function ownershipEnumerateArgs(dataVolume, helperImage) {
  return ["docker", "run", "--rm", "--network", "none", "--read-only",
    "--cap-drop", "ALL", "--security-opt", "no-new-privileges",
    "--user", "0:0",
    "-v", `${dataVolume}:/data:ro`, "--entrypoint", "find", helperImage,
    "/data", "-mindepth", "1", "-printf", "%y %p\n"];
}

/**
 * Docker argv for one ownership-apply step (chown or chmod of a
 * single known path, or "." for the volume root). Root one-off:
 * chowning root-owned legacy files to the engine UID needs
 * CAP_CHOWN, so capabilities are NOT dropped here; no network and
 * no-new-privileges still apply, and only allowlisted known paths
 * from ownershipPlan() are ever passed in.
 */
export function ownershipApplyArgs(dataVolume, helperImage, item, tool) {
  const value = tool === "chown" ? `${item.uid}:${item.gid}` : item.mode;
  return ["docker", "run", "--rm", "--network", "none",
    "--security-opt", "no-new-privileges", "--user", "0:0",
    "-v", `${dataVolume}:/data`, "--entrypoint", tool, helperImage,
    value, item.path === "." ? "/data" : `/data/${item.path}`];
}

/**
 * If a database-evidence read failed on permissions (legacy
 * root-owned volume, helper UID cannot open molecule.db), the error
 * must point at the ownership step instead of leaving the operator
 * to guess. Returns "" for unrelated failures.
 */
export function dbEvidenceOwnershipHint(...texts) {
  const joined = texts.filter(Boolean).join("\n");
  if (!/permission denied|unable to open database file/i.test(joined)) return "";
  return " This looks like a legacy root-owned data volume the helper UID cannot read: " +
    "run `adopt.mjs ownership --project-dir <dir>` to enumerate it, review the " +
    "known/unknown list, then `adopt.mjs ownership --project-dir <dir> --apply` " +
    "(chowns the data dir itself 0700 and known files 0600 to the engine UID; " +
    "unknown files are never chowned), and re-run adopt.";
}

/**
 * Verify a backup inventory against a manifest of {path, size, sha256}.
 * Two separate claims (plan D10 step 6): this proves the file
 * inventory; database integrity and dek correspondence are separate
 * checks in adopt.mjs and are never implied by this one.
 */
export function verifyInventory(actualEntries, manifestEntries) {
  const problems = [];
  const actual = new Map((actualEntries ?? []).map((e) => [e.path, e]));
  const manifest = new Map((manifestEntries ?? []).map((e) => [e.path, e]));
  for (const [path, want] of manifest) {
    const got = actual.get(path);
    if (!got) { problems.push(`missing from backup: ${path}`); continue; }
    if (want.size != null && got.size !== want.size) problems.push(`size mismatch ${path}: manifest ${want.size}, actual ${got.size}`);
    if (want.sha256 && got.sha256 !== want.sha256) problems.push(`sha256 mismatch ${path}`);
  }
  for (const path of actual.keys()) {
    if (!manifest.has(path)) problems.push(`present in backup but not in manifest: ${path}`);
  }
  const dekPresent = actual.has("dek.key");
  const dbPresent = actual.has("molecule.db");
  if (!dbPresent) problems.push("molecule.db missing from backup");
  if (!dekPresent) problems.push("dek.key missing from backup (encrypted secrets would be unrecoverable)");
  return { ok: problems.length === 0, problems, dekPresent, dbPresent };
}

/**
 * Backup-verification scratch runs (D10 step 6). The backup directory
 * is operator-owned (typically 0700, files 0600), so the helper
 * image's engine UID (10002) cannot traverse a bind mount of it —
 * and root with all capabilities dropped cannot either (root is not
 * the owner, so other-bits apply). The working shape: copy
 * db+wal+shm+dek to a host scratch dir, chown the copy to the engine
 * UID via root one-offs (CAP_CHOWN only), then run sqlite3 / the
 * engine as the engine UID against the disposable copy. The backup
 * itself is never mounted into a container and never modified; WAL
 * recovery/checkpointing happens on the copy, which is what makes
 * the integrity claim cover the WAL contents too.
 */

/** The only files ever copied into the backup-verification scratch
 * dir (wal/shm may be absent from the backup; db+dek are required
 * by verifyInventory). Single source for the copy loop and for the
 * explicit-path scratch chown below. */
export const BACKUP_SCRATCH_FILES = Object.freeze([
  "molecule.db", "molecule.db-wal", "molecule.db-shm", "dek.key",
]);
function backupScratchBase(scratchDir) {
  return ["docker", "run", "--rm", "--network", "none", "--read-only",
    "--cap-drop", "ALL", "--security-opt", "no-new-privileges",
    "--tmpfs", "/tmp", "-v", `${scratchDir}:/scratch`];
}

/**
 * Root one-off chowns of the scratch copy (to the engine UID, or
 * back to the operator for cleanup), as a SEQUENCE of docker argv
 * arrays to run in order. CAP_CHOWN is the only capability added —
 * deliberately no DAC_OVERRIDE, which is why this cannot be a
 * single `chown -R /scratch`: recursion must READ the directory to
 * enumerate it, and cap-dropped root is not the owner of the 0700
 * operator-owned scratch dir, so other-bits (none) apply and the
 * live run failed with "cannot read directory /scratch: Permission
 * denied". Chowning the explicit files first fails too: resolving
 * /scratch/<file> needs search (x) on /scratch, which root likewise
 * lacks. The explicit sequence that works with CAP_CHOWN alone:
 *   1. chown 0:0 /scratch        — resolving /scratch needs only x
 *      on /, and CAP_CHOWN permits the ownership change; root now
 *      OWNS the 0700 dir, so owner rwx applies to the next step.
 *   2. chown uid:gid /scratch/<each known file> — explicit paths,
 *      no directory read.
 *   3. chown uid:gid /scratch    — hand the dir itself over last,
 *      so the target UID ends up owning dir (0700) and files (0600).
 * fileNames must be exactly the files present (the copy loop's
 * list): a missing operand makes chown exit non-zero. For cleanup
 * the caller passes every name sqlite/engine may have created and
 * ignores the status (missing operands error but the rest are
 * still chowned; step 3 still runs).
 */
export function backupScratchChownArgs(scratchDir, helperImage, uid, gid, fileNames = BACKUP_SCRATCH_FILES) {
  for (const name of fileNames) {
    if (typeof name !== "string" || !name || name.includes("/") || name === "." || name === "..") {
      throw new Error(`backup scratch file name must be a plain basename: ${name}`);
    }
  }
  const oneOff = (owner, paths) => ["docker", "run", "--rm", "--network", "none", "--read-only",
    "--cap-drop", "ALL", "--cap-add", "CHOWN",
    "--security-opt", "no-new-privileges", "--user", "0:0",
    "-v", `${scratchDir}:/scratch`, "--entrypoint", "chown", helperImage,
    owner, ...paths];
  const sequence = [oneOff("0:0", ["/scratch"])];
  if (fileNames.length) {
    sequence.push(oneOff(`${uid}:${gid}`, fileNames.map((name) => `/scratch/${name}`)));
  }
  sequence.push(oneOff(`${uid}:${gid}`, ["/scratch"]));
  return sequence;
}

/** sqlite3 integrity/foreign-key pragma against the scratch copy,
 * run as the helper's engine UID (the copy's owner after chown).
 * No -readonly: the copy is disposable and WAL recovery must be
 * allowed to write its -shm. Host sqlite3 is not required. */
export function backupScratchSqliteArgs(scratchDir, helperImage, pragma) {
  return [...backupScratchBase(scratchDir),
    "--entrypoint", "sqlite3", helperImage,
    "-batch", "-noheader", "/scratch/molecule.db", `PRAGMA ${pragma};`];
}

/** Engine --verify-db / --verify-dek against the scratch copy. */
export function backupScratchEngineArgs(scratchDir, helperImage, mode) {
  const arg = mode === "verify-dek" ? "/scratch" : "/scratch/molecule.db";
  return [...backupScratchBase(scratchDir), helperImage, `--${mode}`, arg];
}

/** Probe whether the engine exposes --verify-dek (never assumed). */
export function backupEngineHelpArgs(helperImage) {
  return ["docker", "run", "--rm", "--network", "none", "--read-only",
    "--cap-drop", "ALL", "--security-opt", "no-new-privileges",
    helperImage, "--help"];
}

/** dek.key format: 32 bytes hex-encoded (engine.rs load_dek). */
export function dekFormatCheck(text) {
  const trimmed = String(text ?? "").trim();
  const ok = /^[0-9a-fA-F]{64}$/.test(trimmed);
  return {
    ok,
    note: ok
      ? "dek.key parses as 32-byte hex (format only; correspondence to the database is a separate scratch check)"
      : "dek.key is not 64 hex characters; engine would refuse it as corrupt",
  };
}

// ---------------------------------------------------------------------------
// .env managed keys (plan D3: sidecar writes only two managed keys)
// ---------------------------------------------------------------------------

export const MANAGED_ENV_KEYS = Object.freeze(["MOLECULE_IMAGE", "MOLECULE_START_MAINTENANCE"]);

/**
 * Host-side .env write under the exact ownership contract the
 * sidecar honours (envfile.mjs): exact operator uid, group GID_RPC
 * (10003), mode 0640. No 0644 fallback: if the existing file is
 * owned by someone else (e.g. the sidecar) or chgrp is refused,
 * fail before writing and name the operator fix.
 */
export function writeEnvPreservingOwnership(envPath, text, { operatorUid = process.getuid?.() } = {}) {
  if (!Number.isSafeInteger(operatorUid) || operatorUid < 0 || operatorUid === UID_UPDATER) {
    throw new Error(`exact operator uid required to write .env (got ${operatorUid}); refusing 0644 fallback`);
  }
  const ownerUid = existsSync(envPath) ? statSync(envPath).uid : null;
  if (ownerUid !== null && ownerUid !== operatorUid) {
    throw new Error(
      `.env owner ${ownerUid} != exact operator uid ${operatorUid}; refusing to rewrite — fix first: sudo chown ${operatorUid}:${GID_RPC} ${envPath} && sudo chmod 0640 ${envPath}`);
  }
  writeFileSync(envPath, text);
  try {
    chownSync(envPath, operatorUid, GID_RPC);
    chmodSync(envPath, 0o640);
  } catch (e) {
    throw new Error(
      `cannot land exact .env ownership ${operatorUid}:${GID_RPC} 0640 (${e.message}); refusing 0644 fallback — fix first: sudo chown ${operatorUid}:${GID_RPC} ${envPath} && sudo chmod 0640 ${envPath}`);
  }
  const st = statSync(envPath);
  if (st.uid !== operatorUid || st.gid !== GID_RPC || (st.mode & 0o777) !== 0o640) {
    throw new Error(`.env ownership ${st.uid}:${st.gid} mode ${(st.mode & 0o777).toString(8)} != exact ${operatorUid}:${GID_RPC} 0640`);
  }
  return { uid: st.uid, gid: st.gid, mode: 0o640, fallback: null };
}

export function parseEnvManaged(text) {
  const values = {};
  for (const line of String(text ?? "").split(/\r?\n/)) {
    const m = line.match(/^\s*([A-Z_][A-Z0-9_]*)=(.*)$/);
    if (m && MANAGED_ENV_KEYS.includes(m[1])) values[m[1]] = m[2];
  }
  return values;
}

// ---------------------------------------------------------------------------
// Compose edits (plan D10 step 5) — line-based, refuse-on-ambiguity.
// No YAML parser exists in Node stdlib; this transform handles the
// known shape of docker-compose.web.yml and refuses (with warnings the
// operator must resolve by hand) anything it cannot place confidently.
// The operator applies the printed diff; --apply is explicit.
// ---------------------------------------------------------------------------

/**
 * Host Docker socket GID from the socket itself (stat, symlinks
 * followed by the caller). NEVER `getent group docker`: socket
 * ownership need not come from a group named "docker" — live kiri
 * host: socket gid 992, no docker group at all, so getent returned
 * nothing, DOCKER_SOCKET_GID was omitted, and the compose 999
 * default gave the sidecar EACCES on the socket. Returns null for
 * anything that is not a plausible gid; caller fails closed.
 */
export function dockerSocketGidFromStat(stat) {
  const gid = stat?.gid;
  return Number.isSafeInteger(gid) && gid >= 0 ? gid : null;
}

export function updaterServiceBlock({ projectDir, sentinelDir }) {
  return [
    `  ${UPDATER_SERVICE}:`,
    `    profiles: ["updater"]`,
    `    build:`,
    `      context: .`,
    `      dockerfile: Dockerfile.updater`,
    `      args:`,
    `        # Pinned CLI checksums are operator-supplied build args; the`,
    `        # build fails closed without them (see Dockerfile.updater).`,
    `        DOCKER_CLI_SHA256: "\${DOCKER_CLI_SHA256:?set from official Docker static release checksum}"`,
    `        COMPOSE_CLI_SHA256: "\${COMPOSE_CLI_SHA256:?set from official Compose release checksums}"`,
    `    image: molecule-updater:current`,
    `    init: true`,
    `    restart: unless-stopped`,
    `    read_only: true`,
    `    cap_drop: ["ALL"]`,
    `    # SETUID/SETGID: entrypoint root->10003 drop. CHOWN: ambient`,
    `    # after the drop, preserves exact operator .env ownership`,
    `    # (mode 0640, group 10003); never 0644. No user: pin —`,
    `    # cap_add with a non-root user clears effective caps on`,
    `    # exec (live e0168488 chown EPERM after gate+stop).`,
    `    cap_add: ["SETUID", "SETGID", "CHOWN"]`,
    `    security_opt: ["no-new-privileges:true"]`,
    `    # No published ports. Internal network only, shared with the app.`,
    `    networks: ["molecule-internal"]`,
    `    group_add:`,
    `      - "\${DOCKER_SOCKET_GID:?host docker socket group id}"`,
    `    tmpfs: ["/tmp"]`,
    `    environment:`,
    `      MOLECULE_UPDATER_HTTP_PORT: "8791"`,
    `      MOLECULE_ENGINE_RPC_SOCKET: "/rpc/engine.sock"`,
    `      MOLECULE_REPO_DIR: "/repo"`,
    `      MOLECULE_UPDATER_CONTROL_DIR: "/control"`,
    `      MOLECULE_UPDATER_KEYS_DIR: "/keys"`,
    `      MOLECULE_UPDATER_JOURNAL_DIR: "/journal"`,
    `      MOLECULE_UPDATER_BACKUPS_DIR: "/backups"`,
    `      MOLECULE_UPDATER_BUILD_DIR: "/build"`,
    `      MOLECULE_OPERATOR_UID: "\${MOLECULE_OPERATOR_UID:-}"`,
    `      MOLECULE_PROJECT_DIR: "${projectDir}"`,
    `      MOLECULE_DAEMON_SENTINEL_DIR: "\${MOLECULE_SENTINEL_DIR:-${sentinelDir}}",`,
    `      # Exact helper image ID, written by adoption after loading`,
    `      # /opt/helper.tar; empty until then, sidecar refuses runs.`,
    `      MOLECULE_COMPOSE_PROJECT: "\${COMPOSE_PROJECT_NAME:-molecule}"`,
    `      MOLECULE_DATA_VOLUME: "\${COMPOSE_PROJECT_NAME:-molecule}_molecule-data"`,
    `      MOLECULE_BACKUPS_VOLUME: "\${COMPOSE_PROJECT_NAME:-molecule}_molecule-updater-backups"`,
    `      MOLECULE_HELPER_IMAGE_ID: "\${MOLECULE_HELPER_IMAGE_ID:-}"`,
    `      # Exact -f list (base + operator override when present),`,
    `      # written to .env by adoption; explicit -f disables`,
    `      # Compose's automatic override loading.`,
    `      MOLECULE_COMPOSE_FILES: "\${MOLECULE_COMPOSE_FILES:-}"`,
    `    volumes:`,
    `      # ROOT-EQUIVALENT: Docker socket access can own the host. This`,
    `      # mount is the operator's explicit opt-in (plan D1). It exists`,
    `      # ONLY on this sidecar, never on the app container.`,
    `      - /var/run/docker.sock:/var/run/docker.sock`,
    `      - ${VOLUMES.keys}:/keys`,
    `      - ${VOLUMES.journal}:/journal`,
    `      - ${VOLUMES.backups}:/backups`,
    `      - ${VOLUMES.control}:/control`,
    `      - ${VOLUMES.build}:/build`,
    `      - ${VOLUMES.repo}:/repo`,
    `      - ${VOLUMES.rpc}:/rpc`,
    `      - ${VOLUMES.data}:/data:ro`,
    `      # Project directory bind-mounted at its identical host path`,
    `      # (path mirroring, plan D1 Q-1). Compose resolves relative`,
    `      # bind paths against this path on both sides.`,
    `      - ${projectDir}:${projectDir}`,
    `      # Empty sentinel dir on the daemon filesystem, read-only,`,
    `      # statvfs only (plan D1 correction 8). Mirrored at its host`,
    `      # path (same both sides) so MOLECULE_SENTINEL_DIR from .env`,
    `      # names the mount inside the sidecar too; a fixed /sentinel`,
    `      # target disagreed with the compose file + verify checks.`,
    `      - "\${MOLECULE_SENTINEL_DIR:-${sentinelDir}}:\${MOLECULE_SENTINEL_DIR:-${sentinelDir}}:ro"`,
    `    pids_limit: 256`,
    `    mem_limit: 1g`,
    `    cpus: 1.0`,
  ].join("\n");
}

const APP_ENV_LINES = [
  `      MOLECULE_START_MAINTENANCE: "\${MOLECULE_START_MAINTENANCE:-}"`,
  `      MOLECULE_REPO_DIR: "/repo"`,
  `      MOLECULE_CONTROL_DIR: "/control"`,
  `      MOLECULE_INTERNAL_RPC_SOCKET: "/rpc/engine.sock"`,
  `      MOLECULE_APP_RPC_SOCKET: "/run/molecule-app/app.sock"`,
  `      MOLECULE_UPDATER_URL: "http://molecule-updater:8791"`,
  `      MOLECULE_DEPLOYMENT_MODE: "docker-web"`,
];
const APP_VOLUME_LINES = [
  `      - ${VOLUMES.repo}:/repo`,
  `      - ${VOLUMES.control}:/control:ro`,
  `      - ${VOLUMES.rpc}:/rpc`,
];

export function transformCompose(text, { projectDir, sentinelDir } = {}) {
  const changes = [];
  const warnings = [];
  let lines = String(text).split("\n");
  const has = (re) => lines.some((l) => re.test(l));

  if (!projectDir || !sentinelDir) {
    warnings.push("projectDir and sentinelDir are required to render the updater service block");
    return { text, changes, warnings, alreadyApplied: false };
  }
  if (has(new RegExp(`^\\s{2}${UPDATER_SERVICE}:`))) {
    return { text, changes, warnings: ["updater service already present; refusing to transform an already-adopted compose file"], alreadyApplied: true };
  }

  // 1. image interpolation (first molecule-web image line).
  const imgIdx = lines.findIndex((l) => /^\s*image:\s*molecule-web:/.test(l));
  if (imgIdx >= 0) {
    const indent = lines[imgIdx].match(/^\s*/)[0];
    lines[imgIdx] = `${indent}image: \${MOLECULE_IMAGE:-molecule-web:current}`;
    changes.push("app image -> ${MOLECULE_IMAGE:-molecule-web:current}");
  } else if (has(/MOLECULE_IMAGE/)) {
    changes.push("app image already interpolated via MOLECULE_IMAGE");
  } else {
    warnings.push("no `image: molecule-web:...` line found; set image: ${MOLECULE_IMAGE:-molecule-web:current} by hand");
  }

  // 2. app environment additions after the first `environment:` that
  //    follows the app service line.
  const svcIdx = lines.findIndex((l) => new RegExp(`^\\s{2}${APP_SERVICE}:`).test(l));
  if (svcIdx < 0) warnings.push(`service ${APP_SERVICE} not found`);
  const envIdx = lines.findIndex((l, i) => i > svcIdx && /^\s{4}environment:\s*$/.test(l));
  if (envIdx >= 0 && !has(/MOLECULE_DEPLOYMENT_MODE/)) {
    lines.splice(envIdx + 1, 0, ...APP_ENV_LINES);
    changes.push("app environment: maintenance/repo/control/rpc/deployment-mode added");
  } else if (!has(/MOLECULE_DEPLOYMENT_MODE/)) {
    warnings.push("app environment: block not found in expected shape; add MOLECULE_* environment lines by hand");
  }

  // 3. app volumes after the molecule-data mount.
  const dataVolIdx = lines.findIndex((l) => new RegExp(`-\\s*${VOLUMES.data}:`).test(l));
  if (dataVolIdx >= 0 && !has(new RegExp(`-\\s*${VOLUMES.control}:`))) {
    lines.splice(dataVolIdx + 1, 0, ...APP_VOLUME_LINES);
    changes.push("app volumes: repo, control (ro), rpc added");
  } else if (!has(new RegExp(`-\\s*${VOLUMES.control}:`))) {
    warnings.push("molecule-data volume mount not found; add repo/control:ro/rpc volumes by hand");
  }

  // 4. app joins the internal network (insert after app volumes block:
  //    first line after dataVolIdx that is a 4-space key or dedent).
  if (!has(/molecule-internal/)) {
    let insertAt = -1;
    for (let i = Math.max(dataVolIdx, svcIdx) + 1; i < lines.length; i++) {
      if (/^\s{4}[a-z_]+:/.test(lines[i]) || /^\S/.test(lines[i])) { insertAt = i; break; }
    }
    if (insertAt >= 0) {
      lines.splice(insertAt, 0, `    networks:`, `      - molecule-internal`);
      changes.push("app networks: molecule-internal added");
    } else {
      warnings.push("could not place app networks block; add molecule-internal to the app service by hand");
    }
  }

  // 5. updater service: insert before top-level `volumes:`/`networks:`,
  //    else append under services at end of file.
  const block = updaterServiceBlock({ projectDir, sentinelDir }).split("\n");
  const topVolIdx = lines.findIndex((l) => /^volumes:\s*$/.test(l));
  const topNetIdx = lines.findIndex((l) => /^networks:\s*$/.test(l));
  const insertSvcAt = [topVolIdx, topNetIdx].filter((i) => i >= 0).sort((a, b) => a - b)[0];
  if (insertSvcAt != null) lines.splice(insertSvcAt, 0, ...block);
  else lines.push(...block);
  changes.push(`service ${UPDATER_SERVICE} added under profile "updater"`);

  // 6. top-level volumes + network declarations. Adoption-seeded
  // volumes are external with explicit names (EXTERNAL_VOLUMES);
  // a pre-existing bare declaration of one is upgraded in place,
  // an already-external one is left untouched.
  const volNames = [VOLUMES.repo, VOLUMES.keys, VOLUMES.journal, VOLUMES.backups, VOLUMES.control, VOLUMES.build, VOLUMES.rpc];
  const lines2 = lines;
  const volIdx = lines2.findIndex((l) => /^volumes:\s*$/.test(l));
  if (volIdx >= 0) {
    const missing = volNames.filter((v) => !lines2.some((l) => new RegExp(`^\\s{2}${v}:`).test(l)));
    if (missing.length) {
      lines2.splice(volIdx + 1, 0, ...missing.flatMap(volumeDeclarationLines));
      changes.push(`top-level volumes declared: ${missing.join(", ")} (external: ${missing.filter((v) => EXTERNAL_VOLUMES.includes(v)).join(", ") || "none"})`);
    }
    for (const v of EXTERNAL_VOLUMES) {
      const i = lines2.findIndex((l) => new RegExp(`^\\s{2}${v}:\\s*$`).test(l));
      if (i < 0) continue;
      const alreadyExternal = lines2.slice(i + 1, i + 4).some((l) => /^\s{4}external:\s*true\s*$/.test(l));
      const bare = lines2[i + 1] == null || /^\s*$/.test(lines2[i + 1]) || /^\s{0,2}\S/.test(lines2[i + 1]) || /^\s*#/.test(lines2[i + 1]);
      if (!alreadyExternal && !bare) {
        warnings.push(`volume ${v} declared with options; mark it external:true with explicit name by hand (adoption-created volume)`);
      } else if (!alreadyExternal) {
        lines2.splice(i + 1, 0, ...volumeDeclarationLines(v).slice(1));
        changes.push(`volume ${v} -> external with explicit project-prefixed name (adoption-created)`);
      }
    }
  } else {
    lines2.push("volumes:", ...volNames.flatMap(volumeDeclarationLines));
    changes.push("top-level volumes block added (repo/keys/journal/control external, adoption-created)");
  }
  if (!lines2.some((l) => /^networks:\s*$/.test(l))) {
    lines2.push("networks:", "  molecule-internal:", "    internal: true");
    changes.push("top-level network molecule-internal (internal: true) added");
  } else if (!lines2.some((l) => /^\s{2}molecule-internal:/.test(l))) {
    const netIdx = lines2.findIndex((l) => /^networks:\s*$/.test(l));
    lines2.splice(netIdx + 1, 0, "  molecule-internal:", "    internal: true");
    changes.push("network molecule-internal declared");
  }

  return { text: lines2.join("\n"), changes, warnings, alreadyApplied: false };
}

/** Minimal unified diff (LCS) for operator review of compose edits. */
export function unifiedDiff(oldText, newText, label = "docker-compose.web.yml") {
  const a = String(oldText).split("\n");
  const b = String(newText).split("\n");
  if (a.length > 4000 || b.length > 4000) return "(diff omitted: file too large; review the transformed file directly)";
  const dp = Array.from({ length: a.length + 1 }, () => new Uint32Array(b.length + 1));
  for (let i = a.length - 1; i >= 0; i--)
    for (let j = b.length - 1; j >= 0; j--)
      dp[i][j] = a[i] === b[j] ? dp[i + 1][j + 1] + 1 : Math.max(dp[i + 1][j], dp[i][j + 1]);
  const out = [`--- a/${label}`, `+++ b/${label}`];
  let i = 0, j = 0;
  while (i < a.length && j < b.length) {
    if (a[i] === b[j]) { i++; j++; }
    else if (dp[i + 1][j] >= dp[i][j + 1]) out.push(`-${a[i++]}`);
    else out.push(`+${b[j++]}`);
  }
  while (i < a.length) out.push(`-${a[i++]}`);
  while (j < b.length) out.push(`+${b[j++]}`);
  return out.join("\n");
}

// ---------------------------------------------------------------------------
// Privilege-boundary assessment (plan D10 step 8, Testing corrections 2/3/8)
// ---------------------------------------------------------------------------

/**
 * checks: array of { name, ok: true|false|null, detail }.
 * null = could not be established; that is a failure for adoption
 * acceptance, never a pass by substitution.
 */
export function privilegeAssessment(checks) {
  const failed = checks.filter((c) => c.ok !== true);
  return {
    ok: failed.length === 0,
    checks,
    failed: failed.map((c) => c.name),
    note: failed.length
      ? "privilege-boundary acceptance FAILED or unproven; adapter is unavailable until every check passes live (plan D10 step 8)"
      : "privilege-boundary acceptance passed live",
  };
}

export function peerCredAssessment({ peerUid, socketGid, socketMode, webCanConnect, webCanTraverse, fakeListenerUid }) {
  return privilegeAssessment([
    { name: "engine socket peer UID is 10002 (SO_PEERCRED, live)", ok: peerUid === UID_ENGINE ? true : peerUid == null ? null : false, detail: `peerUid=${peerUid}` },
    { name: "socket GID is molecule-rpc (10003)", ok: socketGid === GID_RPC ? true : socketGid == null ? null : false, detail: `gid=${socketGid}` },
    { name: "socket mode is 0660", ok: socketMode === 0o660 ? true : socketMode == null ? null : false, detail: `mode=${socketMode?.toString(8)}` },
    { name: "web UID cannot connect to internal socket", ok: webCanConnect === false ? true : webCanConnect == null ? null : false, detail: `webCanConnect=${webCanConnect}` },
    { name: "web UID cannot traverse rpc directory", ok: webCanTraverse === false ? true : webCanTraverse == null ? null : false, detail: `webCanTraverse=${webCanTraverse}` },
    { name: "wrong-UID fake listener is rejected (peer UID != 10002)", ok: fakeListenerUid != null && fakeListenerUid !== UID_ENGINE ? true : fakeListenerUid == null ? null : false, detail: `fakeListenerUid=${fakeListenerUid}` },
  ]);
}

// ---------------------------------------------------------------------------
// Key bundle (plan D2 v0.6 correction 5, v0.7 clarification 2)
//
// Format v1. This implementation exists so the bundle can be decrypted
// STANDALONE (docs/docker-updater-recovery.md) without the app or the
// sidecar. Adoption-time generation goes through the sidecar library
// (scripts/updater/lib/*) when present — see adopt.mjs; if the sidecar
// format ever diverges from this spec, that is a defect to reconcile,
// not something to paper over: decrypt refuses anything that is not
// exactly format v1 with exactly the v1 KDF parameters.
// ---------------------------------------------------------------------------

export const BUNDLE_FORMAT = "molecule-key-bundle";
export const BUNDLE_VERSION = 1;
export const BUNDLE_MAX_BYTES = 64 * 1024;
export const BUNDLE_KDF = Object.freeze({ name: "scrypt", N: 32768, r: 8, p: 1, keyLen: 32 });

const CROCKFORD = "0123456789ABCDEFGHJKMNPQRSTVWXYZ";

/** Generated bundle passphrase: 26 Crockford-base32 chars (~130 bits). */
export function generateBundlePassphrase() {
  const bytes = randomBytes(26);
  return [...bytes].map((b) => CROCKFORD[b & 31]).join("");
}

export function validateOperatorPassphrase(passphrase) {
  if (typeof passphrase !== "string" || passphrase.length < 20) {
    return { ok: false, note: "operator-chosen bundle passphrase must be at least 20 characters (plan D2); generated passphrase is the default" };
  }
  return { ok: true, note: "length floor met; entropy of an operator-chosen passphrase is not measured — it must be password-manager generated and unique to this bundle" };
}

// Canonical JSON identical to scripts/updater/lib/canonical.mjs:
// keys sorted lexicographically at every level, no whitespace. The
// bundle AAD is canonicalJSON(header) exactly as the sidecar computes
// it, so a sidecar-produced bundle decrypts standalone here and vice
// versa (cross-checked in tests/docker-updater/bundle.test.mjs).
export function canonicalJSON(value) {
  if (value === null) return "null";
  const t = typeof value;
  if (t === "boolean") return value ? "true" : "false";
  if (t === "number") {
    if (!Number.isFinite(value)) throw new TypeError("canonical JSON: non-finite number");
    return Number.isInteger(value) ? String(value) : JSON.stringify(value);
  }
  if (t === "string") return JSON.stringify(value);
  if (Array.isArray(value)) return "[" + value.map(canonicalJSON).join(",") + "]";
  if (t === "object") {
    return "{" + Object.keys(value).sort()
      .map((k) => JSON.stringify(k) + ":" + canonicalJSON(value[k])).join(",") + "}";
  }
  throw new TypeError(`canonical JSON: unsupported type ${t}`);
}

const BUNDLE_HEADER_FIELDS = ["format", "version", "kdf", "salt", "nonce",
  "publicKeyFingerprint", "snapshotKeyFingerprint", "createdAt"];

function bundleAad(bundle) {
  const header = {};
  for (const f of BUNDLE_HEADER_FIELDS) header[f] = bundle[f];
  return Buffer.from(canonicalJSON(header), "utf8");
}

/**
 * Validate bundle header BEFORE any KDF work. Any scrypt parameter
 * deviation (lower or higher) refuses — stored parameters are
 * identification, never negotiation.
 */
export function validateBundleHeader(bundle, byteLength) {
  const problems = [];
  if (byteLength != null && byteLength > BUNDLE_MAX_BYTES) problems.push(`bundle exceeds ${BUNDLE_MAX_BYTES} byte cap`);
  if (!bundle || typeof bundle !== "object" || Array.isArray(bundle)) return { ok: false, problems: ["bundle is not a JSON object"] };
  const allowed = new Set(["format", "version", "kdf", "salt", "nonce", "publicKeyFingerprint", "snapshotKeyFingerprint", "createdAt", "ciphertext", "tag"]);
  for (const key of Object.keys(bundle)) if (!allowed.has(key)) problems.push(`unknown bundle field: ${key}`);
  if (bundle.format !== BUNDLE_FORMAT) problems.push(`format must be ${BUNDLE_FORMAT}`);
  if (bundle.version !== BUNDLE_VERSION) problems.push(`unsupported bundle version: ${bundle.version}`);
  const kdf = bundle.kdf ?? {};
  for (const [k, v] of Object.entries(BUNDLE_KDF)) {
    if (kdf[k] !== v) problems.push(`kdf.${k} must equal exactly ${v} in format v1 (got ${kdf[k]}); refusing before KDF work`);
  }
  const salt = Buffer.from(String(bundle.salt ?? ""), "base64");
  if (salt.length !== 16) problems.push("salt must be 16 bytes (base64)");
  const nonce = Buffer.from(String(bundle.nonce ?? ""), "base64");
  if (nonce.length !== 12) problems.push("nonce must be 12 bytes (base64)");
  for (const f of ["publicKeyFingerprint", "snapshotKeyFingerprint"]) {
    if (!/^[0-9a-f]{64}$/.test(String(bundle[f] ?? ""))) problems.push(`${f} must be sha256 hex`);
  }
  if (!bundle.createdAt || Number.isNaN(Date.parse(bundle.createdAt))) problems.push("createdAt must be an ISO timestamp");
  if (!bundle.ciphertext || typeof bundle.ciphertext !== "string") problems.push("ciphertext missing");
  if (Buffer.from(String(bundle.tag ?? ""), "base64").length !== 16) problems.push("tag must be 16 bytes (base64)");
  return { ok: problems.length === 0, problems };
}

/**
 * Encrypt a bundle. Adoption uses the sidecar library; this exists for
 * standalone-format verification and tests, and so the format has one
 * executable specification in this tree.
 * plaintext: { privateKeyPem, snapshotKeyHex,
 *              publicKeyFingerprint, snapshotKeyFingerprint,
 *              adoptionRecordHash } (strings; keys base64/hex as the
 *              sidecar records them).
 */
export function encryptBundle(plaintext, passphrase, createdAt = new Date().toISOString().replace(/\.\d{3}Z$/, "Z")) {
  const salt = randomBytes(16);
  const nonce = randomBytes(12);
  const header = {
    format: BUNDLE_FORMAT,
    version: BUNDLE_VERSION,
    kdf: { ...BUNDLE_KDF },
    salt: salt.toString("base64"),
    nonce: nonce.toString("base64"),
    publicKeyFingerprint: plaintext.publicKeyFingerprint,
    snapshotKeyFingerprint: plaintext.snapshotKeyFingerprint,
    createdAt,
  };
  const key = scryptSync(passphrase, salt, BUNDLE_KDF.keyLen,
    { N: BUNDLE_KDF.N, r: BUNDLE_KDF.r, p: BUNDLE_KDF.p, maxmem: 128 * 1024 * 1024 });
  const cipher = createCipheriv("aes-256-gcm", key, nonce);
  cipher.setAAD(bundleAad(header));
  const ct = Buffer.concat([cipher.update(canonicalJSON(plaintext), "utf8"), cipher.final()]);
  const bundle = { ...header, ciphertext: ct.toString("base64"), tag: cipher.getAuthTag().toString("base64") };
  return bundle;
}

/** Standalone decrypt: bundle + passphrase only, no app required. */
export function decryptBundle(bundleText, passphrase) {
  const bytes = Buffer.byteLength(String(bundleText), "utf8");
  if (bytes > BUNDLE_MAX_BYTES) throw new Error(`bundle exceeds ${BUNDLE_MAX_BYTES} byte cap; refusing before parse/KDF`);
  let bundle;
  try { bundle = JSON.parse(bundleText); } catch { throw new Error("bundle is not valid JSON"); }
  const { ok, problems } = validateBundleHeader(bundle, bytes);
  if (!ok) throw new Error(`bundle header refused: ${problems.join("; ")}`);
  const salt = Buffer.from(bundle.salt, "base64");
  const nonce = Buffer.from(bundle.nonce, "base64");
  const ct = Buffer.from(bundle.ciphertext, "base64");
  const tag = Buffer.from(bundle.tag, "base64");
  const key = scryptSync(passphrase, salt, BUNDLE_KDF.keyLen,
    { N: BUNDLE_KDF.N, r: BUNDLE_KDF.r, p: BUNDLE_KDF.p, maxmem: 128 * 1024 * 1024 });
  const decipher = createDecipheriv("aes-256-gcm", key, nonce);
  decipher.setAAD(bundleAad(bundle));
  decipher.setAuthTag(tag);
  let plaintext;
  try {
    plaintext = Buffer.concat([decipher.update(ct), decipher.final()]).toString("utf8");
  } catch {
    throw new Error("bundle decryption failed (wrong passphrase or tampered bundle/header)");
  }
  const parsed = JSON.parse(plaintext);
  // Fingerprints inside must match the authenticated header.
  for (const f of ["publicKeyFingerprint", "snapshotKeyFingerprint"]) {
    const a = Buffer.from(String(parsed[f] ?? ""));
    const b = Buffer.from(String(bundle[f] ?? ""));
    if (a.length !== b.length || !timingSafeEqual(a, b)) {
      throw new Error(`plaintext ${f} does not match bundle header`);
    }
  }
  return { header: bundle, plaintext: parsed };
}

// ---- operator update-run (bootstrap trigger, #35) ----
// Pure helpers: RPC envelope unwrap, session/operation extraction,
// sidecar exec argv (payload via stdin, never argv/log).
export function unwrapRpc(body) {
  const r = body?.result ?? body;
  if (r && typeof r === "object" && "ok" in r) {
    if (!r.ok) throw new Error(r.error?.message || "RPC failed");
    return r.data ?? {};
  }
  if (body?.error) throw new Error(body.error.message || "RPC failed");
  return r ?? {};
}
export function sessionFromLogin(data) {
  if (data?.mfaRequired || data?.passwordChangeRequired || data?.pendingSessionId)
    throw new Error("login requires MFA/password change; complete it in the UI first");
  const s = data?.sessionId || data?.sessionToken || data?.token;
  if (!s) throw new Error("auth.login returned no sessionId");
  return s;
}
export function operationFromStatus(data) {
  const op = data?.operation ?? data;
  if (!op || !op.operationId) return null;
  return { operationId: op.operationId, candidateCommit: op.candidateCommit || op.manifest?.commit || null, state: op.state || null };
}
// update-run must check FIRST and never reuse a stale verifying
// operation (live 2026-12-07: operation candidate 567acc3 reused
// after origin/checkout moved to 9e24004; bootstrap then refused
// checkout != candidate, and a UI check alone had not superseded
// it). Pure decision: reuse only a verifying operation whose
// candidate exactly matches the fresh check candidate; otherwise
// prepare a new operation (engine supersedes the stale one).
export function decideUpdateRun(check, existingOp) {
  if (!check || check.checked === false)
    return { action: "error", reason: check?.reason || "update.check did not complete" };
  const candidateCommit = check.candidateCommit || null;
  if (!check.available || !candidateCommit)
    return { action: "none", candidateCommit, currentCommit: check.currentCommit || null };
  if (existingOp?.state === "verifying" && existingOp.candidateCommit === candidateCommit)
    return { action: "reuse", candidateCommit, operation: existingOp };
  return {
    action: "prepare",
    candidateCommit,
    staleOperation: existingOp?.state === "verifying" ? existingOp : null,
  };
}
export function sidecarExecArgs(container, path) {
  // Node one-liner inside updater: reads JSON payload from stdin,
  // POSTs to sidecar localhost:8791, prints status+body. Token in
  // stdin only — never argv, env, or logs.
  const script = "let d='';process.stdin.on('data',c=>d+=c).on('end',async()=>{try{const r=await fetch('http://127.0.0.1:8791'+process.argv[1],{method:'POST',headers:{'content-type':'application/json'},body:d});console.log(JSON.stringify({status:r.status,body:await r.json().catch(()=>({}))}))}catch(e){console.log(JSON.stringify({status:0,body:{error:e.message}}))}})";
  return ["docker", "exec", "-i", container, "node", "-e", script, path];
}
export function isBootstrapWitnessFailure(msg) {
  return /engine\.sock|peercred|SO_PEERCRED|auth\.me|nonce|ENOENT|ECONNREFUSED/i.test(String(msg));
}
export function isGatedLoginError(msg) {
  return /MAINTENANCE_MODE|gated for a self-update/.test(String(msg));
}
// Gated-login recovery decision (live 2026-12-07): re-attestation
// alone cannot ungate a running engine that predates a gate-evaluate
// fix — candidate 72aff1f still required marker.deploymentId ==
// database instance_id (distinct UUIDs), so attestationSeq 2
// (gateState absent, schema 30, promoted) left login gated even
// after restart. The only exit is promoting an engine that contains
// the fix: bootstrap manual promotion to the checkout HEAD, then
// re-attest the terminal operation on fresh evidence. If HEAD is
// the already-running candidate there is nothing newer to promote
// and recovery must surface the gate reasons instead of looping.
export function gatedRecoveryDecision({ loginError, headCommit, runningCommit = null, promotedCandidate = null }) {
  if (!isGatedLoginError(loginError)) return { action: "error", reason: String(loginError) };
  if (!isCommit(headCommit))
    return { action: "error", reason: `checkout HEAD ${headCommit} is not a full commit; git pull first` };
  // The comparison that decides is HEAD vs the RUNNING commit:
  // promoting HEAD only helps when it changes the running engine.
  // (promotedCandidate is the fallback for callers that cannot
  // report running; after a terminal reconcile running is the
  // deployed previous release, not the failed candidate.)
  const running = runningCommit || promotedCandidate;
  if (!running)
    return { action: "error", reason: "login still gated after re-attestation and the running commit is unknown; refusing to manual-promote blind" };
  if (headCommit === running)
    return { action: "error", reason: "login still gated after re-attestation and checkout HEAD is the running commit; pull a newer main containing the gate fix, then re-run update-run --bootstrap" };
  return { action: "manual-promote", candidateCommit: headCommit };
}
// Login polling after a restart (terminal-gate reconcile recreates
// the app ungated; bootstrap promotion force-recreates it): the
// first login attempt races container swap and fails transiently
// (connection refused / fetch failed / proxy 502) or, while the old
// gated container still answers, gated. Poll those; never poll a
// credential/permission failure.
export function isTransientLoginError(msg) {
  return /fetch failed|ECONNREFUSED|ECONNRESET|ETIMEDOUT|EAI_AGAIN|socket hang up|network|HTTP 50[234]/i.test(String(msg));
}
export async function loginWithRestartPoll(attempt, {
  timeoutMs = 120_000, intervalMs = 3_000, restartExpected = false,
  sleep = (ms) => new Promise((r) => setTimeout(r, ms)),
  now = () => Date.now(),
  onRetry = null,
} = {}) {
  const deadline = now() + timeoutMs;
  for (;;) {
    try {
      return await attempt();
    } catch (e) {
      const retryable = isTransientLoginError(e.message) ||
        (restartExpected && isGatedLoginError(e.message));
      if (!retryable || now() + intervalMs > deadline) throw e;
      if (onRetry) onRetry(e);
      await sleep(intervalMs);
    }
  }
}
// Bootstrap promotion compose args. MUST force-recreate: retagging
// molecule-web:current does not change the compose config hash, so
// plain `stop` + `up -d` restarts the EXISTING container on the OLD
// image ID (live 2026-12-07: candidate healthy isolated, compose
// health timeout because old root engine could not read data after
// ownership migration to 10002). --no-build: candidate was built
// explicitly with MOLECULE_COMMIT; never rebuild implicitly here.
export function bootstrapUpArgs(service = APP_SERVICE) {
  return ["up", "-d", "--no-build", "--force-recreate", service];
}
// Explicit image selection for bootstrap compose runs: MOLECULE_IMAGE
// names the exact candidate/previous tag (config-hash change +
// unambiguous), maintenance gate cleared. Other shell leakage scrubbed.
export function bootstrapComposeEnv(env, image) {
  return { ...scrubComposeEnv(env), MOLECULE_IMAGE: image, MOLECULE_START_MAINTENANCE: "" };
}
