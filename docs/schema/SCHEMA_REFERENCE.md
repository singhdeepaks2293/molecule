# Molecule — Schema Reference (central index)

**Scope:** every schema, JSON contract, YAML config, and intent in the Molecule repo,
documented from the code at **HEAD `d078154`, schema v22** (GitHub issue #14); migration v24 added for Automation Studio Phase 1 (issue #26).
**Generated:** 2026-12-03, refreshed 2026-12-04, from committed code only. The
repo tree is clean at this HEAD (the #13/#17/#21 work is committed); the
first draft's working-tree divergence (the #13 facts fix in flight) is
resolved — the facts contract is committed code now.

**How to use this file:** this is the index and the consolidated picture. The detail
lives in the per-area files in this directory. Every count below was verified by
counting the code, not by copying a doc.

## Files in this set

| File | Area | Contents |
|---|---|---|
| `01-json-rpc-methods.md` | JSON-RPC API | Full 430-method inventory, envelope, auth model, detailed shapes for auth/relay/workflow/events/search |
| `02-events-kafka.md` | Events & Kafka | 22-field envelope, 424-type registry (full list), 20 topics, 549-entry catalogue, outbox/DLQ, ECA |
| `03-relay-facts-checks.md` | Relay, facts, checks | 38 relay methods, 19 checks methods, 9 TextFSM templates, 2 check packs, three-layer facts contract (as implemented in #13), fortios platform (v0, EXPERIMENTAL) |
| `04-migrations-rbac.md` | Migrations & RBAC | v1–v22 + v24, 122 tables at v24, 54 permissions, role grants |
| `05-workflow.md` | Workflow engine | Engine shapes, 9 seed workflows verbatim, NEVER list, 21 workflow methods, Rust-owned catalogue (Phase 1), reconciliation (Phase 2 W7) |
| `06-configs-intent.md` | Configs & intent | 22 config files, 28 env vars, 4 intents, verify harnesses |

## Verified inventory counts

| Area | Count | How verified |
|---|---|---|
| JSON-RPC methods | **430** | Two independent counts at the pre-W7 HEAD: `is_known_method` literals (handlers.rs:196–631) and `dispatch` arms (handlers.rs:633–1358; 398 single arms + 1 grouped arm routing 19 methods to `checks::dispatch`). W7 amendment (2026-12-06): re-counted at the W7 HEAD — **421** distinct names in `is_known_method` (`workflow.` 17 → 21). #35 amendment (2026-12-06): re-counted at the #35 HEAD — **430** distinct names in `is_known_method` (new `update.` namespace, 9 methods). `app.updateRun` is main-process-only, not an engine method. The line spans above predate W7 (full refresh is W11). |
| Method namespaces | **20** | `itsm.` 173, `intel.` 45, `relay.` 38, `aaa.` 35, `integration.` 30, `workflow.` 21, `events.` 14, `search.` 12, `auth.` 11, `checks.` 10, `textfsm.` 9, `users.` 7, `update.` 9, `roles.` 4, `sessions.` 3, `app.` 2, `audit.` 2, `policies.` 2, `settings.` 2, `health.` 1. No `kafka.*`, `admin.*`, or `molecule.*` method namespace exists |
| Event envelope fields | **22** | events.rs; all v1, `schema_id = <type>/v1` |
| Event registry types | **424** | 424 `INSERT INTO event_schemas` lines, 424 unique names, 0 duplicates. Split: v7 141, v9 3, v15 4, v16 20, v17 181, v18 58, v19 16, v20 1. 213 emitted / 211 registered-not-yet-emitted |
| Kafka topics | **20** | For registered events (28 distinct topics named in the catalogue incl. 8 proposed-only). `topic_for()` returns `None` for all §5 families |
| Catalogue entries | **549** | 424 registered (`exportable: true`) + 125 proposed (`exportable: false`) |
| Relay methods | **38** | health 1, job 4, group 7, node 5, hostkey 3, evidence 4, endpoint 5, device 7, platform 2 |
| Checks methods | **19** | `checks.pack.*` 7, `checks.precheck.run` + `checks.run.*` 2, `textfsm.template.*` 8, `textfsm.coverage` 1 |
| TextFSM templates (built-in) | **9** | ios-xe: show_version, show_inventory, show_ip_interface_brief, passwords; eos: show_version, show_inventory, show_ip_interface_brief; fortios (v21): get_system_status, get_system_interface; + 2 seeded packs (`pack_password-encryption`, 4 pre + 3 post checks; `pack_fortios-device-health`, 5 pre + 2 post checks) |
| Migrations | **27 entries** (v1–v22 + v24–v27; v23 reserved for issue #9, no v23 migration) | `MIGRATIONS` static; `latest_version()` = 27; fresh-DB test applies exactly [1…22, 24…27]. #35 amendment (2026-12-06): v25–v26 (W8, workflow events) and v27 (#35, `update_operations` + `update:admin` grant) added; the per-migration detail in `04-migrations-rbac.md` is W11's work. |
| Tables at v24 | **122** | 121 `CREATE TABLE`s + runner-owned `schema_migrations`, + 1 FTS5 virtual table (`search_documents_fts`). (Table count at v27 not re-counted — W11.) |
| RBAC permissions | **54** | `ALL_PERMISSIONS` (engine.rs:31–86), exactly 54 literals. #35 amendment (2026-12-06): `update:admin` added (Admin-only); the prior count of 52 in this row was already stale (the file row said 53). |
| Built-in roles | Admin **54** (all, by reference) / Operator **27** / Read-Only **15** / Approver **10** | Counted from `BUILTIN_ROLES` (see Discrepancies C-1: `01-*.md` says 29/16 — wrong) |
| Seed workflows | **9** | Migration v16, all v1, enabled; see `05-workflow.md` for verbatim definitions |
| Workflow RPC methods | **21** | handlers.rs dispatch (17 pre-W7 + `workflow.reconcile`, `workflow.resume_compensation`, `workflow.releaseRelaySlot`, `workflow.abandon_compensation`) |
| Config files | **22** | 20 strict config files + 2 config docs, + 20 script/harness files |
| Environment variables | **28** | Distinct vars with read sites, incl. `MOLECULE_RELAY_*`, `MOLECULE_DATA_DIR`, `MOLECULE_WEB_PORT` |
| Intent objects | **4** | AAA intent (implemented, Phase C); change intent (Step 15, no JSON schema); A1 first intent (open, no shape); Step 17 `{{ intent.* }}` template vars (docs-only) |

## Key contracts at a glance

### JSON-RPC envelope
stdio NDJSON transport. Success: `{"apiVersion":"1","ok":true,"data":…}`.
Handler errors are `ok:false` (not JSON-RPC errors); true JSON-RPC errors
(−32700/−32600/−32601/−32602) are transport-level only. 16 `ErrorCode`s in
`rust/src/error.rs`. Auth: `Engine::require_session` (engine.rs:761) — pending
sessions rejected, `must_change_password` gate, idle/expiry, denial recording.
Unknown methods are rejected; see `01-json-rpc-methods.md`.

### Event envelope
22 fields, all v1. Dedupe key is `event_id` (UUID v4 — **not** v7, see D-9 in
`02-events-kafka.md`); `trace_id`/`idempotency_key`/`data_classification` are
stored-only, never read by code, never set by emitters. Payload validation:
registry + allow-list (12 family slices + 43 `COMMON_KEYS`) + recursive
key-only secret scan (fail-closed, never stripped) + 256 KiB cap. No separate
DLQ table — dead-letter is a status value on the outbox/delivery rows. Only
`NoopProducer` ships (`kafka = []` empty feature); rdkafka 0.39.0 is
**conditionally approved as a direction** (OPEN-13,
`docs/itsm/MOLECULE_ITSM_OPEN_DECISIONS.md:1475` — "RESOLVED — APPROVED
DIRECTION, CONDITIONAL (conditions not yet verified; no crate added;
implementation NOT authorized)"), but the producer is still not built
(see Discrepancies C-4, corrected in this refresh).

### Inventory facts — the implemented three-layer contract (issue #13)
**At HEAD (committed, `da99717`):** three-layer facts object, produced by the
worker and emitted **top-level** on the per-target entry. Envelope
`{schema_version: 1, vendor, platform}`; (1) `common` normalized facts
(`model`, `serial_number`, `os_version`, `hostname`, `interfaces[]`
snake_case, `management_addresses`, `hardware_inventory`,
`software_inventory`); (2) `vendor_specific` nested by vendor then
platform (`{cisco: {ios-xe: …}}`, `{arista: {eos: …}}`,
`{fortinet: {fortios: …}}`); (3) `source` — per-command parser outputs
retained (`raw_inventory`), raw command text in evidence only. The engine
validates v1 objects as-is (identity gate: schema_version 1 + vendor +
platform + `common.model` + `common.serial_number`) and normalises legacy
flat objects (top-level or `details.facts`) on ingest and on read — no
stored rows rewritten. A facts object without identity is refused
fail-closed; `compareBaseline` never accepts null/missing facts and
compares `vendor_specific` only when vendor/platform/schema match
(`vendorSpecificCompared` flag). Full detail in `03-relay-facts-checks.md`
§B. The pre-#13 flat shape (`details.facts` only, worker `version` vs
engine `platformVersion`) is gone: the worker emits `os_version` top-level
and the fake worker has four modes (`three-layer` default, `details-only`,
`none`, `malformed`). FortiOS facts come from `get system status` +
`get system interface` (§B.5).

### Migrations v1–v24 (v23 reserved for issue #9; one line each; full detail in `04-migrations-rbac.md`)

| v | What it added |
|---|---|
| 1 | Phase C AAA schema — users, roles, sessions, audit, secrets, approvals, policies, services, accounting (15 tables) |
| 2 | ITSM Step 2: native incident management + outbox (8 tables) |
| 3 | ITSM Step 3: change management (12 tables) |
| 4 | ITSM Step 4: problems, requests, CMDB, catalog, SLA, knowledge (24 tables) |
| 5 | Fix: `updated_by` on `itsm_sla_policies` / `itsm_sla_calendars` |
| 6 | Fix: `skipped_reason` on `itsm_request_tasks` |
| 7 | ITSM Step 5: event envelope + registry (141 types), ECA rules (4 seeded), Kafka config (6 tables) |
| 8 | ITSM Step 6: global search (SQLite FTS5), versioned search mappings; `itsm.incident.sla_breached` superseded (4 tables) |
| 9 | ITSM Step 7: adapter framework — 10 platforms seeded (11 tables) |
| 10 | ITSM Step 8: 7 adapters flip to implemented v1.0.0 (no new tables) |
| 11 | ITSM Step 9: intelligence foundation — provider + use-case registries (8 tables) |
| 12 | ITSM Step 10: Laya prototype — checkpoint identity + harness runs (2 tables) |
| 13 | ITSM Step 11: Elasticsearch provider — config + state (4 tables) |
| 14 | ITSM Step 12: advanced intelligence — comparisons + calibrations (3 tables) |
| 15 | ITSM Step 13: hardening — `must_change_password`, security-event acknowledge, `molecule.security.user_deleted` (no new tables) |
| 16 | ITSM Step 14: workflow foundation — definitions/instances/steps/timers/signals, 9 seed workflows, 20 `molecule.workflow.*` events (5 tables) |
| 17 | Kafka catalogue expansion — 181 new event rows (185 proposed − 4 drops), 3 nullable outbox envelope columns (no new tables) |
| 18 | ITSM Step 16: Local Relay (lab-only) — endpoints, platform facts, credentials, capabilities, groups, jobs, evidence (10 tables) |
| 19 | ITSM Step 17: pre/post checks + TextFSM — packs, runs, results, snapshots, templates, allowlist (8 tables) |
| 20 | Step 17 release: credential rotation — `device_credentials` rotation columns, `relay_jobs.credential_id`, `molecule.relay.credential_rotated` (no new tables) |
| 21 | Issue #17: FortiOS as a Relay platform (v0, EXPERIMENTAL) — fortios capabilities row (`verified_at` NULL), 2 builtin FortiOS TextFSM templates + versions (7.4.x, Drones DRN-FGT), `pack_fortios-device-health` v1 (published), 3 allowlist rows, `relays.capabilities_json` column for worker capability advertisement (no new tables, no new event types) |
| 22 | Issue #15: seeded relay steps missing capability — `workflow_definitions` gains version-2 rows for `wf-standard-change-execution` and `wf-emergency-change` (their relay step now carries `capability: config.backup`); v1 rows kept (definitions are append-only); `validate_step` refuses relay steps without a supported capability at authoring time (no new tables, no new event types, no new permission; issue #9 was slated for v22 and moves to v23) |
| 24 | Automation Studio Phase 1 (issue #26): Rust-owned workflow catalogue + definition schema version — `workflow_definitions.schema_version` (`0` legacy / `1` canonical `molecule-flow/1`), new `workflow_catalogue` table seeded with catalogue v1 (13 actions, 13 NEVER entries, 3 control steps, 4 trigger types, 9 expression operators, 4 Relay capabilities); `workflow.catalog.get` RPC; v23 stays reserved for issue #9 (no new event types, no new permission) |

Runner: one transaction per migration, SHA-256 checksum gate, v1 Phase C
baseline adoption, abort on failure. `Engine::open` re-seeds role grants at
every startup (so adding a built-in permission needs no migration).

### Workflow engine (one paragraph; full detail in `05-workflow.md`)
Definitions carry `trigger_json` (eventType + optional condition
field/op/value) and `steps_json` (steps with key/type/params/maxAttempts,
`resultsFrom`/`policyFrom` references, compensation). 13 action types.
`system:workflow` runs with fixed permissions (`itsm.change:read/write`,
`itsm.sla:read`) behind a 13-entry NEVER list plus `aaa.*` / `*secret*`
pattern rules. Idempotent start via `UNIQUE (definition_id,
trigger_event_id)`; retry backoff `2^(n-1)`, 60 s cap; chain-depth 5 + loop
guard. Two seed relay steps pass `params: {}` but `submit_for_workflow`
requires a `capability` param — they cannot succeed as seeded (see
Discrepancies C-8).

### Configs & intent (one paragraph; full detail in `06-configs-intent.md`)
Compose: `docker-compose.yml` (engine?), `docker-compose.web.yml`
(`http://localhost:8080`, named volume `molecule-data`), ES/OpenSearch
deploy compose files. No `.env*` files exist; no electron-builder config
exists anywhere (Step 13 recommends v26 Linux-first, not adopted); no
`relay/pyproject.toml` (pins + lockfile only). 28 env vars incl.
`MOLECULE_RELAY_PYTHON` / `MOLECULE_RELAY_DIR` / `MOLECULE_RELAY_GROUP`
(default `rg-lab`, hard-coded in both engine and worker). Intents: AAA
intent implemented (Phase C, `kind`/`action`/`target` required, unknown keys
rejected; policy rules are opaque JSON); change intent has no JSON schema;
A1 first intent is an open decision; Step 17 `{{ intent.* }}` vars are
docs-only. W3/W4/W5, R1/R3/R4/R6/R7, P4 are Step 15 open decision items,
not intents.

## Consolidated discrepancies

68 discrepancies were recorded across the per-area files (01: 6, 02: 11,
03: 15, 04: 14, 05: 10, 06: 12). The ones that change what a reader should
believe, consolidated and de-duplicated (full text lives in the per-area
files under the same numbers):

**C-1 — Role totals disagree between this set's own files — FIXED in
this refresh.** `01-json-rpc-methods.md` said Operator 29 / Read-Only 16.
`04-migrations-rbac.md` says 27 / 15 (script-counted). Recounted from
committed `BUILTIN_ROLES` (engine.rs) for this index: Operator **27**,
Read-Only **15**, Approver 10, Admin 52. `04` was correct; `01` is now
fixed (including the Operator enumeration, which now lists all 27 grants
with `device:backup:read` added).

**C-2 — Stale totals in README and docs.** README "358 total" (lines
2003/2070) is a historical Step 14 count; current is 430 (README line 12 says
415 — the 2026-12-03 Step 17 status line, not yet refreshed; Phase 2 W7 adds
4 workflow methods to the 417 verified at the pre-W7 HEAD; #35 adds 9
`update.*` methods to the 421 verified at the W7 HEAD). Event catalogue doc §18 says 349/502/17 topics/156 emitted; true
figures are 424/549/20/213. Step 15 ground truth (358 methods,
`relay.job.submit` refuses) is stale at HEAD.

**C-3 — Permission matrix doc is a dated Step 1 note, framed as current.**
§0 "engine enforces exactly 13 permissions" (now 52); it omits 11
permissions (`workflow:*`, `relay:*`, `checks:*`); it lists `ml:configure`,
which exists nowhere in `rust/src/` (real permission is `intel:admin`); it
marks Operator/`itsm.sync:manage` as OPEN-5 though the code grants it; it
claims adding a built-in permission needs a migration (re-seed at startup
makes that false); it cites `ensure_not_last_active_admin` as living in
`engine.rs` (it is in `handlers.rs:2504`) and never mentions the last-admin
guard. Approver/`itsm.incident:read` shows granted while the note admits
"NOT YET IMPLEMENTED" — code confirms it is not granted.

**C-4 — rdkafka 0.39.0 conditional approval — CORRECTED in this refresh:
the approval exists.** The first draft claimed no conditional approval
exists in the sources (it had checked only the four event-system docs and
the Kafka evaluation doc, which recommends rdkafka as "proposed, NOT
decided"). That was wrong: `docs/itsm/MOLECULE_ITSM_OPEN_DECISIONS.md:1475`
(decisions table, row 5, OPEN-13) records "Kafka client `rdkafka 0.39.0`
approved **conditionally** on dependency, licensing, compatibility, security
and build verification — RESOLVED — APPROVED DIRECTION, CONDITIONAL
(conditions not yet verified; no crate added; implementation NOT
authorized)". The approval is real but narrow: it authorises the *direction*
only. No crate is added, no producer code is built, and `rust/Cargo.toml`
still has an empty `kafka = []` feature — `NoopProducer` still ships. Do
not file a new issue for this; the staging text is fixed in this commit.

**C-5 — Facts defects — RESOLVED in #13 (commit `da99717`); two
follow-ons remain open.** The #13 defect (engine reads top-level
`entry["facts"]`, real worker wrote `details.facts` only; worker emits
`version`, engine reads `platformVersion`; committed Step 15 doc §4.4
had no `facts` field while `relay.rs` already read `entry["facts"]`) is
fixed: the worker emits the three-layer facts top-level with
`os_version`, the engine validates/normalises on ingest, and the design
doc §4.4 carries the contract. Live verified (#13 E2E 48/0, #17 live
48/0). Still open: EOS `show version` ntc template cannot parse Drones
EOS output (03 D-14); `config.diff` is implemented in the worker but
refused by the engine — now tracked as issue #17 finding (o), needs a
Step 18 plan — and `interface.status` is claimed by the Step 17 doc but
does not exist (03 D-4).

**C-6 — Step 14 workflow doc is stale on Relay and the NEVER list.**
Doc §§5/7/9/13 still say simulated relay / `RELAY_NOT_IMPLEMENTED`; HEAD
does a real synchronous `relay::submit_for_workflow`. §4 paraphrases the
NEVER list with non-existent strings (`itsm.change:approve`,
`itsm.approval:decide`) and omits 9 entries + pattern rules. The drift seed
trigger is misprinted as `itsm.change.ci_conflict_detected` vs the seed's
`itsm.cmdb.ci_conflict_detected`.

**C-7 — "NOT IMPLEMENTED" headers on implemented systems.**
Architecture/ECA/Consumer-Contract docs still say NOT IMPLEMENTED though the
event system exists. Step 17 design §9/§10/§11 still labelled PROPOSED
though v19 implements them.

**C-8 — Seed workflows cannot succeed as seeded.**
Both seed relay steps pass `params: {}` but `submit_for_workflow` requires a
`capability` param. `automation.render` still returns
`UNSUPPORTED_CAPABILITY` at HEAD despite "lands in Step 17".

**C-9 — README security-events claim — FIXED in this commit.**
"Security Events (read-only — no acknowledge method exists)" was false:
`aaa.securityEvents.acknowledge` exists (handlers.rs:837). The README's
current-state feature list (line 196) now reads "Security Events
(acknowledgeable — `aaa.securityEvents.acknowledge`)"; the dated Phase D
open-items paragraph (line 2585) carries a Step 13 closure note; line
2785 already carried its Step 13 CLOSED annotation and was left alone.
See 01 discrepancy #1.

**C-10 — Evidence/ACK limit mismatches.**
Engine 5 MiB/job vs worker 10/50 MiB; 20 s vs 60 s. `topic_for()` comment
promises an `itsm.*` fallback to the incidents topic that the code does not
have (returns `None`). Read envelope adds `status`/`attempts`/`dispatched_at`/
`last_error` + v17 fields the Architecture §4 proposal lacks (and it says
`dispatched_at` is *not* in the envelope). `aggregate_sequence` is keyed on
`entity_id`, not `aggregate_id`.

**C-11 — Contract-only behaviour presented as code.**
Gap-pause, `Retry-After`, 24 h bound, retention/purge are contract only.
Consumer Contract's `molecule.security.user_deleted` gap is closed (v15
registers it); its §10.2 topic divergence is resolved. Catalogue doc payload
tables propose free-text fields the engine allow-list forbids.
`event_id` is UUID v4, not the recommended v7.

**C-12 — Config/docs hygiene.**
ES/OpenSearch healthchecks embed fallback default passwords despite "change
before first start". `aaa.policies` rules have no schema despite being called
"intent policies". The 20 v16 `molecule.workflow.*` event types are listed;
the 14 extra v17 workflow types are registry rows only, with no engine
behaviour. EDA doc is pre-implementation research (no outbox, time-window
conditions, assign/create-task example — none built).

**C-13 — Working-tree divergence — RESOLVED.** The 7 files modified in
the working tree during the first draft (relay.rs, capabilities.py,
test_capabilities.py, fake_relay_worker.py, relay_step16_tests.rs,
test_step17.py, Step 15 relay design doc) are all committed now
(#13 `da99717`, #17 `53ecca9`, #21 `3675af7`); the tree is clean at HEAD
`3675af7`. The three-layer contract in this set is committed code, not a
specification, and the Step 15 doc's §4.4 top-level mandatory `facts`
note is committed text.

## Consolidated "not documented"

Items no per-area file could document from the code (see the per-area
"Not documented" sections for the full lists and reasons):

- Per-method request/response shapes for all 173 `itsm.*`, 45 `intel.*`, 30
  `integration.*`, 35 `aaa.*`, and the users/roles/sessions/audit/policies/
  settings methods (inventory only — full shapes would be a second pass of
  similar size).
- Per-type payload tables for all 424 event types; per-type `compatibility`
  notes; individual catalogue `notes`/`trigger` strings.
- JSON blob contents (`rules_json`, `trigger_json`, `steps_json`,
  `parameters_json`, …) except where a seed is quoted verbatim.
- `relay_jobs.phase` values; idempotency-key generation/replay; hostkey
  trust-duplicate/rotate semantics; group/node suspend/revoke state machines;
  whether a rejected job is stored `rejected` vs `failed`; rotate `policy`
  value set; `checks.pack.test` shape; full CRUD shapes for pack/template
  methods; Step 17 §6.3 cross-check.
- `workflow_steps.input_ref` (never written); `state_json.stepResults`
  (initialised `{}` but never read/written); step status `skipped` (checked,
  never written); compensation `Waiting` outcome and retry semantics;
  notification delivery channel; `human.task` queue model;
  `automation.render` params beyond the seed's `templateRef`; full
  `change_execution_facts` return contract.
- Whether a `relay-job-result` signal advances a waiting workflow instance
  (the Relay function inserts the signal row + event but does not update the
  step row or advance, as read).
- `device:backup:read` has no enforcement call site anywhere in `rust/src/`
  (definition + role grants only).
- SoD R2/R3/R5/R6/R7 enforcement sites; the v20 `credential_rotated`
  emission site; full method→permission map.
- A1 first-intent shape (unpicked); any change-intent JSON schema (none
  exists); AAA policy rule contents (opaque, no schema); whether the Step 17
  evaluator exposes an `intent` object at runtime (0 code hits).
- ES/OpenSearch default password literals (deliberately not quoted);
  assertion-level detail per verify script; lockfile entry-level contents;
  Kafka topic configuration (partitions/retention/ACLs — nothing in code);
  inbound/adapter event shapes (no producer exists in the sources);
  Laya/intel and search-indexer internals; full `itsm.outbox.replay`
  semantics; `users.delete` existence.
- Any live-device verification beyond the facts/fortios/local-worker
  runs: the #13 E2E (48/0, both Drones flavours), #17 live test (48/0,
  Drones FortiGate) and #21 live check (34/0) verified the shapes in 03
  against real running devices; all other shapes are from committed code
  only.

## Versioning notes

- **Schema version:** v24 (`MIGRATIONS` tops out at 24; `latest_version()`
  returns 24; fresh-DB test applies [1…22, 24]). Runner: one transaction per
  migration, SHA-256 checksum gate.
- **Event schema:** all v1 (`schema_id = <type>/v1`); one supersession
  (`itsm.incident.sla_breached` → `itsm.sla.breached`, v8).
- **Facts schema:** versioned at HEAD — the three-layer contract carries
  `schema_version: 1`; legacy flat facts are normalised on ingest and on
  read (no stored rows rewritten). One open refinement: no per-field
  `missing` / `unsupported` / `failed` / `collected` state vocabulary
  (absence is the only signal).
- **Check packs / TextFSM templates:** versioned (pack versions, template
  versions); 9 built-in v1 templates seeded (7 in v19, 2 fortios in v21);
  2 seeded packs v1 (password-encryption v19, fortios-device-health v21).
- **Workflow definitions:** versioned rows; 7 seeds are v1, 2 seeds are v2 (`wf-standard-change-execution`, `wf-emergency-change` — issue #15, migration v22). Definition schema versions (Phase 1, migration v24): `schema_version` 0 = legacy, 1 = canonical `molecule-flow/1` (strict keys, pinned `actionVersion`, secret-scanned params); the Rust-owned catalogue lives in `workflow_catalogue` (v1).
- **Search mappings:** versioned (`search_mappings` v1 seeds in v8).
- **API:** `apiVersion: "1"` on every response; no per-method versioning.
