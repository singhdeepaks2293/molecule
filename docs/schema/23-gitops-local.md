# 23 — GitOps local E2E (#82, schema v54)

The all-local GitOps loop: **Intent → Observe → Plan → Execute →
Verify/Recover** using only inbuilt components — built-in Git
(#78), local SoT (#83 T1), changeset spine (#83 T2), local ITSM
changes, assurance checks (#82), Queen notifications (#83 T9).
No external AWX / ServiceNow / NetBox / Gitea is required; those
remain optional adapters. A pipeline pins a built-in Git repo +
intent JSON path + ref; reconcile turns the intent at the pinned
commit into a governed spine changeset plus a linked local ITSM
change and stops at the approval gate.

## Lifecycle

`idle → awaiting_approval → approved (effective) → completed |
recovery_required`, plus `error` (last reconcile failed, reason
in `lastError` + journal).

- **Reconcile (observe + plan):** resolves the pipeline ref to a
  commit, reads the intent file at that **pinned commit**
  (`git::read_pinned`, 1 MiB cap, binary refused), secret-scans
  it, validates the schema below, resolves target device names
  against the **local SoT** (`device` or `site-slug/device`;
  ambiguous names refused), then creates a spine changeset
  (create → plan → submit; deterministic manifest over frozen
  SoT snapshot/baseline) and a linked **local ITSM change**
  (normal type, risk/impact/implementation/verification/backout
  plans generated from the intent, `noCi` with reason — targets
  are SoT devices, not ITSM CIs). Status becomes
  `awaiting_approval`. Nothing executes.
- **Idempotency:** same pinned commit + same intent hash
  re-reconciled is a no-op (`idempotent:true`, no duplicate
  changeset/ITSM change). A changed intent (new commit or edited
  file) creates a **new** changeset + ITSM change; the previous
  pair stays as history. If the changeset went `stale` (SoT
  baseline moved), re-reconcile replans + resubmits the **same**
  changeset (spine clears the old approval) back to the gate.
- **Approval gate (existing paths, unchanged):** spine SoD
  approve (`spine.changeset.approve`, approver ≠ creator, bound
  to manifest hash) **and** the ITSM change approval
  (`itsm.change.requestApproval` + `decideApproval`).
  `gitops.status` reports `effectiveStatus:"approved"` only when
  both are in.
- **Execute:** `gitops.execute` refuses unless the changeset is
  approved **and** the ITSM change approval is approved, then
  runs `spine.run.start` (leases/fencing/write-ahead journal/
  driver, idempotency key `gitops-run:{changesetId}`).
- **Verify:** if the intent names an assurance check
  (`assurance: "slug"` or `{"slug": ...}`), it runs after a
  completed run and the verdict is recorded. `pass` →
  `completed`; `fail`/`unknown`/check-could-not-run →
  `recovery_required` (unknown is never a pass). With no check
  configured, verification is recorded as
  `{"state":"not-configured","source":"spine-run"}` — a completed
  run is never dressed up as a check pass.
- **Recover:** failed/partial/unknown runs and assurance
  fail/unknown land in `recovery_required` with a journal entry.
  **Never blind rollback** — a human reconciles via
  `spine.run.reconcile` and, if needed, `checks.rollback`.
- **Local drivers only:** `noop | config-push | ansible-local`.
  Intent drivers `awx-remote` / `netbox-writeback` are refused
  in local mode with a clear error; use the spine directly with
  the optional external adapter if you really want them.
  (config-push/ansible-local keep their existing honest
  lab-simulated transport status — see 15/16.)

## Intent JSON schema (v1)

```json
{
  "schemaVersion": 1,
  "title": "Baseline change",
  "description": "optional",
  "driver": "noop",
  "targets": ["sw1", {"device": "pune-1/sw2", "wave": 2,
                      "payload": {"simulate": "ok"}}],
  "vars": {"site": "pune-1"},
  "secretRefs": ["device/enable"],
  "templateRef": "optional opaque ref frozen into the manifest",
  "maxFailPercent": 0,
  "assurance": {"slug": "device-up"}
}
```

Unknown fields are refused. `title` required (≤200 chars);
`targets` 1..=500 device names (resolved in local SoT) or
`{device, wave, payload}` objects; `vars` an object;
`secretRefs` reference **names only** (values are secret-scanned
and refused); `maxFailPercent` 0..=100; `assurance` optional
check slug run as the post-execute verification.

## RPCs (6) and permissions

Reuses spine permissions — no new permission. Reading intent
additionally requires `git:read`; creating the ITSM change goes
through the caller's session, so `itsm.change:write` is enforced
by the ITSM module itself.

| Method | Permission | Notes |
|---|---|---|
| `gitops.pipeline.create` | `spine:write` | `{name, repo, path, ref?}`; repo must exist in built-in Git; name unique |
| `gitops.pipeline.list` | `spine:read` | `{limit?, status?}`; reports `localOnly`, local drivers, refused external drivers |
| `gitops.pipeline.get` | `spine:read` | `{id}` or `{name}` |
| `gitops.reconcile` | `spine:write` + `git:read` | observe + plan + ITSM link; stops at approval gate; idempotent per commit+intent hash |
| `gitops.execute` | `spine:write` | refuses unless spine **and** ITSM approvals are in; runs + verifies |
| `gitops.status` | `spine:read` | pipeline + `effectiveStatus` + changeset/ITSM state + last 50 journal events |

Pipeline rows carry `commit`, `intentHash`, `changesetId`,
`itsmChangeId`, `runId`, `assuranceSlug`, `verification`,
`lastError`, `version`, timestamps. Every transition is
journalled in `gitops_events`, audited, and emitted as a
`gitops.*` event (registered in `event_schemas`, so Queen can
carry it as a notification — notification only, never an
instruction).

## Tables (migration v54)

- `gitops_pipelines(id, name UNIQUE, repo_id, repo_slug, path,
  ref_name, commit_sha, intent_hash, changeset_id,
  itsm_change_id, run_id, assurance_slug, status,
  verification_json, last_error, created_by, created_at,
  updated_at, last_reconciled_at, version)`
- `gitops_events(id, pipeline_id, event, state, payload_json,
  actor, created_at)` — append-only journal.
- 6 `gitops.*` event schemas. No new permissions (99 unchanged).

## Honest limits

- Reconcile is operator-triggered (RPC/GUI button); there is no
  background poller watching the ref yet.
- One intent file per pipeline; no directory/glob ingestion, no
  PR validation hook.
- Approval is two existing gates, not a single merged approval;
  the ITSM change lifecycle after execute (close/verify in ITSM)
  is not auto-advanced — the pipeline records its own
  verification outcome.
- Live E2E on the server (real repo/SoT/devices) is not yet run;
  covered by `rust/tests/gitops_tests.rs` over real stdio RPC +
  real git binary.
