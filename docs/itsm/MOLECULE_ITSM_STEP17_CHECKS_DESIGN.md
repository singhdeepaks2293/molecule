# Molecule ITSM — Step 17 Checks Design (pre/post checks + TextFSM templates)

**Status: DESIGN ONLY — NOT IMPLEMENTED. 2026-12-03.**
No code, no migration, no dependency, no install, no repo modification
outside this document is authorized by this document. It is the design
that Step 17 (`precheck.run`) and Step 18 (`verify.run`) will build
from, once the user approves implementation separately. Step 17's
dependency approvals (TextFSM, Jinja2, NAPALM pins) are per dependency,
not per step, under the standing project rule.

**Decisions already made (recorded here, not re-asked).**
These were decided in the 2026-12-03 discussion with the user and are
the constraints this design builds on; they are not open items.

- **Checks are data, never scripts.** Check packs are YAML/JSON,
  versioned, stored in the engine. The workflow-definition-as-data
  rule applies: no free-form command, no shell, no scripting language
  in a check. A check that cannot run reports `unevaluated`, never a
  fake pass.
- **Pre-checks run twice.** Once at change creation (dry-run) and
  once immediately before apply (mandatory, fail-closed — a failed
  pre-check blocks the apply; no override except a fresh approval).
- **Post-checks run twice.** Once immediately after apply, and once
  as a soak check minutes later (BGP/OSPF convergence). `verify.run`
  checks network state, not just config text (A-9).
- **Post-check failure: halt, never silent auto-rollback.** The
  change halts in a `verification failed` state, the executor is
  notified, and rollback is offered as a one-tap decision with the
  pre-change backup in hand. The ONE exception is lockout-risk
  (management reachability lost), which earns auto-rollback.
- **Three layers.** Template packs own the shape; the change fills
  in parameters; the CI supplies per-device expected values
  (baselines). A change runs the pack version it was approved with,
  not whatever the template says today.
- **Check language.** Fact assertions over structured facts
  (`bgp.neighbors[65002].state == established`) plus output
  matchers (strict regex over show output) for the long tail. Both
  go through the Core whitelist — no arbitrary commands.
- **Every check run produces evidence.** One outbox event, one audit
  row, and content-addressed evidence (check name, expected vs
  observed, the output judged).
- **Authoring.** Dual editor (form for the common case, YAML for
  full control); parameters declared once and referenced with
  `{{ }}`; test against a lab device before publish; publish is
  versioned, audited, frozen.
- **TextFSM runs in the Python Relay worker.** The Rust engine never
  parses CLI text; it only evaluates assertions. TextFSM is a new
  Python dependency for Step 17, alongside Jinja2 and NAPALM —
  pinned, hash-locked, licence-reviewed (Apache 2.0, to be verified
  at the Step 17 dependency review). ntc-templates is the starting
  point for common commands (curated subset, pinned version);
  Molecule-specific templates are written in-house.
- **Template resolution: device > group > global > built-in.** The
  check pack names only `parse: <name>`; the engine resolves the
  effective template at job time.
- **Overrides.** The user duplicates the built-in template (readable,
  never edited in place), edits, test-parses against captured
  failing output, publishes. Regression rule: the override must
  still parse the built-in's passing samples, or explicitly mark
  them out of scope.
- **Secret-capture validation at publish.** Value-name denylist
  (`password`, `passwd`, `secret`, `key`, `community`, `hash`,
  `token`, `credential`, `private`) plus no free-form capture
  (`\S+` / `.+`) positioned after a `secret` / `password` keyword
  unless the pattern is narrow (a digit or a known enum). The
  password template passes because it captures only the type
  digit. Runtime backstop: Step 16 redaction + secret-canary test,
  extended to parsed output. For commands that can return secrets
  (`show running-config`), evidence stores parsed rows + a hash of
  the raw output, never the raw text.
- **Envelope hashing.** The engine includes template id + version +
  SHA-256 in the job envelope; the worker verifies the hash before
  parsing and refuses on mismatch (fail-closed, event recorded).
  Evidence for parsed facts carries the same three fields. The
  worker caches by id + version + hash, never by name alone.
- **Staleness.** Each override records the built-in version it was
  written against. A built-in update flags overrides for that
  command "built-in updated — re-test" (versions shown) but they
  keep working; the author confirms or retires.
- **Missing template: `unevaluated`.** A fourth check status
  alongside pass/fail/skip, never a pass. It follows the check's
  severity (block blocks, warn warns, halt halts). `all_pass`
  treats it as not-ok. Raw output is still collected as evidence.
- **No-template resolution paths.** Line-matcher fallback (no
  template needed), write a template (seeded from captured output),
  and a per-platform coverage view listing commands with and
  without parsers.
- **Allow-list only.** Templates exist only for commands on the
  platform's allow-list; a template for an arbitrary command is not
  a way to smuggle an arbitrary command past the Relay contract.

**Scope of this document.** The check model (§2), the check language
(§3), pre-checks (§4), post-checks (§5), execution through the Relay
(§6), TextFSM templates (§7), authoring (§8), events/audit (§9),
permissions (§10, proposed), data model (§11, proposed v19), the
VireoNet comparison (§12), the password-encryption example pack
(Appendix A), the Step 17/18 build order (§14), open decisions (§15),
and NOT VERIFIED notes (§16). Out of scope: the remote Relay (R1/R2/
R3/R6, roadmap Step 17 entry — checks here are designed against the
local Relay first and apply unchanged to the remote Relay once it
exists); the render whitelist schema (Step 15 §12, already designed);
AWX-backed collection (separate future design); any change to the
workflow engine's step semantics beyond the `precheck.run` /
`verify.run` capabilities.

**SQLite decision (decided 2026-12-03, recorded here).**
SQLite STAYS as Molecule's database. Reasoning: single instance,
single workspace (D-19); local-first and offline; a single file
means a backup is a copy; WAL mode; FTS5 already provides search;
the workload is human-paced (thousands of records, not sustained
high write concurrency); the engine is the only writer by design,
so single-writer is not a constraint. Postgres (or any server
database) would add a server process, install and backup burden,
and violates "no unnecessary services" without demonstrated need —
it needs separate approval. Revisit triggers (recorded explicitly):
a multi-instance / headless multi-user server deployment; sustained
write concurrency beyond single-writer; or data size reaching the
tens of GB. Caveats to record: keep read transactions short (WAL
checkpointing); the retention/vacuum story is still needed, since
D-21 says no automatic deletion by default — the check tables
proposed in §11 inherit that rule (no automatic deletion; deletion
is explicit, permission-gated, audited, and propagates to the
search index, outbox, and snapshots).

**Ground truth this design builds on (verified against the tree at
commit `7f8aa6c`, 2026-12-03 — "Fix real Relay worker spawn path
(Drones live test 2026-12-03)"; the tree was clean at doc time
except for this document itself):**

- Step 16 (commit `8477b5f`, plus fixes `ba101f9` and `7f8aa6c`):
  migration v18 (device endpoints, platform facts, credentials,
  capabilities, relay groups/members/nodes/jobs/host keys, device
  evidence); event registry 407 types, 19 Kafka topics, catalogue
  532 entries; permissions `relay:read/manage/submit`,
  `relay:hostkey_trust`, `relay:evidence_read` (Admin 49);
  `relay.job.submit` real for `inventory.collect` / `config.fetch` /
  `config.backup`, IOS-XE first, LAB-ONLY; the simulated relay is
  deleted from production paths.
- Spawn path as FIXED at `7f8aa6c` (verified from the diff):
  `relay/molecule_relay/worker.py` has an `if __name__ ==
  "__main__"` guard calling `main()`; it emits a heartbeat
  immediately on startup (the supervisor allows 5 s; the 30 s
  interval is for idle heartbeats after that); it inserts its
  package parent on `sys.path` before importing `molecule_relay`
  (no launcher sets PYTHONPATH); `resolve_worker_script`
  (`rust/src/relay.rs`) honours `MOLECULE_RELAY_DIR` — a flat
  `<dir>/worker.py` first, then `<dir>/molecule_relay/worker.py`,
  and a set directory holding neither is a fail-fast
  misconfiguration; the job envelope names the worker group from
  `MOLECULE_RELAY_GROUP` (default `rg-lab`), NOT the CI rollout
  group id (sending the rollout-group id made the worker reject
  every job with `wrong-relay-group`); the inventory model falls
  back to the PID line when no "Model Number:" line is present
  (Drones never emits one); the driver calls
  `ConnectionPluginRegister.auto_register()` because importing
  `nornir_netmiko` alone does not register the plugin.
- **Evidence path, fixed in the same commit — read this before
  assuming evidence storage is proven.** `7f8aa6c` fixed TWO
  evidence bugs found in the Drones live-test re-run: (a) the
  worker's evidence ref now carries the literal `filename`
  field the engine's `evaluate_result` (`rust/src/relay.rs`,
  ~line 2592) reads — refs with an empty filename, or one
  containing a path separator, are SILENTLY SKIPPED; and (b) the
  worker no longer appends a job-id subdirectory to the buffer
  dir — the engine resolves each ref by
  `buffer_dir.join(ref["filename"])`, so files written into a
  subdirectory were unfindable. Before these fixes, jobs
  completed with 0 `device_evidence` rows. The fixes are
  committed; a live re-run proving real `device_evidence` rows
  end to end is still NOT VERIFIED by this document and is a
  Step 17 entry item (§14).
- Evidence store (`rust/src/relay.rs`, `device_evidence` table):
  content-addressed at `<data-dir>/evidence/<first-2-hex>/<sha256>`,
  0600 files, 0700 directories, append-only; a hash mismatch fails
  the job with failure kind `protocol-response`
  (`EVIDENCE_HASH_MISMATCH`). Columns: `id, sha256, kind,
  record_type, record_id, storage_ref, size_bytes, redacted,
  created_at`. Retention deletion is an audited whole-object
  lifecycle transition (A-7).
- Six failure kinds (`rust/src/itsm.rs:4570`, `FAILURE_KINDS`):
  `connectivity`, `protocol-response`, `authentication`,
  `authorization`, `command-acceptance`, `resulting-state`.
  A failed step requires a failure kind; unknown kinds are refused
  with `VALIDATION_FAILED`.
- `relay.device.compareBaseline` (`rust/src/relay.rs`, ~line 5883):
  read-only; counts only, full diff as evidence; compares against
  the CI's latest completed `inventory.collect` facts — there is NO
  stored baseline table. No UI trigger yet (Step 16 known gap).
- Relay job contract (Step 15 design, built in Step 16): one job
  contract, signed envelope + per-launch HMAC key on fd 3,
  `planRef`/`stepRef`, credentials resolved just-in-time, target
  allow-lists enforced in Core AND worker, worker never receives
  free-form commands. Limits enforced: target cap 20, auth-failure
  suspension 3, 15 s connect, 60 s per-command, 10 min wall-clock,
  per-group concurrency 5, 5 MiB evidence.
- Outbox / event envelope (`rust/src/events.rs`): universal
  envelope — `event_id, event_type, event_version, occurred_at,
  producer, source, workspace, schema_id, entity_type, entity_id,
  aggregate_id, actor_json, correlation_id, causation_id,
  aggregate_sequence, payload_json, status, attempts, dispatched_at,
  last_error, trace_id, idempotency_key, data_classification`.
  Every domain operation writes a versioned event to the SQLite
  outbox in the same transaction as the state change; Kafka is
  transport only, producer NOT built (OPEN-13).
- Workflow engine (Step 14, migration v16): `system:workflow`
  identity with the NEVER list; delegated execution authorization
  (W2) validated at dispatch; ECA action `workflow.start`; 9 seed
  workflows; 15 `workflow.*` methods. 358 JSON-RPC methods at
  `deaec11`; Step 16's verify script asserts 37 `relay.*` methods
  reachable (`scripts/step16-verify.mjs`).
- Change management (Step 3): four separate states (lifecycle /
  approval / execution / verification); execution and verification
  are separate states; approval ≠ execution ≠ verification;
  execution/verification record real reports only, never simulated.
- VireoNet reference (see §12): `src/vireonet/checks/` (base,
  plugins, templates), `policies/checks.yaml`,
  `src/vireonet/textfsm_lib.py`, `ansible/playbooks/pre_check.yml`
  and `post_check.yml`, `policies/execution.yaml`, plus the second
  system `src/vireonet/prepost/` (engine, service) and
  `src/vireonet/api/prepost.py`.

## §1 — Vocabulary

- **Check.** One named assertion evaluated against one device
  (or the change as a whole) at one phase. A check has a name, a
  collection (`collect`), an assertion (`assert`), a severity
  (`on_fail`), and a result. Checks are data; they contain no code.
- **Check pack.** A named, versioned collection of checks for one
  change type on one platform, plus its declared parameters.
  The pack is the unit of authoring, testing, publishing, and
  versioning. A change references a pack version, never "the latest".
- **Template pack / check template.** The reusable pack attached to
  a change template (e.g. "BGP neighbor add"). The change fills in
  its parameters; the CI supplies expected values.
- **Snapshot.** The captured output (raw text + parsed rows) for one
  (check run, device, command). Snapshots are evidence: the pre-run
  snapshot is the baseline the post-run snapshot is compared
  against. A snapshot is never edited after capture.
- **Parse / template.** A TextFSM template that turns one command's
  raw output into rows. A template is a named, versioned record
  with a platform, a command, a scope, and a body.
- **Evaluation.** The engine-side judgement of parsed rows (or raw
  text) against a check's assertion. Evaluation happens in Rust;
  parsing happens in the Python worker. The two are never the same
  step, and neither runs in the renderer.
- **Unevaluated.** The fourth check result (§3.4): the check could
  not be judged (no template, template failed to parse, collection
  failed without a failure kind). It is not a pass and not a fail.
- **Soak check.** A post-check re-run after a delay, judging
  convergence (neighbors established, routes stable), not just the
  immediate post-apply state.

## §2 — Check model

### §2.1 Packs, checks, versions

A check pack is stored in the engine (SQLite, proposed tables in
§11) and has: `id`, `name`, `change_type`, `platform`, `version`
(integer, starting at 1, incremented on every publish),
`parameters` (declared, typed: `ip`, `number`, `cidr`, `string`,
`enum`, `boolean`), `pre` (ordered list of check specs),
`post` (ordered list of check specs), `created_by`,
`created_at`, `status` (`draft` | `published` | `retired`).
A published version is immutable: its checks, parameters, and
expectations can never be edited in place. A new version is a new
row; the old version stays addressable forever, because
already-approved changes run the version they were approved with.

A check spec has: `name` (lowercase, `[a-z][a-z0-9_]{1,63}`),
`description`, `collect` (a named capability — see §2.4),
`parse` (`raw` | `textfsm:<name>` | absent), `assert` (one
assertion; see §3), `on_fail` (`block` | `warn` | `halt` — §2.3),
`on_missing` (what happens when the check cannot be evaluated;
defaults to following `on_fail`, see §3.4), `wait_up_to`
(optional, soak only), and `timeout` (per-check wall-clock, open
decision OPEN-C-8).

### §2.2 Three layers

1. **Template pack** — owns the shape: which checks, in which
   order, with which parameters. Written once per change type per
   platform (e.g. "BGP neighbor add, ios-xe").
2. **Per-change additions** — the author adds one-off checks for
   this change only, in the same format, scoped to the change.
   They are not reusable and die with the change.
3. **Per-device baselines** — expected values from the CI: what
   "healthy" means for this device (its neighbors, its interfaces,
   its expected password types). Baselines come from the last
   captured pre-run snapshot and from `device_platform_facts`; the
   pack references them by name, never by inline value.

A change record pins: pack id + pack version, the parameter
values, and the baseline snapshot id its pre-checks ran against.
If the pack publishes a new version after approval, the change
keeps running the pinned version.

### §2.3 Severity (`on_fail`)

- `block` — a failure (or unevaluated result, §3.4) fails the
  phase. Pre-check `block` stops the apply. There is no override
  except a fresh approval.
- `warn` — recorded, never blocks. The result is visible to the
  approver and the executor, and it is evidence, but the phase
  continues.
- `halt` — post-checks only. A failure halts the change in the
  `verification failed` state (§5). It never auto-rolls-back by
  itself.

Defaults: pre-checks default to `block`; post-checks default to
`halt`; purely informational checks (facts for the record) may be
`warn`. A pack that declares no `on_fail` on a check is invalid
at publish time — severity is never implicit.

### §2.4 Collection (`collect`)

A check names a capability, never a raw command string. The
capability set is the allow-list (§7.6); Step 16 already provides
`inventory.collect`, `config.fetch`, `config.backup`,
`interface.status`. Step 17/18 add the check capabilities
`precheck.run` and `verify.run`, which are the execution vehicles
for check packs (see §6). A capability that does not exist is a
publish-time validation error, not a runtime surprise. The worker
resolves the capability to the vendor command(s) for the target
platform; the check author never writes a command.

## §3 — Check language

### §3.1 Two assertion kinds (proposed vocabulary)

**Fact assertions** judge structured facts — the parsed rows of a
snapshot, or the structured facts the worker already returns
(inventory facts, interface state, BGP summary). Field paths use
dotted navigation with an optional row filter:
`bgp.neighbors[65002].state == established`,
`record[username == "{{ username }}"].type == 9`,
`count(lines matching "secret [69] ") in [6, 9]`.

**Output matchers** judge raw text with a strict regex, for the
long tail where structured facts do not exist yet:
`contains`, `not_contains`, `regex`, `not_regex`. A matcher is a
stop-gap, not a second language: when a TextFSM template is later
published for that command, the pack should migrate the matcher to
a fact assertion, and the coverage view (§7.7) shows which checks
still use matchers.

### §3.2 Test types (PROPOSED — adapted from VireoNet `prepost/`,
see §12.2; Step 17 to confirm)

Single-snapshot tests (judged on one snapshot):

| Test | Meaning |
|---|---|
| `row_exists` | at least one row matches `where` |
| `no_rows` | no row matches `where` |
| `all_rows` | every row matching `where` satisfies `expect` |
| `count` | number of rows matching `where`, compared with `value` by `op` |
| `field_range` | a numeric field is between `min` and `max` on every matching row |

Compare tests (judged pre-snapshot vs post-snapshot, §5):

| Test | Meaning |
|---|---|
| `no_rows_removed` | no keyed row of pre is missing in post |
| `no_rows_added` | post has no keyed row pre did not have |
| `unchanged` | listed fields keep their value on every keyed row |
| `delta` | sum or count of a field changes by at most `max_pct` % / `max_abs` |

Comparison operators (same set as VireoNet `prepost/`):
`equals`, `not_equals`, `contains`, `not_contains`, `matches`,
`in`, `not_in`, `gt`, `gte`, `lt`, `lte`, `exists`, `empty`.
Row keys identify a row across snapshots (e.g. `vlan_id`,
`neighbor_ip`); ignored fields are never compared (counters,
uptime); numeric tolerances are declared per field
(`{field: {pct: 5} | {abs: 10}}`); raw-diff ignore regexes
remove volatile lines before the raw diff.

### §3.3 Evaluation rules

- Evaluation is deterministic and pure: same snapshot +
  same pack version = same verdict, every time. Evaluation
  never touches a device and never reads the clock except for
  the declared `wait_up_to` (soak).
- A check judges exactly what it declares: no hidden
  assertions, no "and also". If the author wants a second
  assertion, they write a second check.
- `where` filters are field → regex (templated with the change
  parameters, sandboxed Jinja, `StrictUndefined` — a typo in
  `{{ intent.vlan_idd }}` is an error, not an empty string, as
  in VireoNet).
- Values are compared as typed values where the parser
  provides types (numbers compare numerically); otherwise as
  strings. A type mismatch between expected and observed is a
  failure of the check, not a silent coercion.

### §3.4 The fourth result: `unevaluated`

Check results are `pass`, `fail`, `skip`, and `unevaluated`.
`unevaluated` means the check could not be judged, with a
machine-readable reason:

- `no_template` — no TextFSM template exists for this
  (platform, command) (§7.7).
- `parse_failed` — a template exists but failed to parse the
  output, or returned zero rows where the pack requires rows.
- `collection_failed` — the capability run failed without a
  mappable failure kind (the six kinds in §6.3 cover the
  mappable cases).
- `template_hash_mismatch` — the worker refused the template
  (§7.5).

Rules: `unevaluated` is never a pass. It follows the check's
severity by default — a `block` check blocks on it, a `warn`
check warns, a `halt` check halts. A check may declare
`on_missing: skip` explicitly (allowed only for informational
checks; a `block` check with `on_missing: skip` is a
publish-time validation error). `all_pass` treats `unevaluated`
as not-ok. The UI renders it as its own state (neither green
pass nor red fail), and it is recorded as its own event (§9).

## §4 — Pre-checks (`precheck.run`, Step 17)

### §4.1 Two runs

1. **At change creation (dry-run).** The pack runs against the
   live target (read-only) and its verdict is part of the change
   record the approver sees: which checks passed, which failed,
   which were unevaluated, with the evidence attached. A change
   may be created with failing pre-checks (it is a draft until
   approved), but it may not be approved while a `block` pre-check
   is failing or unevaluated — the approval screen shows the
   failing check by name.
2. **Immediately before apply (mandatory, fail-closed).** The
   pack runs again, because state drifts: the config reviewed an
   hour ago may not be the config on the box now. This run gates
   the apply. A failed `block` pre-check stops the apply; there
   is no override except a fresh approval (which re-runs the
   checks). A `warn` result is recorded and the apply proceeds.

### §4.2 What a pre-check pack contains

- Reachability and auth (the Relay can connect with the stored
  credential — a failed connect is `connectivity` or
  `authentication`, §6.3, and blocks).
- A fresh backup exists (`config.backup` within the pack's
  declared freshness; the backup itself is taken by the workflow
  regardless — removing the check removes the check, never the
  backup, as in VireoNet).
- The current running config matches the expected baseline
  (Step 16 `relay.device.compareBaseline`, reused — counts only,
  full diff as evidence).
- Lockout-risk detection: the rendered plan must not cut the
  management path (no removal of the management interface, the
  management route, the AAA servers the session depends on, or
  the credential the Relay itself uses). This is a `block` check
  with no `warn` downgrade.
- Conflict detection: no other change touching the same device
  in the same window, and no lock held by another ticket.
- Intent-specific preconditions (e.g. "VLAN id not already
  configured", "next hop is in the routing table", "no
  plaintext passwords" — see Appendix A).

### §4.3 Pre-check failure handling

On a `block` failure the change enters a `pre_check_failed`
state (the VireoNet state name, adopted here; Molecule's change
lifecycle already has four separate states and this is the
execution-gate failure state, distinct from approval). The
failure names the check, the expected vs observed values, and
the evidence id. The change may be edited and re-run, or
abandoned; it may not proceed to apply. The failure is an outbox
event and an audit row (§9).

## §5 — Post-checks (`verify.run`, Step 18)

### §5.1 Two runs

1. **Immediately after apply.** Two judgements: did the intended
   config land (running vs intended diff — the rendered plan
   applied idempotently, as in VireoNet's post-check playbook,
   where any remaining diff fails), and is the operational state
   what the change promised (neighbors, routes, interfaces —
   network state, not config text, per A-9).
2. **Soak check.** The same pack (or its soak subset, declared
   in the pack with `wait_up_to` per check) re-runs after a
   delay. BGP/OSPF need time to converge; an interface that
   flaps at minute four must not have passed at minute one.
   Soak timing is open decision OPEN-C-2 (fixed 5 minutes vs
   per-template).

### §5.2 Failure handling

A failed `halt` post-check halts the change in a `verification
failed` state: the executor is notified, the failure names the
check and the evidence, and rollback is offered as a one-tap
decision with the pre-change backup in hand. There is NO
automatic rollback in general — auto-rollback can cause the
outage it was trying to prevent (rolling back a change that was
fine but slow to converge). The ONE exception is lockout-risk:
if the post-check finds management reachability lost, the change
auto-rolls-back, because nobody can reach the box to decide.
That exception is declared in the pack (`auto_rollback_on:
[lockout]`), never implicit, and the rollback itself is an
audited execution with its own evidence.

### §5.3 Compare semantics

Post-checks judge pre-vs-post snapshots with the compare tests
(§3.2): `no_rows_removed`, `no_rows_added`, `unchanged`,
`delta`. Row keys identify rows across snapshots; ignored
fields (counters, uptime) are never compared; numeric
tolerances are declared per field. The raw diff (unified, after
removing volatile lines via declared ignore regexes) is stored
as evidence alongside the parsed-row diff. A post-check that
finds an unexpected row added or removed fails with the row key
named in the message.

## §6 — Execution through the Relay

### §6.1 Capabilities

- `precheck.run` (Step 17): runs a check pack's `pre` phase
  against one CI (or a list, capped by the Step 16 target cap
  of 20). Read-only. It collects the pack's snapshots, parses
  them, and returns per-check verdicts. It never applies config.
- `verify.run` (Step 18): runs a pack's `post` phase, including
  the compare against the pinned pre-run snapshots and the soak
  re-run. Read-only except for the lockout auto-rollback path
  (§5.2), which is an execution through the change gate, not
  part of `verify.run` itself.
- Both are Relay capabilities in the Step 16 sense: typed,
  allow-listed, dispatched through `relay.job.submit` with the
  same envelope, delegation, and limits. A check pack is not a
  new execution path — it is a job like any other, and it
  inherits the job lifecycle (16 states), idempotency keys, and
  the evidence store.

### §6.2 Job flow

1. The engine resolves the pack version pinned to the change
   and the effective TextFSM template per (platform, command)
   (§7.3). It assembles the job envelope: `planRef` (the pack
   version id), `stepRef` (the phase), the template id/version/
   hash per command (§7.5), the parameter values, and the
   pre-run snapshot ids (for `verify.run` compare tests).
2. The worker collects (read-only commands via the
   capability's driver), parses (§7), evaluates nothing —
   evaluation is engine-side, after the worker returns the
   parsed rows and the raw-output hash.
3. The engine evaluates (§3.3), records per-check results,
   stores snapshots as evidence, emits events (§9), and returns
   the phase verdict. For `verify.run`, the compare step runs
   against the pinned pre-run snapshots, never against a
   re-collected "pre" — the baseline is the snapshot that was
   captured, not a fresh read.

### §6.3 Failure-kind mapping

Check failures map onto the six existing failure kinds; no new
kind is proposed:

| Situation | Kind |
|---|---|
| Device unreachable, SSH/connect timeout | `connectivity` |
| Template hash mismatch, malformed worker result, evidence hash mismatch | `protocol-response` |
| Credential rejected, host-key mismatch | `authentication` |
| Delegation expired / executor suspended mid-run | `authorization` |
| Device rejects a read command (`% Invalid input`) | `command-acceptance` |
| Check assertion fails, post-state wrong, lockout detected | `resulting-state` |

A device that rejects a read command is a check-collection
failure, not a check failure: the check is `unevaluated`
(`collection_failed`) when the command is optional to the
pack, and a phase failure when the pack requires it. (Known
instance: Drones `show inventory` returned `% Invalid input`
in the 2026-12-03 live test; the current router answers it —
see §16. The rule above is what makes either case honest.)

### §6.4 Evidence

Every check run stores: the pack id + version, the check name,
expected vs observed, the snapshot id(s) judged, the template
id + version + SHA-256 per parsed command (§7.5), and the
raw-output SHA-256 (never the raw text for secret-bearing
commands, §7.4). Snapshots are content-addressed evidence in
the Step 16 store. A check result is reconstructable months
later from the stored snapshot + pack version + template
version alone.

## §7 — TextFSM templates

### §7.1 Where parsing lives

TextFSM runs in the Python Relay worker only. The worker
collects raw output, applies the resolved template, and returns
parsed rows (plus the raw-output hash). The Rust engine never
parses CLI text; it evaluates assertions over rows. This keeps
the parsing where the Python already is (Netmiko, Jinja2) and
the engine's judgement pure and deterministic.

### §7.2 Dependencies (PROPOSED — Step 17 dependency review)

- `textfsm` — the parser library. (VireoNet pins
  `textfsm>=1.1` in `pyproject.toml`; Molecule's exact pin is
  set at the Step 17 dependency review, hash-locked in
  `relay/requirements-relay.lock`, licence Apache 2.0 to be
  verified there. NOT VERIFIED in this document.)
- `ntc-templates` — the community template library (~1000
  templates, Apache-2.0 per VireoNet's `pyproject.toml`). Molecule
  takes a CURATED SUBSET for the commands its check packs need,
  pinned to one version — not the whole library blindly. The
  subset is reviewed template by template at Step 17; a template
  that captures secret material is excluded at review time.
- Both join Jinja2 and NAPALM as Step 17 Python dependencies.
  Each needs its own user approval (project rule: approval is
  per dependency, not per step).

### §7.3 Resolution order

For one (platform, command), the engine resolves the effective
template at job time: **device override > group override >
global override > built-in**. A device override is scoped to one
CI; a group override to one Relay group; a global override to
all devices of that platform; the built-in is the seeded
default (ntc-templates subset or a Molecule-written template).
The check pack never names a template version — it names
`parse: <name>` and the engine resolves. If two overrides exist
at the same scope for the same (platform, command), publish
time refuses the second (one winner per scope, enforced by a
uniqueness constraint in §11).

Platform names are Molecule names (`ios-xe`, `nxos`, `eos`,
`junos`, ...); the worker maps them to ntc names the way
VireoNet does (`ios-xe` → `cisco_xe`, then `cisco_ios`).
A command with no template at any scope is `unevaluated`
(`no_template`), §7.7 — never a silent pass, never an
invented parse.

### §7.4 Secret-capture validation (publish-time, enforced)

A template must pass all of these before it can be published;
a failure is a publish-time refusal with the offending line
named:

1. **Value-name denylist.** No Value may be named `password`,
   `passwd`, `secret`, `key`, `community`, `hash`, `token`,
   `credential`, or `private` (case-insensitive). The denylist
   lives in the engine and is itself versioned — extending it is
   a data change, not a code change.
2. **No free capture after a secret keyword.** In any rule, a
   `${VAR}` positioned after the literal `secret` or `password`
   is refused unless the Value's pattern is narrow: a single
   digit (`[0-9]`), a short digit run, or an explicit enum of
   known values. `(\S+)` / `(.+)` after `secret` is refused.
   The password template passes this rule because it captures
   only the type digit (Appendix A).
3. **No value capture on secret-bearing lines at all, unless
   rule 2 allows it.** A template for `show running-config`
   that captures anything from a `username ... secret ...`
   line other than the type digit is refused.
4. **Runtime backstop.** The Step 16 redaction + secret-canary
   test is extended to parsed output: a test feeds a sample
   config containing a known fake secret through the worker's
   parse path and asserts the secret value appears in NO fact,
   NO evidence object, and NO event payload. A canary hit fails
   the build.

Evidence rule: for commands that can return secrets
(`show running-config` and any command the pack marks
`sensitive: true`), evidence stores the parsed rows + the
SHA-256 of the raw output, NEVER the raw text. For other
commands the raw text may be stored (it is still
content-addressed and permission-gated). VireoNet stores the
last 2000 characters of raw output as evidence with no
redaction step in the code read (§12.4) — Molecule must not
copy that.

### §7.5 Envelope hashing

When the engine dispatches a job that needs a parse, the
envelope carries, per command: `template_id`,
`template_version`, `template_sha256` (SHA-256 of the template
body as published). The worker verifies the hash before
parsing; on mismatch it refuses the job (fail-closed, failure
kind `protocol-response`, code `TEMPLATE_HASH_MISMATCH`, event
recorded per §9). The worker caches parsed templates by
(id, version, hash) — never by name alone, so a re-published
template under the same name cannot be confused with the old
one. The evidence for the parsed facts carries the same three
fields, so any fact traces to the exact parser that produced
it.

### §7.6 Overrides (authoring flow)

1. The usual starting point is a failure: a check comes back
   `unevaluated` (`parse_failed`, 0 rows from N lines) or the
   coverage view (§7.7) lists the command. The result shows
   the raw output with a "create override" action.
2. The editor opens with three panes: the built-in template
   (readable, duplicated — never edited in place), the actual
   output that failed, and a live test pane.
3. The author edits, test-parses, and sees the rows live.
4. **Regression rule (publish-time, enforced):** the override
   must still parse the built-in's passing samples, or the
   author explicitly marks those samples out of scope for the
   override's scope (recorded on the template record, visible
   in the UI). An override that only works on one device is
   fine; one that silently breaks the rest is refused.
5. Publish: versioned, audited, frozen (§8). The override's
   record stores the built-in version it was written against
   (§7.8).

### §7.7 Missing template and the coverage view

When no template exists for a (platform, command):

- The check is `unevaluated` (`no_template`) and follows its
  severity (§3.4). The raw output is still collected and stored
  as evidence — it is the raw material for writing the template.
- Resolution paths, in order of effort: (a) **line-matcher
  fallback** — the check drops `parse:` and asserts on raw
  lines with a matcher (§3.1); no template needed, right for
  simple assertions; (b) **write the template** — the override
  flow seeded from the captured output; once published, the
  check re-runs against the stored output to prove it parses
  before the change is unblocked; (c) **do nothing** — the
  coverage view lists it.
- **Coverage view** (UI + `textfsm.coverage` method, proposed):
  per platform, which commands used by check packs have a
  template at each scope, and which do not. Gaps are visible
  before anyone is mid-change, instead of discovered there.
- A device with no platform set cannot resolve a template at
  all: that surfaces at CI creation ("platform unknown — checks
  needing parsers cannot run until platform facts are set"),
  not at change time.
- The parser runtime itself missing (`textfsm` not installed in
  the worker) is a different failure with a different fix and
  its own honest code (`parser-runtime-not-installed`, shaped
  like `relay-runtime-not-installed`); it also lands on
  `unevaluated`, never a pass.

### §7.8 Staleness

Each override records `base_builtin_version` (the built-in
version it was written against). When a built-in ships a new
version, overrides for that (platform, command) are flagged
"built-in updated — re-test" with both versions shown, but
they KEEP WORKING — no silent breakage, no silent deletion.
The author re-tests against the new built-in's samples and
either confirms (flag cleared, base version updated, audited)
or retires the override. The flag is visible in the coverage
view and on the template record.

### §7.9 Allow-list

Templates exist only for commands on the platform's
allow-list. The allow-list is data (per platform, the commands
check packs may use), maintained in the engine and reviewed
like any other policy data. A template for an arbitrary command
is refused at publish time — it is not a way to smuggle an
arbitrary command past the Relay contract ("the worker never
receives free-form commands"). Adding a command to the
allow-list is a deliberate, audited act, not something a
template author can do by writing a template.

### §7.10 FortiOS templates (issue #17, v0, EXPERIMENTAL)

FortiOS templates are Molecule-written (there is no ntc
template for FortiOS `get system status` / `get system
interface`), version-aware, and platform-associated — never
reused from IOS-XE/EOS. Version coverage is FortiOS 7.4.x
only; the templates must refuse untested versions rather
than parse them wrong (a lifting item for production
support). Provenance is recorded on the seeded version row:
"Molecule-written for FortiOS 7.4 output, verified against
Drones DRN-FGT v7.4.1,build2463 (emulator only); not
ntc-templates". Bodies are byte-identical between the worker
constants (`textfsm_parse.py`) and the v21 seed rows, with
matching SHA-256 hashes (status
`7f95f2fe17202489884c73859beda95b3b835dd3394d523290aadd71e1faee35`,
interface
`c653a6f131446d7336f6e77311041118087b2242bff8bb458f940f8e261e32b2`).

- **`get_system_status`** (`get system status`, builtin v1):
  11 Values (all rules `Continue`, one row recorded at
  end-of-input — the same shape as the ntc `show version`
  templates). Captures model, version, serial, hostname,
  operation mode, current virtual domain, max virtual
  domains, virtual-domains status, VDOM configuration,
  FIPS-CC mode, HA mode (mode token only) + HA role, branch
  point, release version, BIOS version. HA rules are ordered
  role-suffix first, so `Current HA mode: a-a, master` parses
  to `HA_MODE: a-a`, `HA_ROLE: master`. Volatile fields
  (system time, uptime, last reboot reason) are never
  captured. No Value is named `password`/`secret`/`key` —
  the template passes §7.4 by construction.
- **`get_system_interface`** (`get system interface`,
  builtin v1): one row per interface (name, mode, ip,
  netmask, status, type, mtu, configured speed, allowaccess,
  role). The `speed` Value is optional in the base rule (an
  interface without a speed still parses, `SPEED` empty);
  `allowaccess` and `role` are optional per record (port3
  has no `allowaccess` on the lab device). The `speed`
  captured is the CONFIGURED speed (`set speed` value) —
  see Relay Design §4.6.

The seeded pack that exercises them is
`fortios-device-health` (Appendix B). The FortiOS
allow-list rows are the three check commands (`get system
status`, `get system interface`, `show full-configuration`).
Parser agreement: the worker's regex facts parsers and
these TextFSM templates are asserted to agree on the same
fixtures (model/serial/version/HA mode; interface
name/status/speed), so a precheck cannot pass while the
identity gate fails on the same bytes.

## §8 — Authoring

### §8.1 Dual editor

One pack, two doors. A **form** for the common case: pick the
capability from a dropdown, pick the field, pick the
comparison, type the expected value, set the severity. A **YAML
editor** for the rest: paste a pack, export one, tweak it,
import it back. Both save to the same versioned object, so a
pack written in the form and a pack written in YAML are the
same thing underneath. The form offers only capabilities,
fields, and commands that exist for that platform — there is no
way to write a check the worker cannot run.

### §8.2 Parameters

Declared once per pack, typed (`ip`, `number`, `cidr`,
`string`, `enum`, `boolean`), referenced with `{{ }}` in
commands and expectations. A bad value is caught at authoring
time (type check) and again at change creation (the change
cannot be saved with a parameter that fails its type). A pack
with an undeclared `{{ }}` reference is a publish-time
validation error. Parameters never carry secrets: a parameter
may name a credential by reference (e.g. which stored
credential to test login with) but never a secret value.

### §8.3 Test before publish

Before a pack version can be published, its author picks a lab
CI (the Drones router is the standing lab target), fills in
sample parameters, and runs the pack read-only through the
Relay. The result shows each check with expected vs observed,
live. Whether this is MANDATORY or strongly recommended is
open decision OPEN-C-3. The doc's recommendation: mandatory
for `block`/`halt` checks, recommended for `warn` checks —
but that recommendation is itself undecided until OPEN-C-3
is answered. A pack that fails its test cannot be published
under either reading of OPEN-C-3 once it is decided; what is
undecided is only whether the test run itself is compulsory.

### §8.4 Publish, audit, retire

Publish creates a new immutable version, writes an audit row
and an outbox event (§9), and freezes the version. Retire
marks a version retired (it can no longer be attached to new
changes; already-approved changes keep running it). Delete is
not offered for published versions — a version that judged a
change is part of that change's record. The YAML as written is
stored with the version, so the UI editor starts from the real
file (as in VireoNet), and export/import round-trips it.

## §9 — Events, audit, Kafka (PROPOSED — not registered)

The event registry is 407 types at migration v18. The names
below are PROPOSED for registration in migration v19 (§11);
none is registered by this document, and no code may emit them
until then. Payloads carry ids, states, codes, counts, and
hashes only — never secret values, never raw config text, never
free-text bodies (the standing event-payload rule).

| Proposed event | When |
|---|---|
| `molecule.checks.pack_created` | pack draft created |
| `molecule.checks.pack_published` | pack version published |
| `molecule.checks.pack_retired` | pack version retired |
| `molecule.checks.run_started` | a `precheck.run` / `verify.run` starts |
| `molecule.checks.run_completed` | phase verdict reached (per-check outcomes in payload) |
| `molecule.checks.run_blocked` | a `block` pre-check stopped an apply |
| `molecule.checks.verification_failed` | a `halt` post-check halted a change |
| `molecule.checks.check_unevaluated` | a check returned `unevaluated` (reason in payload) |
| `molecule.checks.rollback_offered` | rollback offered after a halt |
| `molecule.checks.rollback_executed` | lockout auto-rollback executed (§5.2) |
| `molecule.textfsm.template_created` | template draft created |
| `molecule.textfsm.template_published` | template version published |
| `molecule.textfsm.template_overridden` | an override published for a (platform, command, scope) |
| `molecule.textfsm.template_stale_flagged` | a built-in update flagged an override (§7.8) |
| `molecule.textfsm.parse_failed` | a template failed to parse at runtime |
| `molecule.textfsm.hash_mismatch` | worker refused a template (§7.5) |

Proposed Kafka topic: `molecule.itsm.checks.v1`, keyed by
change id for run events and by pack/template id for
lifecycle events. The topic mapping must be reconciled before
any producer exists (the Kafka producer is NOT built,
OPEN-13); the mapping is proposed here, not created. The
existing topic `molecule.workflow.events.v1` is untouched:
check runs are jobs, and their outcomes may start workflows
via the outbox consumer — events never trigger workflows
directly from Kafka.

Audit: every publish, every run verdict, every halt, every
rollback offer/execution, and every template refusal writes an
audit row in the hash-chained audit log, with the actor, the
pack/template version, and the evidence ids. Check results are
part of the change's approval record: the approver sees the
pre-check verdicts that were current at approval time.

## §10 — Permissions (PROPOSED — minimal additive set, D-01)

New permissions, following the single-colon `module:action`
convention. Approver gets none by default (as with Relay).
Final grants are for Step 17 to confirm; the set is
deliberately minimal:

| Permission | Meaning | Proposed grant |
|---|---|---|
| `checks:read` | read packs, runs, results, coverage | Admin, Operator, Read-Only |
| `checks:manage` | author/edit pack and template drafts; run a pack against a lab CI | Admin, Operator |
| `checks:publish` | publish / retire pack and template versions | Admin only |

Template authoring is covered by `checks:manage` (drafts) and
`checks:publish` (publishing); no separate template permission
is proposed. Who may author packs is open decision OPEN-C-4
(Admin only vs Operator with template permission — the table
above assumes the Operator grant; if OPEN-C-4 goes Admin-only,
`checks:manage` becomes Admin-only). Running a check pack
against a production CI requires the change's own execution
authorization (W2 delegation); running against a lab CI
requires only `checks:manage`.

## §11 — Data model (PROPOSED migration v19 — proposal only)

Migration v18 is current. The tables below are PROPOSED for
migration v19; this document creates no migration. v19 also
registers the §9 events (registry 407 → 407 + N) and seeds the
built-in TextFSM template rows (curated ntc-templates subset,
§7.2) plus the default check packs.

| Table | Purpose (key columns) |
|---|---|
| `check_packs` | pack identity: `id, name, change_type, platform, current_version, created_by, created_at` |
| `check_pack_versions` | immutable versions: `id, pack_id, version, parameters_json, pre_json, post_json, source_yaml, created_by, created_at, status (draft/published/retired)` |
| `check_runs` | one phase run: `id, change_id, pack_id, pack_version, phase (pre/post/soak), state, verdict, started_at, finished_at` |
| `check_results` | one check verdict: `id, run_id, check_name, status (pass/fail/skip/unevaluated), reason, expected_json, observed_json, evidence_ids_json, duration_ms` |
| `check_snapshots` | captured output: `id, run_id, device, command, template_id, template_version, template_sha256, raw_sha256, rows_json, captured_at` (raw text stored only when the command is not sensitive, §7.4) |
| `textfsm_templates` | template identity: `id, name, platform, command, scope (device/group/global/builtin), scope_id, current_version, created_by, created_at` |
| `textfsm_template_versions` | immutable versions: `id, template_id, version, body, body_sha256, base_builtin_version, stale_flag, status (draft/published/retired), created_by, created_at` |

Constraints (enforced in the migration, not just in code):
one winner per (platform, command, scope, scope_id) among
published template versions; one winner per (pack, version);
`check_results.status` limited to the four statuses;
`check_snapshots.raw_sha256` always present, raw text nullable
and always NULL for sensitive commands. Retention follows D-21:
no automatic deletion; deletion is explicit, permission-gated,
audited, and propagates to the search index, outbox, and
snapshots. The search allow-list (§S-19) gains check packs
(name/description only), check runs (check name, verdict,
record reference only), and template names — never check
payloads, never parsed secret-adjacent rows.

## §12 — VireoNet comparison

VireoNet is the architectural reference for Molecule; no
VireoNet code is copied. It has TWO pre/post systems, and this
design takes different pieces from each. (An earlier summary
reported only the first; the second was found while writing
this document and is recorded here so the comparison is
complete.)

### §12.1 System 1: `src/vireonet/checks/` + `policies/checks.yaml`

- `checks/base.py`: a `Check` is anything with a `name` and an
  async `run(ctx)` returning a `CheckResult` with status
  `pass`/`fail`/`skip` (skip counts as ok); `CheckEngine` runs
  a declared list in order, optional fail-fast; `all_pass` is
  "every result ok". The context carries the intent, NetBox and
  AWX handles, backups, baseline, locks, and a `run_commands`
  hook.
- `checks/plugins.py`: seven built-ins — `reachability`
  (NetBox truth: device active + primary IP; the comment states
  real ICMP/SSH reachability runs in the AWX playbook, not
  here), `no_active_lock`, `backup_taken`, `interface_state`,
  `neighbour_baseline` (verifies the playbook-captured baseline
  exists), `config_matches_intent` (VLAN present/absent in
  NetBox after apply), `no_unexpected_diff` (a second dry-run
  must produce an empty diff).
- `checks/templates.py`: the YAML system. A check is a built-in
  by name or a command check: per-platform command templates
  (sandboxed Jinja, `StrictUndefined`), expectations
  (`contains` / `not_contains` / `regex` / `not_regex`, or
  `row` / `no_row` with `parse: textfsm`), `on_fail: block |
  warn`, `on_missing_platform: skip | fail`, `parse: raw |
  textfsm`. Load-time validation (pydantic + semantic errors:
  unknown built-in, name clash, template does not parse,
  `row`/`no_row` requires `parse: textfsm`). Defaults per
  phase plus per-change-type lists with `extends_defaults`.
  `preview()` shows what would run for an intent on a platform.
  Defaults: pre `[reachability, no_active_lock, interface_state,
  backup_taken, neighbour_baseline]`; post `[reachability,
  config_matches_intent, no_unexpected_diff, neighbour_baseline]`.
- `policies/checks.yaml`: the live file (vlan_add, vlan_remove,
  static_route_add/remove, interface_set, acl_entry_add,
  ztp_device). Real examples: `vlan_active` (regex) and
  `vlan_active_parsed` (`parse: textfsm`, `row: {vlan_id,
  vlan_name, status: active}`).
- Playbooks: `ansible/playbooks/pre_check.yml` (ping, CDP/LLDP
  neighbours, interface status, records the baseline as a
  fact); `post_check.yml` (idempotency: re-runs the rendered
  config in check mode per platform — IOS, NX-OS, EOS — any
  remaining diff fails; platforms without an idempotency check
  get only a debug note). `policies/execution.yaml` maps steps
  (backup, pre_check, dry_run, apply, post_check, rollback,
  collect_state, run_commands) to AWX job templates,
  most-specific match wins.
- Lifecycle: `temporal/activities.py` runs pre-checks
  (`ok = CheckEngine.all_pass(results)`) and post-checks
  (`ok = all_pass(results) and bool(post_res["ok"])` — Python
  checks AND the playbook, combined). States
  (`change_state.py`): `pre_checked`, `post_checked`,
  `pre_check_failed`; rollback allowed from `applied` and
  `post_checked`.

### §12.2 System 2: `src/vireonet/prepost/` (profiles)

`prepost/engine.py` (457 lines) + `prepost/service.py` (312
lines) + `api/prepost.py` (141 lines). A *profile* (saved
template) lists commands and tests. Commands carry per-platform
text, a row `key`, `ignore_fields`, numeric `tolerances`, and
`raw_ignore` regexes. Tests run ONLY on TextFSM-parsed rows;
the diff compares parsed rows by key (field by field, ignored
fields, numeric tolerances) AND raw text (unified diff after
removing volatile lines). Test types: `row_exists`, `no_rows`,
`all_rows`, `count`, `field_range`, `no_rows_removed`,
`no_rows_added`, `unchanged`, `delta`. Operators: `equals`,
`not_equals`, `contains`, `not_contains`, `matches`, `in`,
`not_in`, `gt`, `gte`, `lt`, `lte`, `exists`, `empty`. The
engine is pure functions (the service captures snapshots, the
engine judges them); the service lists/gets/saves/deletes
profiles and captures/lists snapshots. This is the system §3.2's
test vocabulary is adapted from.

### §12.3 What matches (Molecule reuses)

- YAML shape: built-ins by name + command checks, per-phase
  defaults with per-change-type additions and `extends_defaults`.
- `on_fail: block | warn`; `on_missing_platform: skip | fail`.
- Per-platform commands and per-platform expectations (with
  `default`).
- TextFSM with user templates first: inline draft, then user
  directory (`policies/textfsm`, ntc-style index), then bundled
  ntc-templates (~1000 templates, Apache-2.0).
- Load-time validation and a preview/validate path for drafts.
- No silent fallback: a parse failure surfaces as the check's
  failure message.
- The pre/post split across two layers: in-engine checks plus
  an execution-side playbook (pre-check baseline capture,
  post-check idempotency re-run).
- The `prepost/` test vocabulary (§3.2) and the keyed-row diff
  with tolerances and ignored fields (§5.3).
- `pre_check_failed` as a named failure state (§4.3).

### §12.4 The six gaps, and the fix for each

1. **No device/group scoping.** VireoNet overrides are global
   only (one user template wins for everyone on that platform).
   *Fix (§7.3):* scope column (device/group/global/builtin),
   resolution device > group > global > built-in, one winner
   per scope enforced by constraint.
2. **No `unevaluated` state.** VireoNet results are only
   pass/fail/skip; a missing template raises `TextFsmError`
   ("no TextFSM template for ... on ...",
   `textfsm_lib.py:138`) which becomes a check failure,
   softened only by `on_fail: warn` (fail converted to skip).
   *Fix (§3.4):* fourth status with a machine-readable reason,
   following the check's severity, `all_pass` treating it as
   not-ok.
3. **No secret-capture validation.** Nothing in the code read
   stops a template from capturing a password or secret value,
   and `templates.py:305` stores the last 2000 characters of
   raw command output as evidence with no redaction step in
   the code read. *Fix (§7.4):* publish-time denylist + narrow
   capture rule, runtime canary test, parsed-rows-only evidence
   for secret-bearing commands. Molecule must not copy the
   raw-output evidence behaviour.
4. **No envelope hashing.** VireoNet templates resolve from the
   filesystem at run time; the parse result records template
   name and source (`user` | `ntc` | `inline`) but nothing
   hash-pins the template into the job or its evidence.
   *Fix (§7.5):* template id + version + SHA-256 in the job
   envelope, worker verifies before parsing, same three fields
   on the evidence.
5. **No staleness flag.** Overrides live in Git; history exists
   but there is no "built-in updated since you wrote this —
   re-test" marker, so an override keeps winning silently.
   *Fix (§7.8):* `base_builtin_version` recorded per override;
   built-in updates flag overrides, which keep working until
   the author confirms or retires.
6. **Storage is files, not the app.** Check packs and templates
   are YAML files reviewed in Git. Versioning exists only
   through Git; there is no in-app versioning, per-version
   audit, or permission gate on publishing. *Fix (§8.4, §11):*
   versioned records in the engine (SQLite), publish
   permission-gated and audited, Git kept as an export/import
   path — and VireoNet's own `checks.yaml` imports as a
   starting set with `source: imported-from-vireonet`.

## Appendix A — Example pack: password encryption (type 6 / type 9 only)

The pack for the "change local password" template, IOS-XE.
Rule: every password/secret on the device must be type 6
(AES-encrypted) or type 9 (scrypt). Type 0 (plaintext) and type
7 (weak reversible) are banned. Type 5 (MD5) is OPEN-C-7
(banned or allowed — undecided; the pack below bans it in the
`no-weak` check, which must be revisited when OPEN-C-7 is
answered).

```yaml
id: password-encryption
name: Password encryption — type 6 or 9 only
platform: ios-xe
version: 1

parameters:
  - name: username
    type: string
    required: false

pre:
  - name: no-plaintext-passwords
    collect: config.running
    assert: no line matches "password 0 "
    on_fail: block

  - name: no-weak-type7
    collect: config.running
    assert: no line matches "password 7 "
    on_fail: block

  - name: all-secrets-type-6-or-9
    collect: config.running
    parse: passwords
    assert: every record.type in [6, 9]
    on_fail: block

  - name: encryption-service-on
    collect: config.running
    assert: line "service password-encryption" present
    on_fail: warn

post:
  - name: changed-password-is-type-9
    collect: config.running
    parse: passwords
    assert: record[username == "{{ username }}"].type == 9
    on_fail: halt

  - name: still-no-plaintext
    collect: config.running
    assert: no line matches "password 0 "
    on_fail: halt

  - name: login-still-works
    collect: reachability
    assert: auth == true
    on_fail: halt
```

The `passwords` TextFSM template (Molecule-written; the type-9
check's parser). The secret value is matched but never captured
as a Value — the parsed record contains only username and type,
so the hash can never leak into facts, events, or logs:

```
Value USERNAME (\S+)
Value TYPE ([0-9])

Start
  ^username ${USERNAME} (secret|password) ${TYPE} \S+ -> Record
  ^enable secret ${TYPE} \S+ -> Record
```

Notes on this pack: the pre-checks block the change if the box
is already non-compliant (a plaintext password elsewhere is
found before the rotation, not during it); the post-checks
prove the rotated password is type 9, nothing regressed to
plaintext, and the Relay can still log in with the stored
credential (a failed login after a rotation is a halt, and the
rollback offer). The check never sees the password value — it
matches the line's shape (`username admin secret 9 $9$...`
passes because of the `9`, whatever follows it). If the user
meant a COUNT of 6 or 9 passwords instead of types, the same
pack carries one more check: `count(lines matching
"secret [69] ") in [6, 9]`, `on_fail: block`.

> Implementation amendment (2026-12-03): the pack as seeded in
> migration v19 differs from the YAML above — see the "Step 17
> implementation amendment (2026-12-03)" note at the end of this
> document. The BLOCK/HALT line matchers are seeded as row
> assertions (`no record.type in [0]`, `no record.type in [7]`)
> and the `passwords` template has a bare-password rule for
> `line vty` sections; the `warn` line matcher stays as written.
> This appendix's text is otherwise unchanged.

## Appendix B — FortiOS device-health pack (issue #17, v0)

The minimal v0 check pack for FortiOS (migration v21,
`pack_fortios-device-health`, `change_type: "device-health"`,
platform `fortios`, v1, published). Scope is deliberately
minimal (review condition 9): connectivity/identity, HA
state, resource status — inventory + reachability collects
only. No admin-hardening pack, no per-VDOM checks, no apply
path. Verified live against the Drones DRN-FGT (precheck
verdict `pass`, 5 pre results, fortios templates only —
§14.3 live test 48/0).

```yaml
id: fortios-device-health
name: FortiOS device health — identity, HA/operation state, interfaces up
platform: fortios
version: 1

parameters: []

pre:
  - name: login-works
    collect: reachability
    assert: auth == true
    on_fail: block

  - name: identity-present
    collect: inventory
    parse: get_system_status
    assert:
      test: all_rows
      expect:
        field: serial
        op: exists
        value: true
    on_fail: block

  - name: operation-mode-known
    collect: inventory
    parse: get_system_status
    assert: every record.operation_mode in ["NAT", "Transparent"]
    on_fail: block

  - name: ha-mode-known
    collect: inventory
    parse: get_system_status
    assert: every record.ha_mode in ["standalone", "a-p", "a-a"]
    on_fail: block

  - name: interfaces-up
    collect: inventory
    parse: get_system_interface
    assert:
      test: count
      where:
        status: ^up$
      op: gte
      value: 1
    on_fail: block

post:
  - name: login-still-works
    collect: reachability
    assert: auth == true
    on_fail: halt

  - name: identity-still-present
    collect: inventory
    parse: get_system_status
    assert:
      test: all_rows
      expect:
        field: serial
        op: exists
        value: true
    on_fail: halt
```

Notes, all decided at review (2026-12-04):

- The `ha-mode-known` domain applies to the PARSED mode
  token (`standalone` | `a-p` | `a-a`), not the raw field —
  the raw `Current HA mode` value carries a `, master` /
  `, backup` role suffix on clustered units, which the
  template captures separately as `HA_ROLE` (§7.10). The
  domain must be verified against real HA hardware before
  production use (false-failure risk, not unsafe passage).
- `interfaces-up` uses the object count form (`{"test":
  "count", "where": {"status": "^up$"}, "op": "gte",
  "value": 1}`) — the string form `count(...) >= 1` is NOT
  valid assert DSL (`parse_count_tail` supports only `== N`
  or `in [a, b]`). The lower bound is `>= 1` with NO upper
  ceiling: a `[1, 100]` ceiling was a real-device
  false-failure (a FortiGate with >100 up VLAN interfaces).
- The `identity-present` object `all_rows` assert passes
  vacuously over zero rows in the evaluator (the loop never
  runs) — but the pack still cannot pass with a broken
  template, because `operation-mode-known` /
  `ha-mode-known` (string `every_record_in`) return
  UNEVALUATED on zero rows. The hole is noted, not
  redesigned, in v0.
- `reachability` for fortios probes with `get system
  status` (the probe command name is the record's command —
  the fake worker's synthetic `"reachability"` command name
  is a pre-existing inconsistency, out of scope for #17).

## §14 — Build order for Steps 17/18

Entry criteria (all must hold before Step 17 starts): the
Step 16 spawn fix (`7f8aa6c`, including both evidence fixes —
`filename` field and buffer-dir) is committed and the Drones
live test re-run green, with the evidence path proven by real
`device_evidence` rows; the open decisions in §15 that gate
design are answered (at minimum
OPEN-C-1, OPEN-C-3, OPEN-C-4, OPEN-C-7); the TextFSM,
Jinja2, and NAPALM pins are approved per dependency.

Order (each item verified before the next starts, per the
standing step rule):

1. **v19 data model + registry.** Tables (§11), event
   registration (§9), built-in template seed rows, default
   packs. No behaviour yet — the tables and the registry must
   exist before anything writes to them.
2. **`precheck.run` (Step 17).** Engine methods, Relay
   capability, worker parse path (TextFSM in the worker,
   §7.1–7.5), evaluation in Rust (§3.3), the two pre-check
   runs (§4), evidence + events + audit (§6.4, §9).
   Exit: a check pack runs twice against the Drones IOS-XE
   router (creation + before-apply), a failing `block` check
   stops an apply, and the evidence reconstructs the verdict.
3. **Authoring + coverage.** Dual editor (§8.1), parameters
   (§8.2), test-before-publish (§8.3), coverage view (§7.7),
   overrides (§7.6) with the regression rule enforced.
   Exit: a pack is authored, tested against the lab CI,
   published, and an override is created from a failing
   parse and passes its regression check.
4. **`verify.run` (Step 18).** Post-checks (§5): immediate +
   soak, compare tests (§3.2), halt + one-tap rollback, the
   lockout auto-rollback exception with its own audited
   execution. Exit: a change applies, a post-check failure
   halts it, rollback is offered and (on the lockout path)
   executes; a soak check catches a late flap.
5. **Hardening.** Secret-canary test extended to parsed output
   (§7.4); staleness flags (§7.8); permission grants (§10);
   search allow-list entries (§11); the VireoNet `checks.yaml`
   import path (§12.4, gap 6).

The remote Relay (roadmap Step 17 entry: R1/R2/R3/R6) is a
separate track: checks designed here apply to it unchanged,
because the check model sits above the transport — but the
remote Relay is NOT an entry criterion for `precheck.run`,
which is proven against the local Relay first.

## §15 — Open decisions (NOT decided — do not guess)

| ID | Question | Options on the table |
|---|---|---|
| OPEN-C-1 | Fail-closed on pre-checks vs a warn-only mode for low-risk changes | Fail-closed always (this doc's default) vs a per-change-type warn-only mode for low-risk changes |
| OPEN-C-2 | Soak timing | Fixed 5 minutes vs per-template `wait_up_to` |
| OPEN-C-3 | Test-before-publish | Mandatory before publish vs strongly recommended |
| OPEN-C-4 | Who can author packs | Admin only vs Operator with template permission (the §10 table assumes the Operator grant) |
| OPEN-C-5 | Device-level overrides self-published vs global overrides needing Admin approval | Self-publish at device scope; Admin approval at global scope (this doc's recommendation) vs approval at every scope |
| OPEN-C-6 | Parse failure on a pre-check | Block vs warn |
| OPEN-C-7 | Type 5 (MD5) in the password banned list | Banned with 0/7 vs allowed (6-or-9 as the complete rule) |
| OPEN-C-8 | Per-check timeout values | Per-check `timeout` defaults (no values proposed; needs live-device timing data) |

Notes: OPEN-C-1 and OPEN-C-6 overlap in practice (a warn-only
pre-check mode and a warn-on-parse-failure are different
knobs for the same risk); answer them together. OPEN-C-3's
recommendation in §8.3 (mandatory for `block`/`halt`,
recommended for `warn`) is the doc's suggestion, not a
decision. Nothing in §14 may start until the gating decisions
(OPEN-C-1, OPEN-C-3, OPEN-C-4, OPEN-C-7) are answered.

## §16 — NOT VERIFIED notes and risks

- **TextFSM / ntc-templates versions and licences are NOT
  VERIFIED in this document.** VireoNet pins `textfsm>=1.1`
  and `ntc-templates>=5` (Apache-2.0 for ntc-templates, per its
  `pyproject.toml` comment). Molecule's exact pins, the curated
  ntc-templates subset, and the licence check happen at the
  Step 17 dependency review. Do not code against a version
  number from this document.
- **No live-device timing data.** Soak timing (OPEN-C-2) and
  per-check timeouts (OPEN-C-8) have no numbers yet; the Step
  16 limits (15 s connect, 60 s per-command, 10 min wall-clock)
  are the only measured-adjacent figures, and they are job
  limits, not check timings.
- **The evidence fixes are committed but the live proof is
  still missing** (see Ground truth). Until the Drones live
  test re-runs with real `device_evidence` rows, evidence
  storage for check snapshots is designed but not proven.
- **Drones `show inventory` history.** The 2026-12-03 live
  test first saw `% Invalid input` for `show inventory`; the
  current router binary answers it (NAME "Chassis", PID
  DRN-9300, VID 1.0, SN DRN93001411999). The §6.3 rule (a
  rejected read command is a collection failure, judged by the
  pack) is what makes either behaviour honest; the design does
  not depend on which Drones build is running.
- **VireoNet `prepost/` read level.** `engine.py` was read at
  header + function level and `service.py` at function level;
  `api/prepost.py` and the `PrePost.tsx` frontend were not read
  in full. The §12.2 summary is accurate at that level; do not
  treat it as a line-by-line audit of that module.
- **VireoNet evidence behaviour is cited from the code read,**
  not from running VireoNet: `templates.py:305` stores
  `output[-2000:]` with no redaction step in the code read;
  `textfsm_lib.py:138` raises on a missing template. No
  VireoNet instance was run for this document.
- **Risk: template sprawl.** Per-device overrides can
  multiply; the coverage view (§7.7) and the staleness flag
  (§7.8) are the controls, but no hard cap is proposed. If
  overrides exceed a few dozen, revisit with a consolidation
  rule (promote a device override to group/global when three
  devices share it).
- **Risk: check packs as an attack surface.** A malicious or
  careless pack author could write a check that exfiltrates
  data through expectations (e.g. a regex that echoes output
  into an event payload). Mitigations in this design: the
  allow-list (§7.9), the publish gate (§10), the secret
  validation (§7.4), and the payload rule (§9). The Step 17
  review should add a dedicated threat-model pass over the
  authoring surface before publish is enabled for non-Admin
  authors (OPEN-C-4).
- **Risk: soak checks and long-lived runs.** A soak re-run
  minutes after apply needs the change record to stay open
  and the pre-run snapshots retained. If the engine restarts
  between apply and soak, the soak must resume from the stored
  snapshots, never re-collect a "pre" — the restart-recovery
  rule from Step 14 (stale leases expire, uncertain steps
  marked `state-check`, never blind re-execute) applies here
  and must be carried into the Step 18 implementation.

## Step 17 implementation amendment (2026-12-03)

> This note is an amendment to the design above, written during
> Step 17 implementation. It does not rewrite the earlier
> sections: where it differs from them, this note governs the
> implementation. Appendix A keeps its original text, with a
> pointer to this note.

### The §3.1 / §7.4 tension

§3.1 defines line matchers over raw command output; §7.4
forbids the worker from sending the raw text of a sensitive
command (`show running-config`, or any command the pack marks
`sensitive: true`) — the engine evaluates over rows only
(§7.1). The two rules are in tension for ANY line matcher over
a sensitive command: the matcher can never be judged, by
construction. The seeded Appendix A pack shipped with three
such matchers (`no-plaintext-passwords`, `no-weak-type7`,
`still-no-plaintext`), so as seeded it could never pass and
any change pinning it was blocked at approval, fail-closed.

### What changed in the implementation

1. **Pack rewrite (seed, migration v19).** The seeded pack's
   BLOCK/HALT line matchers are row assertions over the
   `passwords` template instead:
   - pre `no-plaintext-passwords` → `no record.type in [0]`
     (was: `no line matches "password 0 "`).
   - pre `no-weak-type7` → `no record.type in [7]`
     (was: `no line matches "password 7 "`).
   - post `still-no-plaintext` → `no record.type in [0]`
     (was: `no line matches "password 0 "`).
   - `all-secrets-type-6-or-9`, `changed-password-is-type-9`
     and `login-still-works` are unchanged. The type-5 ban
     stands exactly as the doc writes it (OPEN-C-7 undecided,
     provisional).
   - pre `encryption-service-on` stays exactly as written —
     a `warn` line matcher (`line "service password-encryption"
     present`) — and comes back unevaluated with reason
     `no_raw_text` by design, demonstrating the fourth status
     while the pack still passes.
2. **Template extension (seed, migration v19).** The
   Molecule-written `passwords` template gains one rule, so a
   plaintext vty password is caught by the row assertions:
   `  ^\s+password ${TYPE} \S+ -> Record` — it captures bare
   `password <TYPE> <value>` lines as they appear indented
   under `line vty` sections. `USERNAME` is empty on those
   rows (nothing is captured for it), so a
   `record[username == "..."]` filter never matches them.
   The two pre-existing rules are unchanged, and the new rule
   captures only the type digit, so §7.4 rules 2–3 still hold.
   **Coordinator addition 2026-12-03:** the first rule also
   gained an optional privilege segment —
   `^username ${USERNAME} (privilege \\d+ )?(secret|password)
   ${TYPE} \\S+ -> Record` — because the real Cisco form
   `username <name> privilege <level> secret <type> <hash>`
   (which Drones emits) did not match the Appendix A rule, so
   the pack judged zero rows on a real device config. The
   segment captures nothing; only the type digit is captured.
3. **Publish-time guardrail.** A pack is REFUSED at publish
   when a `block` or `halt` check uses a line matcher over a
   sensitive command (sensitive = `show running-config` /
   `show startup-config`, or any command the pack marks
   `sensitive: true`). The refusal names the check and says
   to use a row assertion over a parsed template instead.
   WARN line matchers over sensitive commands are ALLOWED —
   they come back unevaluated by design (the
   `encryption-service-on` case).
4. **Fifth unevaluated reason: `no_raw_text`.** The §3.4
   reason set gains `no_raw_text`: a line-matcher check has
   no raw text because it was withheld by policy (sensitive
   command). It replaces the misleading `collection_failed`
   for that case — the collection succeeded; the text was
   withheld. `collection_failed` stays for a line matcher
   with no raw text for any other cause. The reason is
   recorded on the check result, in the
   `molecule.checks.check_unevaluated` event payload, and in
   the run's stored results. No other new reason was added.
5. **Run verdict follows severity (§3.4).** This was needed
   for the seeded pack to pass end to end: a `warn` check
   that is unevaluated warns but does not fail the run
   verdict (a `block`/`halt` unevaluated still makes the
   verdict `unevaluated`, and a `block`/`halt` failure still
   makes it `fail`). This mirrors the pre-existing fail arm,
   where a warn failure never failed the run. The per-check
   result still reports `unevaluated` with its reason, and
   its `check_unevaluated` event is still emitted — only the
   run-level verdict is severity-aware. The approval gate
   already blocked only on block-severity checks, so this
   changes no approval behaviour for block checks.

### Explicitly NOT implemented

A worker-side line-match verdict channel — the worker judging
a line matcher itself and returning a verdict instead of raw
text — would make line matchers over sensitive commands
judgeable. That is a design question left for the user; it is
NOT implemented here, and no worker-side matcher channel was
invented.

### Known limitation: `textfsm.template.testParse` is a subset

`testParse` parses with the engine's mini-TextFSM subset
(`rust/src/checks.rs`, `textfsm_mini`), never real TextFSM.
The authoritative parse is the worker's real TextFSM (2.1.1)
at job time. The mini subset was checked against real TextFSM
on 2026-12-03 over the seeded templates (passwords + the 6
ntc-templates seeds) using 11 sample outputs — the fake
worker's canned outputs plus the `relay/tests/fixtures/
drones_*.txt` device outputs and a vty running-config
fixture: **11/11 agree** (8 cases byte-identical rows, 3 cases
both raise the template's `Error` on the same input line:
ios-xe show inventory on the Drones error text, EOS show
version on the Drones `Drones DRN-7050X` first line, EOS show
inventory on its `% Invalid input` output). No disagreement
was found, so no redesign was needed. **Coordinator addition
2026-12-03:** the passwords template later gained the
optional `(privilege \\d+ )?` segment (item 2 above), so the
agreement check was re-run by the coordinator against real
TextFSM 2.1.1 on the new template body — the Drones ios-xe
running-config fixture now returns 1 row (`admin`, type `5`)
on both sides, where it returned 0 rows before. The earlier
"0 rows" observation was a template coverage gap, now fixed;
it was never a parser disagreement.

### Hyphenated check names — DECIDED (coordinator, 2026-12-03)

The seeded pack's check names are hyphenated
(`no-plaintext-passwords`, `encryption-service-on`, ...),
but `valid_check_name` enforced `[a-z][a-z0-9_]{1,63}` per
§2 — so a future update + republish of the seeded pack would
have been refused at publish validation even though the seed
itself bypasses validation. **Decision: hyphens are allowed
in check names.** §2.1's regex is corrected to
`[a-z][a-z0-9_-]{1,63}`; Appendix A wins over §2.1 here, the
same way pack names already allowed hyphens. The validator,
its error message, and this note were updated together, so
the seeded pack stays republishable.

### Bare template names + cached-FSM row accumulation — FIXED (coordinator, 2026-12-03, live test)

The live Drones test (2026-12-03) found the seeded pack's
precheck unevaluated against live output: all three row checks
came back `parse_failed` / `unknown-parse` without ever
parsing. Root cause: the pack writes bare `parse: passwords`
(Appendix A spelling), the engine deliberately accepts bare
names and resolves them at publish (`checks.rs`, "`textfsm:<name>`
(§3.2) or a bare template name"), the fake worker accepts bare
names — but the real worker's precheck collection only honoured
`parse` starting with `textfsm:`. The engine forwards `parse`
verbatim and sends `templateId` equal to the parse name, so the
only broken link was the worker's gate. **Fix: the worker
accepts a bare template name as the template name**
(`relay/molecule_relay/capabilities.py`); the `unknown-parse`
branch is deleted (it is emitted nowhere else). The seeded
pack is unchanged — editing the v19 migration is forbidden
by the migration runner's checksum rule ("write a new migration
instead"), and no seed change is needed now that the worker
accepts the spelling the seed already uses. The UI's
`templateNameOfParse` (`src/renderer/lib/step17.ts`) had the
same gap in miniature: it returned `""` for a bare parse, so
row-key auto-fill found no fields for bare packs; it now
returns the bare name.

Writing the regression test for the bare name exposed a
second, independent worker bug: `textfsm_parse.py` cached the
compiled `TextFSM` object and `ParseText` returns
`self._result` without clearing it, so a long-lived worker
parsing the same template twice returned the first job's rows
again (6 rows instead of 3 on the second parse). **Fix:
`parse_with_template` calls the public `Reset()` before every
`ParseText`** (preserves the compiled FSM, clears the result
table and current record; harmless on a freshly compiled
template). The engine's mini-TextFSM does not have this bug:
`parse_output` builds all state as fresh locals per call.
Regression test: `test_precheck_run_bare_template_name_parses`
parses twice through one worker and asserts exactly 3 rows
both times.
