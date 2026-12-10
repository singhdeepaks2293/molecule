# Git module schema & contract (issue #78, plan v2, schema v36+v38+v39, catalogue v8)

Lightweight, Molecule-owned bare repositories for the artefacts Molecule
already produces and consumes — workflow definitions, Scripts, templates,
intent/check definitions, change sets, config backups. System `git`
binary; **not** embedded Gitea/GitHub/GitLab, no new daemon product, no
embedded git library. Linux-only.

Slice status (plan v2 §13): **S1 core** = migration v36, engine-side git
broker, repo CRUD/read RPCs, hardened init, trusted-hook/quarantine
policy for consumer commits, push-operation machine + reconcile, GUI
browse, catalogue v8 `git.read`, domain events, search-names-only, these
docs. **S2 (live, default OFF)** = #34 tokens + smart HTTP: DB posture
disabled by default, Admin enable + separate plaintext ack (≤30 d,
optional CIDR) in Settings > API Tokens; `MOLECULE_GIT_HTTP_ENABLED=0`
is a master kill-switch. **S3 consumers** =
export/pins/import-draft for Scripts, checks, and workflows (below);
config-backup repo remains future work. **S4** =
bundle/manifest backup-restore, gc tick, quarantine purge, live E2E.
Anything below marked S4 is contract, not yet live behaviour; the
GUI says so plainly instead of faking it.

## Storage layout (§3)

```
MOLECULE_GIT_DIR/                 # required env, absolute, no default in web root
  repos/<repo-id>.git/            # bare repo; repo-id is a ULID/UUID, never user-controlled
  quarantine-repos/<repo-id>.git/ # soft-deleted; purge after retention (30d default)
  receive-quarantine/<op-id>/     # git object quarantine per push operation
  tmp/                            # scratch, same filesystem (atomic rename)
  bundles/                        # backup staging (S4)
```

- All git filesystem access and `git` subprocesses run in the
  **engine-side git broker**. The web tier/UID has no access to
  `MOLECULE_GIT_DIR` (not mounted into the web container, no static
  route, no path ever returned to clients); web authenticates and
  streams bytes to the broker over the engine RPC bridge (framed
  streaming channel for pack transfer: length-prefixed, backpressure,
  300s deadline, 1 MiB max frame, operation-id per frame).
- `MOLECULE_GIT_DIR` unset/unwritable, or git binary absent/too old →
  module **unavailable**: RPCs fail with an unavailable error, GUI shows
  an unavailable banner (never a fake empty list), rest of Molecule
  unaffected. Never a silent fallback to a web-accessible path.
- Slug is a DB field (`^[a-z0-9][a-z0-9._-]{1,63}$`, unique), never a
  path component. Rename (display name) never moves directories. Paths
  are canonicalized + prefix-checked under `MOLECULE_GIT_DIR/repos/`
  before any git invocation. Dirs `0700`, files `0600` where git allows.
- Compose: only the engine service mounts `MOLECULE_GIT_DIR`; web gets
  no git volume, no docker socket, no new privileges. No new published
  ports; smart HTTP (S2) rides the existing web origin. Updater
  promotion/rollback leaves repos inert on disk.
- Maintenance gate (update/promotion in flight): pushes and consumer
  commits refused retryable; browse/clone may continue read-only.

### Caps (§3.4)

| Cap | Default |
|---|---|
| Total git dir | 10 GiB (`MOLECULE_GIT_MAX_TOTAL_BYTES`); warn 80%, refuse new push/commit at 100% |
| Per repo | 1 GiB |
| Single blob | 25 MiB (reject push) |
| Single push pack | 100 MiB |
| Files changed per push | 10,000 |
| Tree listing page | 1,000 entries, truncation flag |
| File inline view | 1 MiB; larger = metadata only |
| Diff | 200 files / 2 MiB total, truncated flag |
| Commit list page | 100, cursor by sha |
| Concurrent pack processes | 4 global, 1 writer/repo; excess = retryable refusal |
| Push / clone timeout | 300s, process-group kill |

Quota is **reserved** before receive-pack starts
(`git_quota_reservations`) so concurrent pushes cannot jointly overrun;
released at terminal operation state, expired reservations reaped by
reconcile. Measured `size_bytes` after an accepted push is truth for
display.

## Tables (migration v36, §4)

- `git_repos(id PK, slug UNIQUE, display_name, description,
  default_branch DEFAULT 'main', state active|archived|quarantined,
  owner_kind user|system, owner_ref, size_bytes, created_by, created_at,
  updated_at, archived_at, quarantined_at)`
- `git_refs_cache(repo_id, ref_name, sha, updated_at, PK(repo_id,
  ref_name))` — derived, rebuildable via `git for-each-ref`; never truth.
- `git_push_operations(id PK, repo_id, actor, transport
  http|rpc|consumer, state, reserved_bytes, pack_bytes, result, reason,
  created_at, updated_at, deadline_at)` — state machine below.
- `git_push_ref_updates(operation_id, ref_name, old_sha, new_sha,
  forced, applied, PK(operation_id, ref_name))`
- `git_protected_branches(repo_id, pattern, allow_direct_push
  admin|none DEFAULT 'admin', allow_force DEFAULT 0, allow_delete
  DEFAULT 0, PK(repo_id, pattern))`
- `git_quota_reservations(operation_id PK, repo_id, bytes, expires_at)`
- `git_consumer_pins(consumer_kind, consumer_id, repo_id, pinned_commit,
  source_version, state mirrored|diverged|degraded, updated_at,
  PK(consumer_kind, consumer_id))` (S3)
- `git_backup_journal(id PK, kind backup|restore, state, manifest_path,
  manifest_sha256, detail, created_at, updated_at)` (S4)

Truth split: bare repo = truth for objects/refs; DB = truth for
identity, slug, state, protection, ownership, published consumer
versions. Consumer-owned repos (`owner_kind=system`, slugs `workflows`,
`scripts`, `config-backups`, `intents`, …) refuse delete/archive while
bound (Admin unbind first, audited).

## Permissions (§2)

- `git:read` — list/browse/clone/fetch.
- `git:write` — push to **unprotected** branches, create branches/tags.
  Never direct-push protected `main` (see Protection).
- `git:admin` — create/archive/delete repos, protection config,
  direct-push/force-push protected branches under the rules below.
- Defaults: Admin all; Operator `git:read` + `git:write`; Read-Only
  `git:read`; **Approver: no git permission at all** (approval authority
  must not imply code/config access; an Admin may grant explicitly per
  role, audited).

## RPC (§5)

Session auth + permission per method; mutations audited with actor,
repo, refs before/after, push-operation id; existing error envelope; no
raw git stderr to clients. Unauthorized slug = 404-equivalent
(existence not leaked). Unresolvable ref = not-found, never empty
success. Renderer bridge names are in `src/shared/ipc.ts` /
`src/renderer/lib/webBridge.ts` / `src/preload/preload.ts`; the GUI
normalises camelCase (documented here) and snake_case aliases.

| Method | Perm | Request | Response |
|---|---|---|---|
| `git.repo.list` | git:read | `{cursor?, limit?}` (limit >200 rejected) | `{available, transportEnabled, items: Repo[], nextCursor}` — `available:false` (broker down) still returns DB rows with unknown head; GUI shows the unavailable banner, not the list |
| `git.repo.get` | git:read | `{slug}` | `Repo` (metadata + size + head; head null/unknown if empty) |
| `git.repo.create` | git:admin | `{slug, displayName, description?, defaultBranch?}` | `Repo`; hardened init, default branch protected at create |
| `git.repo.update` | git:admin | `{slug, displayName?, description?, defaultBranch?}` (default branch must exist) | `Repo` |
| `git.repo.archive` / `git.repo.unarchive` | git:admin | `{slug}` | `Repo`; archived = read-only |
| `git.repo.delete` | git:admin | `{slug, confirmSlug}` (typed slug confirm) | quarantined; purge after retention / Admin purge |
| `git.tree.list` | git:read | `{slug, ref, path, limit?}` (no `..`/absolute) | `{items: TreeEntry[], truncated}` |
| `git.file.get` | git:read | `{slug, ref, path}` | `FileView`; 1 MiB inline cap, binary = no inline render |
| `git.commit.list` | git:read | `{slug, ref, cursor?, limit?}` | `{items: Commit[], nextCursor}` |
| `git.commit.get` | git:read | `{slug, sha}` | `Commit` (subject, body, author, parents) |
| `git.diff.get` | git:read | `{slug, from, to}` (`base`/`head` accepted aliases; one-commit diff = parent → sha) | `Diff`; caps + truncated flag |
| `git.ref.list` | git:read | `{slug}` | `{items: Ref[]}` branches/tags + sha |
| `git.protection.list` | git:read | `{slug}` | `{items: ProtectionRule[]}` |
| `git.protection.set` | git:admin | `{slug, pattern, allowDirectPush, allowForce, allowDelete}` | upserted rule |
| `git.push_operations.list` | git:read | `{slug, cursor?, limit?}` | `{items: PushOperation[], nextCursor}` incl. ref updates + result |
| `git.clone_info` | git:read | `{slug}` | `{transportEnabled, cloneUrl?, instructions?}` — honest disabled state in S1 |
| `git.consumer.commit` | git:write/admin | `{slug, branch, message, files[], consumerKind?, consumerId?, sourceVersion?}` | system-style consumer commit under protection/secret/quota policy; pin upserted when consumer fields present |
| `git.consumer.export` | git:write/admin | `{consumerKind: script\|check\|workflow, consumerId, repo, version?}` | `{consumerKind, consumerId, repo, version, sourceVersion, pinnedCommit, operationId, state: mirrored, paths[]}` — see Consumers |
| `git.consumer.import_draft` | git:write/admin | `{consumerKind, consumerId?, name?, repo, path, commitSha}` | draft version only `{consumerKind, consumerId, slug, version, draft: true, published: false, repo, commitSha, path}` |
| `git.consumer.pins` | git:read | `{consumerKind?, repo?}` | `{available, items: Pin[], total}` with computed state — see Consumers |
| `git.backup.create` / `git.backup.list` | git:admin | `{slug?}` | bundle + manifest + journal (S4 foundation) |
| `git.reconcile` | git:admin | `{}` | push-operation reconcile outcomes |

### JSON contracts

```jsonc
// Repo
{ "id": "01J…", "slug": "workflows", "displayName": "Workflows",
  "description": "…", "defaultBranch": "main",
  "state": "active|archived|quarantined",
  "ownerKind": "user|system", "ownerRef": null,
  "sizeBytes": 12345, "headSha": "abc…" /* null = no commits yet */, "empty": false,
  "head": { "ref": "refs/heads/main", "sha": "abc…" } /* or null */,
  "lastPushAt": "2026-…Z", "createdBy": "admin", "createdAt": "…",
  "updatedAt": "…", "needsOperator": false,
  "consumerPins": [ /* S3, when reported */ ] }

// TreeEntry
{ "name": "intent.yaml", "path": "site/intent.yaml",
  "type": "tree|blob", "sizeBytes": 812, "sha": "abc…" }

// FileView
{ "path": "site/intent.yaml", "ref": "main", "sha": "abc…",
  "sizeBytes": 812, "binary": false, "truncated": false,
  "content": "…" /* absent/null when binary or over the 1 MiB cap */ }

// Commit
{ "sha": "abc…", "subject": "…", "message": "subject\nbody",
  "author": { "name": "…", "email": "…", "date": "…" },
  "committer": { "name": "…", "email": "…", "date": "…" },
  "parents": ["def…"],
  "files": [ { "status": "A|M|D|…", "path": "…" } ] /* commit.get only */ }

// Diff
{ "from": "abc…", "to": "def…", "truncated": false, "totalFiles": 2,
  "files": [ { "status": "A|M|D|R|…", "path": "a.yaml" } ],
  "patch": "diff --git …" /* unified, capped 2 MiB */ }

// Ref
{ "name": "refs/heads/main", "type": "branch|tag", "sha": "abc…",
  "isDefault": true, "protected": true }

// ProtectionRule
{ "pattern": "main", "allowDirectPush": "admin|none",
  "allowForce": false, "allowDelete": false }

// PushOperation
{ "id": "01J…", "state": "received|quarantined|validated|refs_moved|audited|completed|rejected|ambiguous|reconciled",
  "result": "accepted|rejected-protected|rejected-size|rejected-secret|rejected-policy|rejected-quota|failed",
  "reason": "…", "actor": "operator", "transport": "http|rpc|consumer",
  "packBytes": 1234, "createdAt": "…", "updatedAt": "…",
  "refUpdates": [ { "refName": "refs/heads/feature/x",
                    "oldSha": "abc…", "newSha": "def…",
                    "forced": false, "applied": true } ] }

// CloneInfo (S2)
{ "transportEnabled": true, "cloneUrl": "/git/<slug>",
  "username": "op1", "posture": {"enabled": true, "ackLive": false},
  "message": "…", "instructions": "…" }
```

## Protection (§7.4)

- `main` (the default branch) is protected at create:
  `allow_direct_push='admin'`, `allow_force=0`, `allow_delete=0`.
- **Operator (`git:write`) direct push to `main` is rejected even
  fast-forward.** Operators push feature branches; promotion to `main`
  is Admin direct push, or a consumer/Studio flow committing as the
  system actor under its own approval rules. This is the Phase-1
  substitute for PR review — stated plainly in the GUI.
- Admin force-push/delete on protected refs only if the pattern flags
  allow; `main` history rewrite additionally needs typed confirmation
  in the GUI (RPC-only path refuses); always audited with before/after
  SHAs. Tag overwrite = force; protected tag patterns follow the same
  rules. Consumer system commits to a consumer repo's `main` are
  system-actor writes, not Operator direct push, and still pass
  secret/size policy.

## Push policy, quarantine, operations (§7.2, §7.5, §7.6)

- Receive runs with git object quarantine
  (`GIT_QUARANTINE_PATH=receive-quarantine/<op-id>/`); incoming objects
  are not in the repo store until policy passes. `core.hooksPath` for
  receive points at Molecule's own read-only trusted hook directory;
  its `pre-receive` hook is the enforcement point. Users can never
  install/replace hooks; arbitrary config, filters, textconv, and
  external diff drivers are never executed.
- Policy scan in quarantine, before refs move, **reject whole push** on
  any violation: `git fsck` (`transfer.fsckObjects=true`); gitlink /
  submodule entries (mode 160000) and LFS pointers rejected; blob/pack/
  file-count caps; **secret scan reject** (reuses `secret_scan.rs`,
  applies to HTTP push, RPC import, and consumer commits — no consumer
  exemption; reason names file path + rule id only, never the secret);
  ref validation (only `refs/heads/*`, `refs/tags/*`); protection rules.
- Hardened repo config (Molecule-written only):
  `transfer.fsckObjects=true`, `fetch.fsckObjects=true`,
  `core.logAllRefUpdates=true`, `protocol.allow=never`,
  `uploadpack.allowAnySHA1InWant=false`,
  `receive.advertisePushOptions=false`, bounded `gc.auto`; sample hooks
  removed at init.
- Operation states: `received → quarantined → validated → refs_moved →
  audited → completed`; terminal `rejected`/`failed`; crash/disconnect
  → `ambiguous`. The operation row exists before receive-pack spawns;
  audit + event are written in the `audited` step; `completed` only
  after audit + refs-cache refresh + quota release. Reconcile (startup
  + periodic tick) compares recorded ref updates with actual refs:
  match-new → finish audit/event; match-old + quarantine gone →
  rejected/failed; mixed/unknown → stays `ambiguous`, repo flagged
  needs-operator, pushes refused until an Admin resolves (accept-as-is
  with audit note, or restore recorded old SHAs). Multi-ref pushes are
  recorded per-ref because git does not make them transactional;
  partial application is surfaced, not hidden. S1 GUI shows the
  ambiguous banner and operations; there is no resolve RPC in the §5
  surface yet.

## Smart HTTP + token contract (S2 live, §6)

Ordering was a hard gate: S1 transport-off, then the #34 token
contract (same table, hashing, scoping, revocation; no parallel
system), then S2 smart HTTP. No session-cookie push, no anonymous
access, ever. Web tier streams pack bytes as ≤1 MiB base64 frames
over a dedicated git Unix socket (`git.transport.begin/write/
finish/read/abort`, channel-allowlisted in the engine; browser RPC
cannot reach it); broker re-validates posture/token/repo/quota and
runs `upload-pack`/`receive-pack --stateless-rpc` with git object
quarantine + trusted pre-receive hook (engine binary in hook mode,
outside every repo): protection, force/delete, caps, `.gitmodules`/
LFS rejection, secret-scan of new text blobs + commit messages,
all before refs move. Push operation row + quota reservation are
recorded before receive; partial multi-ref application and
ambiguous outcomes are surfaced via push operations + reconcile.

- HTTP Basic: username = Molecule username, password = personal access
  token. Token shown once, hashed at rest, prefix-identifiable,
  optional expiry, revocable, last-used tracked, never logged, never in
  a URL.
- Scopes are a subset of the owner's live role permissions, re-checked
  per request: `git:read` and/or `git:write`; `git:admin` is never
  token-grantable. Role downgrade/revocation is immediate; Approver
  (no git permission) cannot mint a usable git token. Optional per-token
  repo allowlist. Per-token + per-user rate limits, failed-auth
  backoff, `401` + `WWW-Authenticate: Basic realm="Molecule Git"`.
- Endpoints: `GET /git/:slug/info/refs?service=git-upload-pack|git-receive-pack`,
  `POST /git/:slug/git-upload-pack`, `POST /git/:slug/git-receive-pack`.
  Web authenticates, broker re-validates permission/repo state/
  protection/quota itself, reserves quota (push), spawns
  `git upload-pack`/`receive-pack --stateless-rpc`, streams with
  backpressure + caps + deadline. Per-repo single-writer lock; fetch
  unaffected by a push in flight.
- **Off-dispatch execution** (T2 enable gate): advertisement and
  pack processing run on a bounded worker pool (2 workers, queue 8);
  `git.transport.finish` returns `{pending:true}` and the web tier
  polls — the single-threaded RPC dispatch loop never blocks on a
  300 s git child. DB/audit post-processing stays on the dispatch
  thread (single writer). Abort is refused while a job runs.
- **Broker rlimits**: every broker-spawned git child (hook children
  inherit) runs with RLIMIT_AS 4 GiB, RLIMIT_FSIZE 2 GiB,
  RLIMIT_CPU = wall timeout + 30 s, RLIMIT_NOFILE 256, core dumps
  off; setrlimit failure refuses the spawn.
- TLS: LAN plain-HTTP risk documented plainly; recommend reverse-proxy
  TLS; token creation GUI warns on plain-HTTP non-loopback origins.

## Consumers — no competing truth (S3, §8)

DB is truth for published workflow/Script/check versions and run
pinning. Git export is a mirror/history; git import creates a
**draft**, never auto-publishes and never overwrites a published
version. Reads from git are **pinned at a commit**, never a floating
branch. Consumer failure never blocks the originating publish:
export is an explicit action, not hooked into publish.

### Export (`git.consumer.export`, git:write/admin)

`{consumerKind: script|check|workflow, consumerId, repo, version?}`
(`consumerId` accepts id or slug for Scripts/checks; `repo` accepts
slug or id). Default version is the latest **published** Script/check
version (no published version = honest error; pass an explicit
`version` to export a named draft/older version) and the latest
workflow version (workflows have no draft/published lifecycle). The
definition is serialised to the repo default branch via the system
consumer commit — secret-scan reject, size caps, and protection
policy still apply with no consumer exemption — at:

- Script: `scripts/<consumer-id>/source.py` +
  `scripts/<consumer-id>/meta.json` (`format:
  molecule-git-consumer/1`, slug/name/description/version, input/output
  schemas, inventory reads, output kind, timeout, source sha256,
  publishedAt).
- Check: `checks/<consumer-id>/spec.json` (same envelope + `intent`,
  `publishedAt`, and the validated `spec`).
- Workflow: `workflows/<consumer-id>/definition.json` (envelope +
  name, enabled, schemaVersion, trigger, steps, createdBy/At).

`<consumer-id>` is the canonical definition id (path-safe ids only).
On success the `git_consumer_pins` row is upserted `mirrored` with
`pinned_commit` = the export commit and `source_version` = the
exported version; the caller is audited (`git.consumer.export`) in
addition to the system consumer-commit audit. On failure the honest
error is returned and an existing pin is marked `degraded` (previous
pinned commit kept); a failed first export invents no pin, except a
secret-scan rejection, which records the degraded pin as evidence.

### Pins (`git.consumer.pins`, git:read)

`{consumerKind?, repo?}` → `{available, items, total}`; each pin is
`{consumerKind, consumerId, repoId, repo, defaultBranch,
pinnedCommit, sourceVersion, state, storedState, headSha, headKnown,
updatedAt}`. State is computed against the repo default-branch head:
stored `degraded` wins; otherwise `diverged` when head ≠ pinned
commit (a human pushed beyond the pin — DB version unchanged,
re-export or import-draft are explicit actions), `mirrored` when
head = pin. When the head cannot be read (broker unavailable / empty
repo) the stored state is reported with `headKnown: false` and
`headSha: null` — never faked. `git.repo.get`/`list` also embed
`consumerPins` per repo with the same computed state. Divergence is
computed on read; it is not persisted over the stored state.

### Import draft (`git.consumer.import_draft`, git:write/admin)

`{consumerKind, consumerId?, name?, slug?, repo, path, commitSha}`.
`commitSha` must be a **pinned full 40-hex commit**; branch names and
short shas are refused. The file is read through the broker at that
commit (binary / >1 MiB refused) and validated with the existing
definition validation (Script version validation: source size, schema
subset, inventory-read allowlist, output kind, timeout, plus
secret-scan reject; check `validate_spec`). It then mints a **new
draft version** (even if a draft already exists — nothing is
overwritten), sets lifecycle `draft`, and returns `{draft: true,
published: false, version, …}`. Importing into an existing definition
requires its owner, the kind's admin permission, or `git:admin`.
With `consumerId` absent, `name` is required and a new draft
definition is created (slug from `slug`, else derived from the name;
exported meta supplies schemas/intent/description defaults). Script
import takes `scripts/<id>/source.py` (sibling `meta.json` at the same
pinned commit supplies the meta when present) or the `meta.json`
itself beside `source.py`; check import takes `checks/<id>/spec.json`
(envelope or bare spec). **Workflow import is honestly unsupported**:
workflow definitions have no draft lifecycle, so a new version would
supersede the latest and change what runs; the RPC refuses after the
pinned read and creates no version. Workflow export is supported.

### Runs use pinned

Script/check run records already pin the exact version. When a git
pin exists for that consumer **and that version**
(`source_version` match), the publish and run responses additionally
carry `pinnedCommit` + `gitPin {consumerKind, consumerId, repoId,
repo, pinnedCommit, sourceVersion, state, updatedAt}`, and the
publish/run audit detail includes the pinned commit (12-char prefix;
the full 40-hex would trip the audit secret scan). A pin for another
version is never claimed for a run. Public-API run-start responses
inherit this from the same run path. No pin = no field; publishing
and running never depend on git availability.

Config backups (redacted before commit, secret-scan reject,
degraded on imperfect redaction) remain future S3/S4 work; no
config-backup repo is created by this slice.

## Catalogue v8, events, search (§9)

- Action `git.read`: inputs repo slug/id, **pinned commit sha**
  (required, full sha), path; output file content (1 MiB cap, binary
  refused) + commit metadata. Requires `git:read` plus the caller's
  workflow permissions. No git write action in the catalogue in Phase 1;
  simulation never executes git.
- Domain events (SQLite outbox is truth): `git.repo.created`,
  `git.repo.archived`, `git.repo.deleted`, `git.push.completed`,
  `git.push.rejected`, `git.push.ambiguous`, `git.consumer.mirrored`,
  `git.consumer.diverged`, `git.consumer.degraded`,
  `git.protection.changed`. Payloads: ids, slug, refs, shas, actor —
  no file contents, no secrets, no token material.
- **Search: names only** — repo slug, display name, description,
  branch/tag names. Not file contents, not commit messages, not diffs.

## Backup / restore (S4, §10)

Bundle-per-repo under the per-repo writer lock (`git bundle create` all
refs → `git bundle verify` + `git fsck`), JSON manifest per repo
(repo-id, slug, state, bundle file + sha256, size, ref→sha map,
protection rows, consumer pins, DB schema version, Molecule commit),
manifest hash in `git_backup_journal`. No directory copy of live repos.
Restore verifies manifest hash, bundle sha256, bundle verify, mirror
clone, full fsck, and ref-map equality in staging before swapping in;
mismatched DB/bundle pair refused unless Admin forces with typed
confirm + audit. Orphan dirs/bundles are quarantined, never
auto-adopted; DB rows with a missing bundle render unavailable.

## GUI (§11)

Nav **Git** under Automation Studio (permission `git:read`), route
`/app/git`, repo detail `/app/git/<slug>` (hash routing,
`src/renderer/pages/Git.tsx`). Repo list (search names, state, size,
last push, diverged/degraded badges), create/archive/delete (typed slug
confirmation), detail tabs — Files (tree/file), Commits (+ commit
detail/diff), Diff (compare refs, per-file collapse, counts, truncation
banner, binary named not rendered), Refs, Push operations, Protection
(Admin editor; Operator-main rule stated plainly) + repository settings,
Consumers (pin list with mirrored/diverged/degraded badges, export form
kind/id/repo/version, import-draft form kind/id/name/repo/path/pinned
SHA with branch names refused client- and server-side; forms need
git:write/admin, pins need git:read), Clone (live URL + token
instructions when enabled; honest disabled message otherwise). Empty repo = "no
commits yet"; archived = read-only banner; ambiguous operation =
needs-operator banner; module unavailable = banner, no fake list. No
raw JSON, no raw engine errors.
