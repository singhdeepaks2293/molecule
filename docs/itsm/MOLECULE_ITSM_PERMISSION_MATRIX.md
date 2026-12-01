# Molecule ITSM — Permission Matrix (Step 1 Design Note)

**Status: NOT IMPLEMENTED — design note only. No code, schema, or
permission exists yet for any item in this document. Nothing here
grants, revokes, or changes any permission.**

- **Date:** 2026-12-01
- **Step:** Step 1 (design note commissioned as a Step 2 deliverable
  by the user decision record of 2026-12-01)
- **Decides:** D-01 (ITSM permission set) — RESOLVED 2026-12-01
- **Governing sources:** `MOLECULE_ITSM_OPEN_DECISIONS.md` (D-01,
  D-02, D-21, S-12, S-17, S-19, S-20), `MOLECULE_ITSM_ARCHITECTURE.md`
  §§6–7, `MOLECULE_ITSM_NATIVE_DOMAIN_MODEL.md` §7,
  `MOLECULE_ITSM_CHANGE_MANAGEMENT.md` §§5–6,
  `MOLECULE_ITSM_CMDB_MODEL.md` §2.2,
  `MOLECULE_ITSM_CUSTOM_FIELDS_AND_EXTENSIONS.md` §3.2,
  `MOLECULE_ITSM_FIELD_DICTIONARY.md` §11,
  `docs/phase-c-contract.md`, `src/shared/ipc.ts`,
  `rust/src/engine.rs` (`BUILTIN_ROLES`), `rust/src/handlers.rs`
- **Legend:** **VERIFIED** = checked against the repo or a governing
  doc. **DECIDED** = user decision record 2026-12-01. **PROPOSED** =
  this note's recommendation, not a decision. **OPEN** = unresolved;
  do not implement until decided.

## 0. Verified baseline (what exists today)

**VERIFIED** (`src/shared/ipc.ts` lines 262–277; `rust/src/engine.rs`
`BUILTIN_ROLES`): the engine enforces exactly 13 permissions, and
the four built-in roles hold:

| Role | Permissions held (verified) |
|---|---|
| Admin | All 13 (`ALL_PERMISSIONS`) |
| Network Engineer-Operator | `aaa.intent:read`, `aaa.intent:write`, `aaa.apply:request`, `device:backup:read` |
| Read-Only | `aaa.intent:read`, `audit:read`, `device:backup:read` |
| Approver | `change:approve`, `aaa.intent:read`, `audit:read`, `device:backup:read` |

**VERIFIED** (`rust/src/handlers.rs`): built-in roles cannot have
their permissions changed ("Built-in roles cannot have their
permissions changed"); only custom roles can. Adding an ITSM
permission to a built-in role therefore means changing the
`BUILTIN_ROLES` seed in the engine — a code change, not a runtime
configuration change — and any deployment that already seeded its
`role_permissions` table needs a migration to pick it up.
**OPEN:** whether the Step 2 migration seeds new built-in
permissions into existing databases automatically or requires an
explicit admin action. (Recommendation: automatic seeding on
upgrade, audited, since built-in roles are engine-owned.)

**VERIFIED** (phase-c-contract.md): all engine requests/responses
carry `apiVersion: "1"`. New ITSM permissions are additive under
the same contract version; no contract bump is proposed here.

**DECIDED** (D-01): minimal additive set mirroring the existing 13
permissions. Read-Only gets read-only ITSM. Operator gets
incident/change write + apply-request, no approvals, no integration
admin. Approver gets `itsm.change:approve` only. Admin gets all,
including `integration:admin`, `search:admin`, `ml:configure`.

## 1. The proposed minimal additive permission set

Names below follow the existing convention
`<domain>.<object>:<verb>` (`aaa.intent:read`, `change:approve`).
Names marked **PROPOSED** are this note's recommendation; D-01
names only `itsm.incident:write`, `itsm.change:approve`,
`itsm.cmdb:write`, `integration:admin`, `search:admin`, and
`ml:configure` explicitly, and those six are marked **DECIDED**.

| Permission | Meaning | Status |
|---|---|---|
| `itsm.incident:read` | Read incidents, incl. comments/work notes | PROPOSED (mirrors `aaa.intent:read`/`write` split) |
| `itsm.incident:write` | Create/edit/transition incidents; write incident custom-field values | DECIDED (D-01 example) |
| `itsm.problem:read` | Read problems | IMPLEMENTED (Step 4, 2026-12-01) |
| `itsm.problem:write` | Create/edit/transition problems | IMPLEMENTED (Step 4, 2026-12-01) |
| `itsm.request:read` | Read service requests | IMPLEMENTED (Step 4, 2026-12-01) |
| `itsm.request:write` | Create/edit/transition requests; submit fulfilment tasks | IMPLEMENTED (Step 4, 2026-12-01) |
| `itsm.change:read` | Read changes, incl. plans and evidence | PROPOSED |
| `itsm.change:write` | Create/edit/schedule changes (not approve, execute, or verify) | DECIDED (D-01 example) |
| `itsm.change:approve` | Record an approval decision on a change | DECIDED (D-01) |
| `itsm.change:execute` | Run dry-run / execute / roll back a change | PROPOSED — name taken from Architecture §7, which states execution "requires a separate, explicit execution step (with its own permission, `itsm.change:execute`)" |
| `itsm.change:verify` | Verify an executed change (verifier ≠ executor) | PROPOSED — name taken from Architecture §7 ("its own permission (`itsm.change:verify`)") |
| `itsm.cmdb:read` | Read CIs and relationships | IMPLEMENTED (Step 4, 2026-12-01) |
| `itsm.cmdb:write` | Create/edit/transition CIs and relationships | IMPLEMENTED (Step 4, 2026-12-01) — see §5 OPEN-1 on `:write` vs `:manage` |
| `itsm.catalog:read` | Read catalog items | IMPLEMENTED (Step 4, 2026-12-01) |
| `itsm.catalog:write` | Create/edit/publish catalog items | IMPLEMENTED (Step 4, 2026-12-01) |
| `itsm.sla:read` | Read SLA policies, calendars, breach records | IMPLEMENTED (Step 4, 2026-12-01) |
| `itsm.sla:manage` | Create/edit SLA policies and calendars | IMPLEMENTED (Step 4, 2026-12-01) — name taken from Field Dictionary §2, which assigns SLA-policy override to "an operator with `itsm.sla:manage`" |
| `itsm.knowledge:read` | Read knowledge articles | IMPLEMENTED (Step 4, 2026-12-01) |
| `itsm.knowledge:write` | Create/edit/publish knowledge articles | IMPLEMENTED (Step 4, 2026-12-01) |
| `itsm.approval:decide` | Record an approval decision on a non-change record (problem, request, knowledge publish) | IMPLEMENTED (Step 4, 2026-12-01) — see §5 OPEN-3 |
| `itsm.custom-fields:manage` | Define/edit/deactivate custom-field definitions | PROPOSED — name taken from Custom Fields doc §3.2 ("dedicated permission, `itsm.custom-fields:manage`, held by Admin by default") |
| `itsm.record:delete` | Soft-delete any ITSM record (see §4) | PROPOSED — see §5 OPEN-4 |
| `itsm.sync:manage` | Configure instances/mappings, run import/sync, resolve conflicts | PROPOSED — name taken from Custom Fields doc §3.5/§5 context (`itsm.sync:manage` — Recommendation); D-01's `integration:admin` is the admin-level permission, this is the operator-level one |
| `integration:admin` | Administer integrations: connect/disconnect instances, manage credentials, approve mappings, grant trusted auto-import (S-02) | DECIDED (D-01) |
| `search:admin` | Administer search: rebuild indexes, manage provider (FTS5/ES), run reconciliation, manage indexed-field mappings | DECIDED (D-01) |
| `ml:configure` | Configure ML/Laya: enable/disable providers, approve datasets, set per-use-case thresholds | DECIDED (D-01) |
| `intel:admin` | Administer decision intelligence: model governance (register/approve/activate/deprecate/quarantine/rollback), datasets (create/quarantine/unquarantine), evaluations, feedback curation | IMPLEMENTED (Step 9, 2026-12-01) — Step 9 decision: the implemented admin permission is `intel:admin`, not `ml:configure` (see §3.11) |

Permissions **reused from the existing 13** (no new permission):

| Existing permission | ITSM use |
|---|---|
| `aaa.apply:request` | Operator requests application of an approved change / fulfilment step (D-01 "apply-request" for Operator; the existing permission already covers it) |
| `audit:read` | Read ITSM audit entries (audit access, §3.12) |
| `secret:reference:read` / `secret:reference:manage` | Read / manage secret references on ITSM records (Custom Fields doc §2.2: a secret reference the caller has no `secret:reference:read` for is refused at write time) |
| `session:revoke`, `user:admin`, `role:admin`, `policy:admin`, `service:admin` | Unchanged AAA administration; no ITSM operation requires them |

## 2. Role assignment (decided + proposed)

**DECIDED** (D-01) role rules, applied literally:

- **Admin:** all permissions in §1, including `integration:admin`,
  `search:admin`, `ml:configure`.
- **Operator (Network Engineer-Operator):** incident/change write
  + apply-request; no approvals; no integration admin.
- **Approver:** `itsm.change:approve` only (plus the read
  permissions it already holds — see below).
- **Read-Only:** read-only ITSM.

**PROPOSED** full assignment (decided cells marked DECIDED):

| Permission | Admin | Operator | Approver | Read-Only |
|---|---|---|---|---|
| `itsm.incident:read` | ● | ● | ● (2026-12-01 resolution — APPROVED, NOT YET IMPLEMENTED) | ● |
| `itsm.incident:write` | ● DECIDED | ● DECIDED | — | — |
| `itsm.problem:read` | ● | ● | — | ● |
| `itsm.problem:write` | ● | ● (Step 4 decision — see note) | — | — |
| `itsm.request:read` | ● | ● | ● (Step 4 decision — see note) | ● |
| `itsm.request:write` | ● | ● (Step 4 decision — see note) | — | — |
| `itsm.change:read` | ● | ● | ● (Step 3 decision — see note) | ● |
| `itsm.change:write` | ● DECIDED | ● DECIDED | — | — |
| `itsm.change:approve` | ● | — DECIDED | ● DECIDED | — |
| `itsm.change:execute` | ● | ● (see §3.3) | — | — |
| `itsm.change:verify` | ● | ● (see §3.3) | — | — |
| `itsm.cmdb:read` | ● | ● | — | ● |
| `itsm.cmdb:write` | ● | ● (Step 4 decision — see note) | — | — |
| `itsm.catalog:read` | ● | ● | — | ● |
| `itsm.catalog:write` | ● | — | — | — |
| `itsm.sla:read` | ● | ● | — | ● |
| `itsm.sla:manage` | ● | — | — | — |
| `itsm.knowledge:read` | ● | ● | ● (Step 4 decision — see note) | ● |
| `itsm.knowledge:write` | ● | ● (Step 4 decision — see note) | — | — |
| `itsm.approval:decide` | ● | — | ● (Step 4 decision — see note) | — |
| `itsm.custom-fields:manage` | ● | — | — | — |
| `itsm.record:delete` | ● | — | — | — |
| `itsm.sync:manage` | ● | ○ OPEN-5 | — | — |
| `integration:admin` | ● DECIDED | — DECIDED | — | — |
| `search:admin` | ● DECIDED | — | — | — |
| `ml:configure` | ● DECIDED | — | — | — |
| `intel:admin` | ● | — | — | — |
| `aaa.apply:request` (existing) | ● | ● DECIDED | — | — |
| `audit:read` (existing) | ● | — | ● (already held) | ● (already held) |

Notes on the table:

- **Approver + `itsm.change:read`:** an Approver cannot decide on
  a change it cannot read. The read was listed as implied, not
  decided — D-01 says "Approver: `itsm.change:approve` only",
  which read strictly would leave the Approver unable to open the
  change. **STEP 3 DECISION (implemented 2026-12-01, engine
  `rust/src/engine.rs`):** Approver holds `itsm.change:read` as a
  companion to `itsm.change:approve`, and nothing else new —
  "approve only" is read as being about *write* scope, not about
  blinding the approver. **Needs the user's confirmation**; if the
  user rejects it, the grant is removed and approval decisions
  must be rendered from a read-scoped view instead.
- **Approver + `itsm.incident:read`:** **RESOLVED — APPROVED DIRECTION
  (2026-12-01 open-decisions resolution, decision 1):** Approver roles
  receive `itsm.incident:read` for relevant incident context, so an
  Approver deciding a change created from an incident can open the
  linked incident. **NOT YET IMPLEMENTED** — the grant is approved
  direction only; no code change is authorized by that record, so the
  engine still does not grant it. Implementation needs separate
  approval. OPEN-8 is resolved by this decision, not by code.
- **STEP 4 DECISION (implemented 2026-12-01, engine
  `rust/src/engine.rs`, `rust/src/itsm_step4.rs`):** OPEN-2
  option (a) — the matrix's recommendation — is implemented:
  Operator holds `itsm.problem:write`, `itsm.request:write`,
  `itsm.cmdb:write`, `itsm.knowledge:write` (plus the `:read`s,
  plus `itsm.catalog:read` and `itsm.sla:read`); `itsm.catalog:write`
  and `itsm.sla:manage` stay Admin-only. OPEN-3 is implemented as
  one shared `itsm.approval:decide`, held by Approver alongside
  `itsm.change:approve`. Approver also holds `itsm.request:read`
  and `itsm.knowledge:read` as necessary companions — the same
  logic as the Step 3 `itsm.change:read` companion, since an
  approver cannot decide a request or knowledge-publish approval
  it cannot read. **CONFIRMED by the user's 2026-12-01 open-decisions
  resolution (decision 2):** the companion grants
  (`itsm.change:read`, `itsm.approval:decide`, `itsm.request:read`,
  `itsm.knowledge:read`) are confirmed, not rolled back. The
  `itsm.incident:read` grant (OPEN-8) is approved direction only by
  the same record and is NOT YET IMPLEMENTED (see the note above).
- **Approver's existing `change:approve`:** see §5 OPEN-6 — the
  existing AAA permission and the new `itsm.change:approve` must
  be reconciled (alias, rename, or two distinct permissions).
- **Operator + execute/verify:** D-01 does not name them. The
  Operator is the working role that builds and requests changes
  (verified role description), and the Architecture's five-state
  model gives execution and verification their own permissions.
  **PROPOSED:** Operator holds both, subject to SoD
  (approver ≠ executor, executor ≠ verifier — see the SoD note).
  If the user wants execution Admin-only, this is the cell to
  change.

## 3. Operation × role matrix

Every operation lists its required permission(s) and the role(s)
that hold them under §2. "—" means no built-in role holds it
(Admin only, or OPEN). Change rows are **implemented in Step 3**
(2026-12-01, engine `rust/src/itsm.rs`, migration v3); the §3.2
rows below are the as-built matrix. Problem / request /
catalog / CMDB / SLA / knowledge rows (§§3.3–3.8) are
**implemented in Step 4** (2026-12-01, engine
`rust/src/itsm_step4.rs`, migration v4) as the Step 4 decisions
recorded in §2 / §5 — the matrix's OPEN-2 option (a) and
OPEN-3 recommendations, implemented, **needing the user's
confirmation**.

### 3.1 Incidents (Step 2)

| Operation | Required permission(s) | Admin | Operator | Approver | Read-Only |
|---|---|---|---|---|---|
| List / view incident | `itsm.incident:read` | ● | ● | ● (2026-12-01 resolution — APPROVED, NOT YET IMPLEMENTED) | ● |
| Create incident | `itsm.incident:write` | ● | ● | — | — |
| Edit incident fields / transition state | `itsm.incident:write` | ● | ● | — | — |
| Add comment / work note | `itsm.incident:write` | ● | ● | — | — |
| Link incident to problem / CI | `itsm.incident:write` (+ `itsm.cmdb:read` for the CI) | ● | ● | — | — |
| Resolve / close incident | `itsm.incident:write` | ● | ● | — | — |
| Reopen incident | `itsm.incident:write` | ● | ● | — | — |
| Create knowledge draft from resolution | `itsm.incident:read` + `itsm.knowledge:write` | ● | ● (Step 4 decision) | — | — |
| Soft-delete incident | `itsm.record:delete` | ● | — | — | — |
| Export incident (JSON/CSV) | `itsm.incident:read` | ● | ● | ● (2026-12-01 resolution — APPROVED, NOT YET IMPLEMENTED) | ● |

### 3.2 Changes (Step 3 — implemented 2026-12-01)

| Operation | Required permission(s) | Admin | Operator | Approver | Read-Only |
|---|---|---|---|---|---|
| List / view change | `itsm.change:read` | ● | ● | ● | ● |
| Create change (draft) | `itsm.change:write` | ● | ● | — | — |
| Edit change / schedule / plan | `itsm.change:write` | ● | ● | — | — |
| Request approval | `itsm.change:write` | ● | ● | — | — |
| Approve / reject change | `itsm.change:approve` | ● | — | ● | — |
| Revoke an approval (before execution) | `itsm.change:approve` | ● | — | ● | — |
| Dry-run a change | `itsm.change:execute` | ● | ● | — | — |
| Execute a change | `itsm.change:execute` + `aaa.apply:request` | ● | ● | — | — |
| Roll back a change | `itsm.change:execute` | ● | ● | — | — |
| Verify an executed change | `itsm.change:verify` | ● | ● | — | — |
| Create / edit standard-change template | `itsm.change:write` | ● | ● | — | — |
| Manage change calendar / freeze periods | `itsm.change:write` | ● | ● | — | — |
| Soft-delete change | `itsm.record:delete` | ● | — | — | — |

### 3.3 Problems (Step 4)

| Operation | Required permission(s) | Admin | Operator | Approver | Read-Only |
|---|---|---|---|---|---|
| List / view problem | `itsm.problem:read` | ● | ● | — | ● |
| Create / edit / transition problem | `itsm.problem:write` | ● | ● (Step 4 decision) | — | — |
| Link incidents to problem | `itsm.problem:write` | ● | ● (Step 4 decision) | — | — |
| Record root cause / known error | `itsm.problem:write` | ● | ● (Step 4 decision) | — | — |
| Soft-delete problem | `itsm.record:delete` | ● | — | — | — |

### 3.4 Service requests & catalog (Step 4; intake in Step 2)

| Operation | Required permission(s) | Admin | Operator | Approver | Read-Only |
|---|---|---|---|---|---|
| Browse catalog | `itsm.catalog:read` | ● | ● | — | ● |
| View request | `itsm.request:read` | ● | ● | ● (Step 4 decision) | ● |
| Submit a request | `itsm.request:write` | ● | ● (Step 4 decision) | — | — |
| Fulfil a request task | `itsm.request:write` | ● | ● (Step 4 decision) | — | — |
| Create / edit / publish catalog item | `itsm.catalog:write` | ● | — | — | — |
| Soft-delete request / catalog item | `itsm.record:delete` | ● | — | — | — |

### 3.5 CMDB (Step 4)

| Operation | Required permission(s) | Admin | Operator | Approver | Read-Only |
|---|---|---|---|---|---|
| List / view CI or relationship | `itsm.cmdb:read` | ● | ● | — | ● |
| Create / edit CI | `itsm.cmdb:write` | ● | ● (Step 4 decision) | — | — |
| Transition CI lifecycle | `itsm.cmdb:write` | ● | ● (Step 4 decision) | — | — |
| Create / delete relationship | `itsm.cmdb:write` | ● | ● (Step 4 decision) | — | — |
| Add / edit CI class definition | `itsm.cmdb:write` | ● | — | — | — |
| Reconcile / import CIs (manual) | `itsm.cmdb:write` | ● | ● (Step 4 decision) | — | — |
| Soft-delete CI | `itsm.record:delete` | ● | — | — | — |

**2026-12-01 resolution (decision 13) — APPROVED DIRECTION, NOT
IMPLEMENTED:** class-definition management must be restricted; `:write`
must not implicitly authorize schema/class management. The direction is
a dedicated permission for class-definition management (e.g.
`itsm.cmdb:manage`, Admin-only) following the `:write` = record data /
`:manage` = definitions, policies, configuration rule (see §5 OPEN-1).
Until that permission is implemented under separate approval, the row
above stays as implemented, and the engine behaviour recorded in the
contract (OPEN-1: `itsm.cmdb.createClass` currently gates on
`itsm.cmdb:write`, so class-definition management is Operator-reachable)
is unchanged by this record. Operator must not implicitly gain
class-definition management.

### 3.6 SLA (Step 4)

| Operation | Required permission(s) | Admin | Operator | Approver | Read-Only |
|---|---|---|---|---|---|
| View SLA policy / breach status | `itsm.sla:read` | ● | ● | — | ● |
| Create / edit SLA policy or calendar | `itsm.sla:manage` | ● | — | — | — |
| Override an incident's SLA assignment | `itsm.sla:manage` | ● | — | — | — |

### 3.7 Knowledge (Step 4)

| Operation | Required permission(s) | Admin | Operator | Approver | Read-Only |
|---|---|---|---|---|---|
| Read knowledge article | `itsm.knowledge:read` | ● | ● | ● (Step 4 decision) | ● |
| Create / edit draft article | `itsm.knowledge:write` | ● | ● (Step 4 decision) | — | — |
| Publish / retire article | `itsm.knowledge:write` | ● | ● (Step 4 decision) | — | — |
| Soft-delete article | `itsm.record:delete` | ● | — | — | — |

**2026-12-01 resolution (decision 11) — APPROVED DIRECTION, NOT
IMPLEMENTED:** knowledge publishing must enforce governed approval
policies and auditable revision-specific approval. The engine currently
enforces reviewer ≠ author SoD on publish and offers
`itsm.knowledge.requestApproval`, but NO approval-policy gate is wired
into publish (see §5 OPEN-7). Wiring the gate needs separate approval;
until then the row above stays as implemented.

### 3.8 Approvals (shared service; ITSM list separate from AAA — D-02)

| Operation | Required permission(s) | Admin | Operator | Approver | Read-Only |
|---|---|---|---|---|---|
| View change approval queue / instance | `itsm.change:read` | ● | ● (own changes) | ● | ● |
| View non-change approval queue / instance | `itsm.approval:decide` (the queue is visible to deciders, not to every reader — engine `itsm.approval.list` gates on the decide permission) | ● | — | ● | — |
| Decide (approve/reject) a change | `itsm.change:approve` | ● | — | ● | — |
| Decide (approve/reject) a non-change record | `itsm.approval:decide` | ● | — | ● (Step 4 decision) | — |
| Delegate a pending decision | holder of the decide permission for that record | ● | — | ● | — |
| Create / edit approval policy | `policy:admin` (existing) | ● | — | — | — |

**ASSUMPTION:** approval *policies* are administered under the
existing `policy:admin` permission (they are policies, and the
engine already has that permission). **OPEN:** confirm, or assign
a dedicated `itsm.approval:manage`.

### 3.9 Integrations (Steps 7–8)

| Operation | Required permission(s) | Admin | Operator | Approver | Read-Only |
|---|---|---|---|---|---|
| List the adapter registry | Any valid session | ● | ● | ● | ● |
| View instance / mapping / sync status / review queue / health | `integration:admin` or `itsm.sync:manage` | ● | ● | — | — |
| Connect / disconnect instance | `integration:admin` | ● | — | — | — |
| Test a connection (`integration.instance.testConnection`) | `integration:admin` | ● | — | — | — |
| Import an OpenAPI definition / test a generic connection | `integration:admin` | ● | — | — | — |
| Read a Layer-3 source snapshot | `integration:admin` | ● | — | — | — |
| Approve a mapping / mapping version | `itsm.sync:manage` | ● | ● | — | — |
| Discover capabilities (live probe) | `itsm.sync:manage` | ● | ● | — | — |
| Run import / sync | `itsm.sync:manage` | ● | ● | — | — |
| Review / resolve a sync conflict | `itsm.sync:manage` | ● | ● | — | — |
| Link records manually (1:1 correlation) | `itsm.sync:manage` | ● | ● | — | — |
| Opt an instance into trusted auto-import (S-02) | `integration:admin` | ● | — | — | — |
| Manage instance credentials | `integration:admin` + `secret:reference:manage` | ● | — | — | — |

**Step 7 decision (implemented 2026-12-01):** the D-01 minimal additive
set is `integration:admin` (Admin only, seeded in `ALL_PERMISSIONS` /
`BUILTIN_ROLES`) and `itsm.sync:manage` (Admin + Operator). This resolves
the matrix's OPEN-5 marks on the Operator column: Operator **does** hold
`itsm.sync:manage` (view, mapping, discover, sync, review, link) and
**does not** hold `integration:admin` (instance/credential administration,
connection tests, trusted auto-import opt-in, snapshot reads, OpenAPI
import). Approver and Read-Only hold neither, and the engine refuses
even read access for them (only `integration.adapters.list` is
session-readable). **Needs user confirmation** (recorded as a Step 7
decision in `docs/itsm/MOLECULE_ITSM_PERMISSION_MATRIX.md` §3.9): the
D-01 literal said `integration:admin` administers instances; the split
of connection-testing and OpenAPI import to `integration:admin` (rather
than `itsm.sync:manage`) follows from that. **CONFIRMED by the user's
2026-12-01 open-decisions resolution (decision 4):** the Step 7 split
is approved — `integration:admin` for connection tests and OpenAPI
import/configuration administration, `itsm.sync:manage` for
synchronization operational management. Existing databases do NOT
auto-seed the new grants on upgrade (Step 2 precedent — OPEN-7-2); an
Admin must grant them via `roles.update`. Fresh installs get them via
`BUILTIN_ROLES`. The same resolution directs that the upgrade
grant-seeding gap be fixed and made auditable (fix NOT yet
implemented).

### 3.10 Search (Step 6)

| Operation | Required permission(s) | Admin | Operator | Approver | Read-Only |
|---|---|---|---|---|---|
| Search ITSM records | The `:read` permission of each class searched (permission-aware queries; S-19) | ● | ● | ● (changes) | ● |
| View search status / list field mappings | Any valid session; counts are `null` for types the caller cannot read (no permission of their own) | ● | ● | ● | ● |
| Rebuild index / run reconciliation | `search:admin` | ● | — | — | — |
| Change search provider (FTS5 ↔ ES) | `search:admin` | ● | — | — | — |
| Edit indexed-field mappings | `search:admin` | ● | — | — | — |

**Step 6 decision (implemented 2026-12-01, commits `662a43f` /
`97694fa`):** there is deliberately **NO `search:read` permission**.
Search is gated by each record class's existing `:read` permission
(`read_permission` / `can_read` in `rust/src/search.rs`; user/device/
role use any-of gates — `user:admin` / `service:admin` / `role:admin`
or `aaa.intent:read`). `search:admin` (Admin only, seeded in
`ALL_PERMISSIONS`, picked up by existing databases at startup via
the idempotent seeding) gates `search.reindex`, `search.reconcile`
and `search.mappings.update` only. `search.status` and
`search.mappings.list` are session-readable: a caller with no
per-class `:read` sees `null` counts and no results, never an
error. Approver still has no `itsm.incident:read` (OPEN-8, open
since Step 3/4) — search inherits this: an Approver sees no
incident titles, snippets, or counts. The "Change search provider"
row is a Step 11 operation (ES is a stub reporting
`not-configured` in Step 6); there is no provider-switch method in
this step. Full mappings + redaction list:
`docs/itsm/MOLECULE_ITSM_SEARCH_MAPPINGS_V1.md`.

**Step 11 decision (implemented 2026-12-01): NO new permission.**
All six `search.elasticsearch.*` methods (`configure`,
`getConfig`, `disable`, `probe`, `rebuild`, `reconcile`) require
the existing `search:admin` (Admin only). The ES provider is
administered, not used, through these methods: `search.query`
stays permission-aware per record class with no `search:read`,
and ES candidates are re-fetched + re-validated in Rust before
being returned, so the cluster never decides what a caller may
see. The API key is a secret reference only (`apiKeySecretId`);
its value is never returned, logged, or emitted. The bundling
gate (OPEN-11-1, licence sign-off) is still open — Model B is not
shipped/approved until the user picks Elasticsearch 9.5.7 (ELv2)
or OpenSearch 3.10.1 (Apache 2.0).

### 3.11 ML / decision intelligence (Steps 9–12)

| Operation | Required permission(s) | Admin | Operator | Approver | Read-Only |
|---|---|---|---|---|---|
| View a suggestion on a record | The record's `:read` permission | ● | ● | ● (changes) | ● |
| Accept / reject / correct a suggestion | The record's `:write` permission | ● | ● | — | — |
| Read intelligence status / providers / use cases | Any valid session | ● | ● | ● | ● |
| Inspect a record's extracted features | The record's `:read` permission | ● | ● | ● (changes) | ● |
| List / read decisions, feedback on a decision | The source record's `:read` permission | ● | ● | ● (changes) | ● |
| Administer models (register / approve / activate / deprecate / quarantine / rollback) | `intel:admin` | ● | — | — | — |
| Administer datasets (create / quarantine / unquarantine) and run evaluations | `intel:admin` | ● | — | — | — |
| List feedback across decisions (curation input) | `intel:admin` | ● | — | — | — |
| Read the feedback summary (per-use-case / per-model) | `intel:admin` | ● | — | — | — |
| Set per-use-case thresholds | `intel:admin` | ● | — | — | — |
| Read per-use-case thresholds | Any valid session | ● | ● | ● | ● |
| Run a model comparison / fit a calibration | `intel:admin` | ● | — | — | — |
| List / read comparisons and calibrations | `intel:admin` | ● | — | — | — |
| Run the change-risk gate (record a verdict) | `intel:admin` | ● | — | — | — |
| List / read gate verdicts | Any valid session | ● | ● | ● | ● |
| Enable / disable an ML provider | `ml:configure` (design-doc proposal — NOT seeded in Step 9) | ● | — | — | — |
| Approve training/evaluation data (S-20) | `ml:configure` (design-doc proposal — NOT seeded in Step 9) | ● | — | — | — |
| Set per-use-case evaluation thresholds | `ml:configure` (design-doc proposal — NOT seeded in Step 9) | ● | — | — | — |

**Step 12 decision (implemented 2026-12-01): NO new
permission.** All privileged Step 12 operations reuse the
existing `intel:admin` (Admin only): thresholds set,
feedback summary, comparison run, calibration fit, gate run.
Reads exposing no record text need only a valid session:
thresholds get, gate list/get. Comparison/calibration
list/get stay `intel:admin` (they expose evaluation
configuration, not record text, but are admin curation
surfaces by design). The `ml:configure` rows above remain
design-doc proposals, unseeded: threshold-setting is
governed through `intel:admin` in Step 12, as the Step 9
note anticipated — whether to split provider configuration
from data governance later is still open. Recording a gate
verdict never un-gates `change.risk` (OPEN-12-1).

**Step 9 decision (2026-12-01):** the implemented admin
permission for the intelligence foundation is `intel:admin`
(Admin only, seeded in `ALL_PERMISSIONS` in `engine.rs` and
auto-seeded on startup), not the `ml:configure` permission the
design docs proposed. Step 9 keeps one admin permission for
model/dataset/evaluation administration (minimal additive
change, D-01); provider enable/disable, training-data approval,
and threshold-setting are governed through `intel:admin` in
Step 9 because no separate provider-configuration or
data-governance operation exists yet — the `ml:configure` rows
above remain design-doc proposals, unseeded, until a step
needs to split provider configuration from data governance.
Whether to split them later (e.g. Step 10) is still open.

No separate "view suggestions" permission is proposed: a
suggestion is shown only on a record the caller may already read,
so the record's `:read` permission is the gate. If a future
suggestion type is shown outside a record's context, a dedicated
permission will be needed — **OPEN**, flagged here rather than
invented now.

### 3.12 Audit access

| Operation | Required permission(s) | Admin | Operator | Approver | Read-Only |
|---|---|---|---|---|---|
| Read ITSM audit entries | `audit:read` (existing) | ● | — | ● (already held) | ● (already held) |
| Verify audit hash chain | `audit:read` | ● | — | ● | ● |
| Delete audit rows | **No permission grants this by default.** Deletion of audit rows must itself be audited and permission-gated (D-21). | — | — | — | — |

**OPEN:** which permission, if any, may delete audit rows, and
whether that operation exists at all in v1. Recommendation: no
audit-row deletion in v1; the question is deferred to Step 13
hardening, not answered by inventing a permission here.

### 3.13 Custom-field administration

| Operation | Required permission(s) | Admin | Operator | Approver | Read-Only |
|---|---|---|---|---|---|
| View custom-field definitions | `itsm.custom-fields:manage` or any `:read` on the scoped record type | ● | ● | — | ● |
| Create / edit / deactivate a definition | `itsm.custom-fields:manage` | ● | — | — | — |
| Run an explicit value migration | `itsm.custom-fields:manage` | ● | — | — | — |
| Write a custom-field value on a record | The record's `:write` permission (Custom Fields doc §4) | ● | ● | — | — |

### 3.14 Dashboards & saved views (D-03)

| Operation | Required permission(s) | Admin | Operator | Approver | Read-Only |
|---|---|---|---|---|---|
| View ITSM dashboard widgets | The `:read` permissions of the classes shown | ● | ● | ● | ● |
| Save a personal view | Own session; stored via the engine, never renderer localStorage (D-03) — no extra permission | ● | ● | ● | ● |

## 4. Enforcement rules (all VERIFIED pattern, applied to ITSM)

- **Engine-enforced, never UI-only.** The renderer disables
  buttons as presentation only; the Rust engine refuses with
  `PERMISSION_DENIED` (the AAA pattern, verified in Phase D).
  Every method in §3 must check the caller's session permissions
  before touching state.
- **Unknown ≠ allowed.** A session without the required permission
  is refused; there is no default-allow and no permission that is
  "implied" by another unless this matrix says so.
- **External-owned mirrors (S-01):** an imported record that is an
  external-owned read-only mirror is not editable by *any* role,
  including Admin, until ownership is declared — the mirror rule
  overrides the `:write` permission. The refusal must name the
  owner system and instance (reason string, per S-01).
- **Denials are audited.** Permission-denied attempts on ITSM
  operations are audit events (Security doc §8, following the AAA
  pattern).
- **Custom roles:** an Admin may create custom roles from any
  subset of the §1 permissions (existing `roles.create` /
  `roles.update` flow, validated against the known permission
  list). Custom roles cannot grant a permission that does not
  exist, and cannot change built-in roles.

## 5. Open questions (do not implement until decided)

- **OPEN-1 — `:write` vs `:manage` naming.** D-01's examples use
  `itsm.cmdb:write`, but the CMDB Model doc §2.2 recommends
  `itsm.cmdb:manage` for class-definition management, the Field
  Dictionary proposes `itsm.sla:manage`, and the Custom Fields doc
  proposes `itsm.custom-fields:manage`. The governing docs do not
  agree on when an operation is `:write` and when it is `:manage`.
  Recommendation: `:write` = record data; `:manage` = definitions,
  policies, and configuration. That would make CMDB record writes
  `itsm.cmdb:write` and class-definition management
  `itsm.cmdb:manage` (a second permission, Admin-only). Needs a
  naming decision before Step 2 code.
  **RESOLVED — APPROVED DIRECTION (2026-12-01 open-decisions
  resolution, decision 13):** the recommendation is adopted as
  direction — class-definition management must be restricted and
  `:write` must not implicitly authorize schema/class management.
  A dedicated permission (e.g. `itsm.cmdb:manage`, Admin-only) is
  planned. **NOT YET IMPLEMENTED** — no new permission exists in
  code; `itsm.cmdb.createClass` still gates on `itsm.cmdb:write`
  (Operator-reachable) until the permission is implemented under
  separate approval. Operator must not implicitly gain
  class-definition management.
- **OPEN-2 — Operator's write scope beyond incident/change.**
  D-01 grants Operator "incident/change write + apply-request"
  and nothing else. Steps 2–4 also need someone to write
  problems, requests, CIs, and knowledge. Options: (a) extend
  Operator to `itsm.problem:write`, `itsm.request:write`,
  `itsm.cmdb:write`, `itsm.knowledge:write`; (b) keep Operator
  narrow and require Admin for those writes; (c) add a new
  built-in role (e.g. "ITSM Operator"). Recommendation: (a) —
  Operator is the working role and the alternative strands Step 4
  with no non-Admin writer. **STEP 4 DECISION (implemented
  2026-12-01, per this note's recommendation (a)):** Operator
  holds all four writes (plus `itsm.catalog:read` and
  `itsm.sla:read`); `itsm.catalog:write` and `itsm.sla:manage`
  stay Admin-only. **Needs the user's confirmation**; if the
  user rejects it, the four grants are removed from
  `BUILTIN_ROLES` and Step 4 writes become Admin-only.
- **OPEN-3 — Approval decisions on non-change records.** The
  approval service is shared (Domain Model §7), but D-01 names
  only `itsm.change:approve`. Is there one `itsm.approval:decide`
  permission, one `:approve` per record type, or is change the
  only approvable record in v1? Recommendation: one shared
  `itsm.approval:decide`, held by Approver alongside
  `itsm.change:approve`, so the shared service has one gate.
  **STEP 4 DECISION (implemented 2026-12-01, per this note's
  recommendation):** one shared `itsm.approval:decide`, held by
  Approver; the generic approval service (`itsm.approval.*`,
  `itsm.request.decideApproval`, `itsm.knowledge.requestApproval`)
  gates on it. **Needs the user's confirmation**.
- **OPEN-4 — Deletion permission shape.** D-21 requires deletion
  to be "explicit, permission-gated, audited" but names no
  permission. This note proposes a single `itsm.record:delete`
  (Admin-only). Alternative: per-aggregate `:delete` permissions
  (e.g. `itsm.incident:delete`). Needs a decision; the single
  permission is a recommendation, not a fact.
- **OPEN-5 — Sync operator role.** D-01 gives Operator no
  integration admin, but running a sync and resolving conflicts
  is operator work, not necessarily Admin work. This note proposes
  `itsm.sync:manage` as the operator-level permission and leaves
  its assignment to Operator open. Needs a decision.
- **OPEN-6 — `change:approve` (existing) vs `itsm.change:approve`
  (new).** The Approver role already holds `change:approve` for
  AAA change approvals. D-01 says Approver gets
  `itsm.change:approve` only. The governing docs never state
  whether the ITSM permission is a rename of, an alias for, or a
  second permission alongside the AAA one. **STEP 3 DECISION
  (implemented 2026-12-01, per this note's recommendation):**
  the two are DISTINCT permissions — AAA approvals stay on
  `change:approve`; ITSM approvals on `itsm.change:approve`,
  because D-02 keeps the two approval lists separate and merging
  the permissions would blur that separation. The AAA approval
  store is untouched by Step 3. **CONFIRMED by the user's
  2026-12-01 open-decisions resolution (decision 3):**
  `change:approve` and `itsm.change:approve` remain distinct; AAA
  and ITSM approval permissions remain separate. OPEN-6 is
  resolved.
- **OPEN-8 — Approver cannot read incidents (Step 3 open item).**
  Approver holds no `itsm.incident:read` in Step 3 (carried from
  Step 2). A change created from an incident links to it, but the
  Approver deciding that change cannot open the incident record.
  Options: (a) grant Approver `itsm.incident:read`; (b) keep
  Approver blind to incidents and show only the change's own
  pre-filled context; (c) a read-scoped incident view for
  approvers. **STILL OPEN after Step 4 (2026-12-01):** Approver
  gained `itsm.request:read` and `itsm.knowledge:read` as
  companions for the records it decides (Step 4 decision), but
  `itsm.incident:read` was deliberately NOT granted — the
  incident-blindness for change approvals is unchanged and still
  needs a user decision.
  **RESOLVED — APPROVED DIRECTION (2026-12-01 open-decisions
  resolution, decision 1):** option (a) — Approver roles receive
  `itsm.incident:read` for relevant incident context. **NOT YET
  IMPLEMENTED** — the grant is approved direction only; no code
  change is authorized by that record. See §2 (table + note).
- **OPEN-7 — Knowledge publish gate.** The Domain Model says
  "nothing auto-publishes" and a human reviews and publishes, but
  no permission is named for publishing. This note folds publish
  into `itsm.knowledge:write`; if publishing needs a separate
  gate (e.g. Approver review), that is a new permission and a new
  SoD rule. **PARTLY RESOLVED in Step 4 (2026-12-01):** publish
  stays under `itsm.knowledge:write`, AND the engine enforces a
  reviewer ≠ author SoD on publish. The shared approval service
  is available for knowledge (`itsm.knowledge.requestApproval`)
  but NO approval-policy gate was wired into publish — whether
  publish should REQUIRE an approval instance remains open.
  **RESOLVED — APPROVED DIRECTION (2026-12-01 open-decisions
  resolution, decision 11):** knowledge publishing must enforce
  governed approval policies and auditable revision-specific
  approval. **NOT YET IMPLEMENTED** — the gate is not wired;
  wiring it needs separate approval. See §3.7.

## 6. What this note does not decide

- Exact JSON-RPC method names and parameter shapes (Step 2
  implementation contract).
- Whether a new built-in role is added (see OPEN-2, option (c)).
- Any permission for a workflow engine beyond S-11 (ECA rules are
  out of Step 2 scope).
- Numeric thresholds, quotas, or rate limits on any operation.

## 7. Step 5 — shared events (appended 2026-12-01; design note only)

**Status: NOT IMPLEMENTED — design note only, appended by the Step 5
Track B note. No permission in this section exists in code yet.
Nothing in §§1–6 above is changed by this section; where this
section overlaps an earlier item it says so explicitly.**

- **Step:** Step 5 (shared events), Track B
- **Governing sources:** `MOLECULE_ITSM_EVENT_DRIVEN_ARCHITECTURE.md`
  (§§3, 5, 7, 11), `MOLECULE_ITSM_EVENT_CATALOGUE.md` (§11),
  `MOLECULE_ITSM_OPEN_DECISIONS.md` (S-10, S-11, D-09 + the
  2026-12-01 Kafka/Laya/ES decision update),
  `MOLECULE_ITSM_KAFKA_EVALUATION.md` (OPEN-13–OPEN-16),
  `MOLECULE_ITSM_CONSUMER_CONTRACT.md` (§§6–8),
  `MOLECULE_ITSM_ECA_DESIGN_NOTE.md` (OPEN-10–OPEN-12, OPEN-17–
  OPEN-19), `docs/phase-c-contract.md` (Step 2 outbox contract).
- **Legend:** as in the header of this document. **STEP 5 DECISION**
  means implemented-or-specified in Step 5, needing the user's
  confirmation, in the same pattern as the Step 3 and Step 4
  decisions recorded in §§2/5.

### 7.1 The two new permissions

| Permission | Meaning | Status |
|---|---|---|
| `events:read` | Read the event stream: list/inspect outbox events, DLQ entries, consumer registrations, rule definitions, rule-run records, and event health (`event-dispatcher` / `event-outbox` / `kafka-producer` entries). Read-only: it never retries, discards, replays, reconfigures, or changes a rule | **STEP 5 DECISION** — name per the Step 5 commission |
| `events:manage` | Administer the event system: DLQ retry / discard / replay; consumer registration / deregistration; ECA rule create / update / enable / disable (and rule soft-delete until OPEN-18 is decided); Kafka producer configuration (broker connection profile); controlled replay | **STEP 5 DECISION** — name per the Step 5 commission |

Both permissions are **additive** under `apiVersion: "1"` (same
pattern as Steps 2–4) and are enforced by the engine, never UI-only
(§4). Neither permission grants any ITSM record read/write by
itself: a caller with `events:read` who cannot read incidents sees
event *metadata* (type, aggregate id, timestamps) but the event
payloads it inspects are the same id/state/code payloads the stream
carries — and any follow-up record fetch (e.g. `itsm.incident.get`
for a description) is gated by that record's own `:read` permission,
exactly as the Consumer Contract §1 requires. **OPEN:** whether
`events:read` alone is sufficient to inspect full outbox payloads,
or whether payload inspection additionally requires the owning
record's `:read` permission. Recommendation: payload inspection
requires the owning record's `:read` (the stream carries no free
text, but the principle is the same as §3.10 search — permission-aware
throughout). Recorded as OPEN-20 below; until decided, Track A
implements the stricter reading (record `:read` required).

### 7.2 Role grants (Step 5 decision)

| Permission | Admin | Operator | Approver | Read-Only |
|---|---|---|---|---|
| `events:read` | ● | ● | ● | ● |
| `events:manage` | ● | — | — | — |

- **Admin:** all (both permissions), as with every Step 5 addition.
- **Operator:** `events:read` only. An Operator can watch the event
  stream, inspect the DLQ, and read rule definitions — the working
  role needs to see why an event did not arrive — but cannot retry,
  discard, replay, reconfigure Kafka, or change a rule. No approvals,
  no integration admin: consistent with D-01.
- **Read-Only:** `events:read` only. Read-only ITSM extends to
  read-only events; no management capability.
- **Approver:** `events:read` only. An Approver can inspect the
  events behind a change it is deciding (the same companion logic
  as the Step 3 `itsm.change:read` grant), but cannot manage the
  event system.
- **Custom roles** may hold either permission (validated against the
  known permission list, §4). Built-in roles cannot have their
  permissions changed at runtime (§0) — adding these grants to the
  built-ins is a `BUILTIN_ROLES` seed change plus the idempotent
  upgrade seeding, as in Steps 2–4.

### 7.3 Operation × role matrix (Step 5)

Method names below are **PROPOSED** (following the existing
`itsm.outbox.*` naming from the Step 2 contract); Track A owns the
final method names. The *permission gating* is what this section
decides, not the names.

| Operation | Required permission(s) | Admin | Operator | Approver | Read-Only |
|---|---|---|---|---|---|
| List / inspect outbox events | `events:read` | ● | ● | ● | ● |
| View outbox / dispatcher / Kafka health | `events:read` | ● | ● | ● | ● |
| List / inspect DLQ entries | `events:read` | ● | ● | ● | ● |
| Retry a DLQ entry (one / bulk) | `events:manage` | ● | — | — | — |
| Discard a DLQ entry (reason required, audited) | `events:manage` | ● | — | — | — |
| Controlled replay (reason required, audited, bounded batches) | `events:manage` | ● | — | — | — |
| Register / deregister a consumer | `events:manage` | ● | — | — | — |
| Create / update an ECA rule (incl. new version) | `events:manage` | ● | — | — | — |
| Enable / disable an ECA rule | `events:manage` | ● | — | — | — |
| Soft-delete an ECA rule | `events:manage` (interim — see OPEN-18) | ● | — | — | — |
| Configure Kafka producer (broker connection profile) | `events:manage` | ● | — | — | — |
| Enable / disable the Kafka producer | `events:manage` | ● | — | — | — |
| View rule definitions / rule-run records | `events:read` | ● | ● | ● | ● |

**Note on existing outbox methods:** the Step 2 contract gates
`itsm.outbox.status` / `.list` on `itsm.incident:read` and
`itsm.outbox.dispatch` on `itsm.incident:write`. Step 5 does **not**
re-gate those existing methods retroactively in this note — the
Step 5 methods above are new methods with the new permissions.
Whether the Step 2 outbox methods are re-gated onto
`events:read` / `events:manage` (and what happens to existing
callers) is a Track A migration decision, recorded as OPEN-21
below. Until decided, both gatings coexist: the old methods keep
their Step 2 gates, the new methods use the Step 5 gates.

### 7.4 Why `events:manage` (not `integration:admin` / `service:admin`)

The Architecture doc §5.4 left this open: DLQ replay/purge gated on
"`service:admin` or a future `integration:admin` permission —
**[UNRESOLVED]** whether a new permission is introduced or
`service:admin` covers it" (Architecture §11 item 9). This section
decides it for Step 5, and the decision needs the user's
confirmation (OPEN-9):

**`events:manage` was chosen instead, because:**

1. **Scope match.** `service:admin` is a AAA-service permission
   (it administers the TACACS+/RADIUS service surface). DLQ, rules,
   and Kafka configuration are *event-system* administration, not
   AAA-service administration; putting them under `service:admin`
   would grant event control to a role that holds it for an unrelated
   reason, and would let a future narrowing of `service:admin` silently
   remove event control.
2. **`integration:admin` is the wrong level.** `integration:admin`
   (D-01, **DECIDED**) administers *external integrations*: connecting
   instances, managing credentials, approving mappings, trusted
   auto-import. DLQ retry and ECA rule administration are local,
   everyday operational acts — an Admin doing DLQ triage should not
   need the credential-management permission, and an integration Admin
   should not get workflow-rule control as a side effect. Keeping the
   two separate preserves D-01's minimal-additive principle.
3. **Least privilege for the working Admin.** `events:manage` is
   grantable to a custom role on its own (e.g. an "Event Operator"
   custom role), so event administration can be delegated without
   delegating integration credentials or AAA service administration.
   Neither `service:admin` nor `integration:admin` allows that split.
4. **Consistency with Steps 3–4.** The Step 3/4 pattern was to add
   one narrowly-scoped permission per new capability area
   (`itsm.sla:manage`, `itsm.custom-fields:manage`) rather than
   reusing a broad admin permission. `events:manage` follows that
   pattern for the event system.

**STEP 5 DECISION (needs the user's confirmation):** DLQ retry /
discard / replay, consumer registration, ECA rule administration,
and Kafka configuration gate on `events:manage` (Admin-only among
built-in roles). If the user rejects it, the fallback is the
Architecture §5.4 open question as written: DLQ/replay under
`service:admin`, Kafka configuration under `integration:admin`, and
rule administration under a to-be-named permission — and this section
is amended accordingly. The fallback is recorded, not assumed.

### 7.5 Step 2 open item CLOSED by Step 5

**CLOSED (2026-12-01, Step 5):** the Step 2 contract's "No
dead-letter producer exists in Step 2 (nothing can fail delivery
with no consumers); the status exists for later steps." Step 5 is
the later step: with registered local consumers (ECA rules engine,
Kafka transport) and the dispatcher registry (Consumer Contract
§§7–8), delivery can now fail, so the DLQ producer, the DLQ
inspection/retry/discard operations (§7.3), and the `events:manage`
gate on them exist as designed. The Step 2 statement is preserved
as history (Step 2 genuinely had no DLQ producer); it is closed,
not rewritten.

### 7.6 Step 5 open items (numbering continues §5: OPEN-1–OPEN-8)

- **OPEN-9 — `events:manage` vs `integration:admin` /
  `service:admin` (§7.4).** **STEP 5 DECISION:** `events:manage`
  (Admin-only among built-ins) gates DLQ retry/discard/replay,
  consumer registration, ECA rule administration, and Kafka
  configuration. **CONFIRMED by the user's 2026-12-01
  open-decisions resolution (decision 9):** dedicated
  `events:manage` is adopted; replay and destructive capabilities
  must not be implicitly granted by it (see §7.7 for the
  `events:replay` / `events:admin` boundaries). The §7.4 fallback
  (DLQ/replay under `service:admin`, Kafka configuration under
  `integration:admin`) is no longer live. OPEN-9 is resolved.
- **OPEN-10 — Notification fan-out for ECA seed rules 2–4 (narrowed by verification, 2026-12-01).** `notification.send` exists as a Step 5 ECA action type emitting `itsm.notification.sent` into the outbox (event-only, per the Domain Model); rules 2–4 execute. Still undecided: whether group references (`payload.assignmentGroup`) should be expanded to individual members, whether an in-app inbox or delivery channel should consume `itsm.notification.sent`, and whether a standalone `itsm.notification:send` permission is needed (the action runs as `system:eca`, internal to the engine). Until decided, a notification names its recipient reference but fans out to nobody beyond the event stream. Detail: `MOLECULE_ITSM_ECA_DESIGN_NOTE.md` §§1.4, 5, 8.
  **2026-12-01 open-decisions resolution (decision 8 + notification
  events):** the notification event names (`notification.requested`,
  `notification.delivery.started`, `notification.delivery.completed`,
  `notification.delivery.failed`, `notification.delivery.retry_scheduled`)
  and the Kafka topic `molecule.itsm.notifications.v1` are APPROVED
  DIRECTION (not yet implemented). The fan-out/inbox question above
  remains OPEN. Notification events must not be authoritative, must
  avoid sensitive content, and must not roll back ITSM transactions.
  Detail: event catalogue §16.
- **OPEN-11 — Rule 3's "no scheduled window" condition source — RESOLVED by implementation (verification, 2026-12-01).** The `itsm.change.approved` payload DOES carry `scheduledStart` (null when unscheduled; `rust/src/itsm.rs` decide-approval emission), and the ECA `exists` operator treats JSON null as absent, so seed rule 3 fires exactly for unscheduled approvals. No fetch-at-fire-time and no payload extension needed. Detail: ECA note §§5 (rule 3), 8.
- **OPEN-12 — `itsm.sla.breached` vs `itsm.incident.sla_breached` — RESOLVED by implementation (verification, 2026-12-01).** The engine emits exactly one: `itsm.sla.breached` (`rust/src/itsm_step4.rs` SLA evaluation); no code path emits `itsm.incident.sla_breached` — the catalogue §3 name is a registered-but-never-emitted alias (it remains seeded in `event_schemas` but fires never; seed rule 2 triggers on `itsm.sla.breached`). Follow-up (not done here): mark the alias superseded in the registry / catalogue. Detail: ECA note §§5 (rule 2), 8.
- **OPEN-13 — Kafka client crate pick.** **RECOMMENDATION (not a
  decision):** `rdkafka =0.39.0` behind the `kafka` feature flag.
  Needs the user's explicit approval under the "no dependency
  without user approval" policy. Detail (verified crate facts,
  comparison, exact `Cargo.toml` addition, trait boundary):
  `MOLECULE_ITSM_KAFKA_EVALUATION.md`.
  **RESOLVED — APPROVED DIRECTION, CONDITIONAL (2026-12-01
  open-decisions resolution, decision 5):** `rdkafka 0.39.0` is
  approved conditionally on dependency, licensing, compatibility,
  security and build verification. The conditions are NOT yet
  verified; no crate has been added and no implementation is
  authorized by that record. Until the conditions are verified and
  recorded, the Kafka producer remains trait-only (`NoopProducer`)
  and honestly `not-configured`.
- **OPEN-14 — `rskafka` SCRAM status.** No SCRAM variant was found
  in the material read (docs.rs 0.5.0 `SaslConfig` shows PLAIN
  only). If a future evaluation revisits `rskafka`, check the 0.6.0
  source directly. Detail: Kafka Evaluation note §§3.2, 9.
- **OPEN-15 — `kafka-rust` revival.** If the new maintainer ships a
  current crates.io release with SCRAM and modern broker coverage,
  re-open the §6 recommendation. No such release existed 2026-12-01.
  Detail: Kafka Evaluation note §§3.3, 9.
- **OPEN-16 — `krafka` / `kafrust` re-evaluation trigger.** Both
  need tokio today. If the project ever adopts an async runtime for
  other reasons, re-evaluate the pure-Rust clients. Detail: Kafka
  Evaluation note §5.
- **OPEN-17 — Condition nesting bound.** Maximum AND/OR nesting
  depth for ECA conditions is left to Track A; deeper conditions are
  refused at save time, not truncated. Detail: ECA note §§4.1, 8.
- **OPEN-18 — Rule deletion permission.** Whether ECA rule
  soft-delete reuses `itsm.record:delete` or gates on
  `events:manage` (interim position: `events:manage`, §7.3).
  Detail: ECA note §§6.1, 8.
- **OPEN-19 — `itsm.knowledge.published` emission — RESOLVED (verification, 2026-12-01).** `itsm.knowledge.publish` DOES emit `itsm.knowledge.published` (`rust/src/itsm_step4.rs`, payload carries `authorId` + `linkedRecordIds` — exactly what seed rule 4's recipients resolve from). Detail: ECA note §§5 (rule 4), 8, 9.
- **OPEN-20 — `events:read` vs. record `:read` for payload
  inspection.** Recommendation: inspecting an outbox payload
  additionally requires the owning record's `:read` permission
  (permission-aware throughout, cf. §3.10 search). Until decided,
  Track A implements the stricter reading. Detail: §7.1 above.
- **OPEN-21 — Re-gating the Step 2 outbox methods.** Whether
  `itsm.outbox.status` / `.list` / `.dispatch` (Step 2 gates:
  `itsm.incident:read` / `itsm.incident:write`) move to
  `events:read` / `events:manage`, and what happens to existing
  callers. Until decided, both gatings coexist (§7.3 note).


### 7.7 Event permission boundaries (2026-12-01 resolution)

**Status: APPROVED DIRECTION (2026-12-01 open-decisions resolution,
decision 9) — `events:read` and `events:manage` are implemented in
Step 5; `events:replay` and `events:admin` are planned boundaries,
NOT implemented, and no implementation is authorized by that record.**

| Permission | Meaning | Status |
|---|---|---|
| `events:read` | Read the event stream (§7.1) | IMPLEMENTED (Step 5) |
| `events:manage` | Administer the event system (§7.1): DLQ retry/discard, consumer registration, ECA rule administration, Kafka configuration | IMPLEMENTED (Step 5) and CONFIRMED 2026-12-01 |
| `events:replay` | Controlled outbox replay (re-emit by aggregate/event-type/time-window) | PLANNED — separate permission **if implemented**; replay must NOT be implicitly granted by `events:manage` |
| `events:admin` | Event-system administration beyond `events:manage` | PLANNED — only **if justified by a distinct boundary**; no such boundary is established by the 2026-12-01 record |

Rules from the resolution:

- Event configuration management remains separate from replay and
  destructive actions. Holding `events:manage` does not by itself
  authorize a replay or a destructive act; those gate on their own
  permission when it exists, and are refused (not silently allowed)
  until it does.
- The `itsm.outbox.replay` method exists in Step 5 and gates on
  `events:manage` as implemented; the `events:replay` boundary above
  is the direction for separating it. No re-gating is authorized by
  the 2026-12-01 record — re-gating needs separate approval and its
  own verification (OPEN-21 covers the related re-gating question
  for the Step 2 outbox methods).
- `events:admin` must not be created speculatively: it exists only
  if a future step justifies a distinct administrative boundary
  that neither `events:manage` nor `events:replay` covers.
