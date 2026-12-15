# 23 — GitOps local E2E (#82, schema v54; running-config-in-Git v55; user-VLAN scenario v56)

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
  changeset/ITSM change). Commits Molecule itself makes to the
  watched branch (running-config snapshots, scenario merge)
  advance the stored `commit_sha`, so re-reconcile after a
  completed execute stays idempotent instead of double-firing
  (#95); an external commit still reconciles. A changed intent
  (new commit or edited file) creates a **new** changeset + ITSM
  change; the previous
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
- **Local drivers only:** `noop | config-push | ansible-local |
  relay-apply`. `relay-apply` is the real-device driver: one
  Relay `config.apply` job per target (typed ops only
  `set_hostname|set_interface_description|set_ntp_server`,
  `shadow|real`, real requires `canary:true`, `planRef` =
  changeset, `relayConfigApply` flag + kill switch gated,
  max-fail 0, executor needs `relay:submit`). Target payload:
  `{ciId?, endpointId?, apply:{mode,canary,ops}}` — `ciId`
  defaults to the unique CMDB CI with the device's name
  (absent/ambiguous fails closed). `config-push` remains
  lab-simulated and never touches a device.
  Intent drivers `awx-remote` / `netbox-writeback` are refused
  in local mode with a clear error; use the spine directly with
  the optional external adapter if you really want them.
  (config-push/ansible-local keep their existing honest
  lab-simulated transport status — see 15/16.)
- **Running config in Git:** intent `runningConfig` (bool or
  `{enabled,path}`; path must contain `{device}`, default
  `devices/{device}/running-config.txt`) keeps device running
  config in the **same built-in Git repo**. Default ON for
  `relay-apply`, opt-in otherwise, explicit `enabled:false`
  honoured and recorded. Execute fetches a **pre-change**
  snapshot first via Relay `config.fetch` (constrained
  executor, vault credential lease; core never opens a device
  session) and commits it (one commit, all targets; unchanged
  = no empty commit). **Pre-snapshot failure fails closed: the
  device change does not run**, pipeline `recovery_required`,
  verification `unknown`. After run + assurance, a
  **post-change** snapshot is fetched/committed the same way;
  its failure also lands in `recovery_required` (change may
  have applied, Git may not hold current config — never
  `completed`, never blind rollback). Credential-bearing lines
  are redacted before commit (Relay evidence is already
  redacted at store time; GitOps redacts again and
  secret-scans; still-secret content is refused, nothing
  committed), so the committed file is the running config with
  secret values replaced by `<redacted>` — the original
  config's SHA-256 (hash only) is recorded per device.
  Snapshot branch is the pipeline ref when it is a branch,
  else `main`. Result lands in pipeline `runningConfig`
  (`pre`/`post`: state `committed|unchanged|unknown`, commit,
  branch, files, per-device path/hashes/redacted-line count)
  and in `verification.runningConfig`.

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
  "assurance": {"slug": "device-up"},
  "runningConfig": {"enabled": true,
                    "path": "devices/{device}/running-config.txt"}
}
```

Unknown fields are refused. `title` required (≤200 chars);
`targets` 1..=500 device names (resolved in local SoT) or
`{device, wave, payload}` objects; `vars` an object;
`secretRefs` reference **names only** (values are secret-scanned
and refused); `maxFailPercent` 0..=100; `assurance` optional
check slug run as the post-execute verification;
`runningConfig` as above. Real-device example:

```json
{"schemaVersion":1,"title":"Set NTP on switch1",
 "driver":"relay-apply","maxFailPercent":0,
 "targets":[{"device":"switch1","payload":{
   "endpointId":"<ssh endpoint id>",
   "apply":{"mode":"real","canary":true,
     "ops":[{"op":"set_ntp_server","address":"10.0.0.10"}]}}}],
 "runningConfig":{"enabled":true}}
```

## RPCs (7) and permissions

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
| `gitops.finalize` | `spine:read` + ITSM verify/close | scenario only: verifier (≠ executor) verifies + closes local ITSM ticket |
| `gitops.status` | `spine:read` | pipeline + `effectiveStatus` + changeset/ITSM state + last 50 journal events |

Pipeline rows carry `commit`, `intentHash`, `changesetId`,
`itsmChangeId`, `runId`, `assuranceSlug`, `verification`,
`runningConfig`, `lastError`, `version`, timestamps. Every transition is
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
- v55: `gitops_pipelines.running_config_json` (intent
  `runningConfig` config + pre/post snapshot result).
- v56: `gitops_pipelines.scenario_json` + `gitops_prs` /
  `gitops_pr_comments` (PR-lite over built-in Git); pipeline
  status CHECK expanded with `precheck_failed`/`rolled_back`
  (table rebuild).

## Part 3: add-user-vlan scenario (local inbuilt, v56)

User scenario: add user VLAN on switch01 (tag `ull`, range 10-20,
ull → VLAN 15) → PR + ticket comment + reservation inactive →
scheduled → implement at scheduled time → Cisco config via AWX →
SoT active → running config merged to main → PR + ticket closed.
Local mapping (never dressed up as the external systems):

| External | Local inbuilt stand-in |
|---|---|
| NetBox tag/VLAN/prefix | local SoT tag + `sot_vlans`/`sot_prefixes`, status `draft` = reserved/inactive → `active` |
| ServiceNow ticket | local ITSM change: draft → pending-approval → approved → scheduled → in-execution (implement) → executed → verified → closed |
| PR (Gitea/GitHub) | built-in Git intent branch + `gitops_prs` PR-lite record + comments |
| AWX push | rendered Cisco config + Ansible playbook artifacts on PR branch; actual push = Relay typed op `add_vlan` (canary, flag/kill-switch gated) |
| device/switch01 main running config | `devices/switch01/running-config.txt` on `main` |

**Baseline first (user direction 2026-12-15):** before the scenario
starts, current running config already lives on `main` at
`devices/switch01/running-config.txt`. The PR branch is based on
that main; pre/post snapshots and the final merge update that same
file in place (never create-only).

Intent:

```json
{"schemaVersion":1,"title":"Add user VLAN on switch01",
 "kind":"add-user-vlan","device":"switch01","tag":"ull",
 "vlanRange":[10,20],
 "scheduledStart":"2026-12-15T12:00:00Z",
 "scheduledEnd":"2026-12-15T13:00:00Z",
 "ciId":"<lab switch1 CI id>","endpointId":"<ssh endpoint id>"}
```

Allocation: range must be within 10-20; `ull` → 15 deterministic;
device must carry the tag in local SoT; unknown tag / out-of-range /
existing VLAN or prefix in any state fails closed. Prefix scheme
`10.0.<vlan>.0/24`, gateway `10.0.<vlan>.1`, name
`user-vlan-15-ull`. `runningConfig` must stay enabled.

Reconcile: changeset (planned after reservation so baseline
includes draft rows) + local ITSM ticket with scheduled window +
SoT reservation draft/inactive + PR branch
`intent/switch01-vlan15-<hash8>` with `config/switch01.cisco.cfg`,
`playbooks/add-user-vlan.yml`, intent copy + PR comment naming
ticket number, VLAN 15, prefix, inactive reservation, schedule.
Stops at both approvals.

Baseline commit SHA is pinned in scenario/PR comment at
reconcile. Recovery uses git diff against that pinned baseline
(`baseline..post`), never `HEAD~1` blindly (HEAD~1 only equals
baseline if nothing committed between).

Pre-checks (before push; any failure = `precheck_failed`, device
not pushed, reservation inactive, PR/ticket open, checks recorded
in pipeline + PR comment): baseline running config exists on main
at pinned commit, tag/range allocation valid, reservation draft +
prefix free, rendered config valid, endpoint active + credential
bound + trusted hostkey (SSH), device reachable via Relay
`config.fetch`, VLAN 15 not already present (exact-desired =
idempotent note, still refused over pre-existing VLAN).

Execute: refuses before/after the scheduled window (reservation
stays inactive, PR/ticket open). Inside window: ticket
approved → scheduled → in-execution (dry-run recorded from rendered
artifacts; backup ref = baseline running config on main), pre
snapshot, Relay `add_vlan {vlanId:15,name,gateway}` canary
(EOS: `interface Vlan15` SVI; IOS-XE: `vlan 15` + SVI; worker
post-checks running-config), post snapshot, then SoT VLAN+prefix
→ active, merge commit on main (PR artifacts + latest
`devices/switch01/running-config.txt`, referencing PR), PR state
`merged`/closed, ticket `executed`.

Post-checks after push: device reachable, running-config contains
`interface Vlan15`, name, SVI gateway/prefix; diff pinned
baseline → post snapshot recorded in pipeline + PR comment
(expected only VLAN lines added). If post-check FAILS: automatic
bounded rollback via typed op `remove_vlan` (only VLAN created by
this run; pre-check proved absence; never full-config replace),
re-verify VLAN gone, post-rollback snapshot committed, diff
baseline → post-rollback recorded (expected empty), reservation
back to draft/inactive-released, SoT not active, PR comment +
ticket unsuccessful, pipeline `rolled_back`. If rollback
fails/unknown: `recovery_required`, human reconcile, never claim
rolled back. `gitops.finalize` by a
different user (ITSM SoD executor ≠ verifier) verifies + closes
the ticket. Any failure: `recovery_required`, reservation stays
draft/inactive, PR/ticket not closed, never blind rollback.

Lab mapping: scenario device `switch01` (SoT/intent/PR/branch path)
maps via `ciId`/`endpointId` to lab switch1 172.24.23.6 (EOS
flavour, hostname switch1). EOS SVI `interface Vlan15` is
supported by the lab device CLI; global `vlan 15` block is rendered
only in the Cisco artifact / IOS-XE op form.


## Honest limits

- Reconcile is operator-triggered (RPC/GUI button); there is no
  background poller watching the ref yet.
- One intent file per pipeline; no directory/glob ingestion, no
  PR validation hook.
- Approval is two existing gates, not a single merged approval;
  the ITSM change lifecycle after execute (close/verify in ITSM)
  is not auto-advanced — the pipeline records its own
  verification outcome.
- Noop live E2E ran on the server 2026-12-15 (no device
  touched). The relay-apply + running-config snapshot path is
  covered by `rust/tests/gitops_tests.rs` (fail-closed pre
  snapshot, typed-op refusal, snapshot commit
  changed/unchanged/secret-refused) + unit tests (redaction,
  path, defaults) over real stdio RPC + real git binary; the
  live device run (switch1) still needs deploy + GUI Update.

## OPA policy check (#94, first slice, shadow default)

Embedded Rego evaluation (regorus 0.15.0, pure-Rust OPA policy
language interpreter; no OPA server/container) at
`gitops.reconcile` (non-idempotent path) and `gitops.execute`
(after both approvals, before schedule gate/pre-check/push).
Input is secret-free: phase, driver, target names/count, scenario
(device/tag/VLAN/range/prefix/window epochs), rendered config
lines, now epoch. Starter bundle `gitops-starter-v1`
(`rust/src/policy.rs`):

1. VLAN allocation by tag/range: `ull` -> VLAN 15 in 10-20,
   prefix `10.0.15.0/24` (same behaviour as hard-coded allocation).
2. Execute only inside scheduled window; blast radius <= 10 targets.
3. Forbidden config lines deny-list (`no aaa`, `username `,
   `snmp-server community`, `enable secret`, `ip http server`,
   `transport input telnet`).

Modes: **shadow** (default) logs every decision — allow/deny,
reasons, policy version, bundle hash, input hash — to the
`gitops_events` journal (`gitops.policy.decision`) and PR comment,
and blocks nothing. **enforce** (opt-in) denies fail-closed before
any push; a policy compile/eval error is a deny in enforce mode
and a logged deny in shadow mode. Hard gates (SoD, typed Relay
ops, canary, kill-switch, schedule, rollback) stay in Rust code;
policy can only make rules stricter. A deny reason always wins
over `allow=true`.

RPC: `gitops.policy.get` (spine:read) and `gitops.policy.set`
(spine:admin + `confirm:true`; `{mode:"shadow"|"enforce",
bundle:"<rego>"|null}` — bundle validated by compiling before
save, `null` resets to starter, custom version is
`custom-<sha256[..8]>`). Bundle must define
`package molecule.gitops` with `allow` bool + `deny` set of
strings. Stored in the existing `settings` table
(`policy.gitops.mode`/`policy.gitops.bundle`); decisions in
existing `gitops_events` — no schema migration. Pipeline
get/list/status carry the last decision as `policy`; the Spine
GitOps card shows mode + verdict + version. Honest limits: one
global bundle (not per-pipeline/site), no signed bundle or
external OPA endpoint yet, policy not evaluated on idempotent
re-reconcile.

## GUI intent editor (#96)

Changesets page → "Write intent — add user VLAN" card: form
(repo/ref/path, title, SoT device selector, tag selector,
vlanRange start/end, scheduled start/end, CI selector, Relay
endpoint selector, runningConfig toggle + path default
`devices/{device}/running-config.txt`) with live intent-JSON
preview and client validation. No terminal/git clone needed;
Git files stay view-only elsewhere.

RPC:
- `gitops.intent.validate` (spine:write) `{intent}` — server
  validation reuses the exact intent schema (`parse_intent`:
  kind `add-user-vlan` only, SoT device + tag, allocation
  `ull`→15 in 10–20, RFC3339 window end>start, runningConfig
  enabled, secret scan). Returns allocation summary
  (vlanId/prefix/gateway/window). Commits nothing.
- `gitops.intent.commit` (spine:write **and** git:write or
  git:admin) `{repo, ref?, path?="intent.json", message?,
  intent}` — revalidates, then commits pretty-printed intent
  JSON via the consumer-commit path as the calling user
  (branch protection, secret scan, audit actor; protected
  `main` still refuses Operator direct commit). Returns
  commit SHA + allocation summary + actor; GUI then offers
  Reconcile for the matching pipeline. Approvals, schedule
  gate, pre/post checks and OPA policy check are unchanged —
  writing intent in GUI grants no execution shortcut.

## PR-lite API + long execute RPC

- `gitops.pr.list` (spine:read) `{state?, pipelineId?, limit?}`,
  `gitops.pr.get` (spine:read) `{id|number}` with comments,
  `gitops.pr.comment` (spine:write) `{id|number, body}` (secret
  scan, journal + audit event), `gitops.pr.close` (spine:write)
  `{id|number, reason?}` — only `open` PRs close, reason stored
  as a comment. GUI pipeline card shows Close PR for open PRs.
- Web RPC timeouts: generic 20s, but `gitops.execute` gets
  1800s and reconcile/finalize 300s in `scripts/web-server.mjs`.
  Execute chains Relay jobs (600s wall clock each); the 20s
  budget previously returned 502 while execute completed
  server-side. Engine dispatch stays serialised.
