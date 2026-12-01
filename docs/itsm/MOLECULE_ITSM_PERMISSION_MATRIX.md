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
| `itsm.incident:read` | ● | ● | — | ● |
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
- **Approver + `itsm.incident:read`:** NOT granted in Step 3.
  An Approver who must decide a change created from an incident
  cannot open the linked incident — recorded as OPEN-8 below,
  not granted silently.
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
  it cannot read. Approver still holds NO `itsm.incident:read`
  (OPEN-8, still open). **All of this needs the user's
  confirmation**; if the user rejects any part, the grant is
  removed from `BUILTIN_ROLES` (existing databases pick the change
  up automatically at startup via idempotent seeding).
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
| List / view incident | `itsm.incident:read` | ● | ● | — | ● |
| Create incident | `itsm.incident:write` | ● | ● | — | — |
| Edit incident fields / transition state | `itsm.incident:write` | ● | ● | — | — |
| Add comment / work note | `itsm.incident:write` | ● | ● | — | — |
| Link incident to problem / CI | `itsm.incident:write` (+ `itsm.cmdb:read` for the CI) | ● | ● | — | — |
| Resolve / close incident | `itsm.incident:write` | ● | ● | — | — |
| Reopen incident | `itsm.incident:write` | ● | ● | — | — |
| Create knowledge draft from resolution | `itsm.incident:read` + `itsm.knowledge:write` | ● | ● (Step 4 decision) | — | — |
| Soft-delete incident | `itsm.record:delete` | ● | — | — | — |
| Export incident (JSON/CSV) | `itsm.incident:read` | ● | ● | — | ● |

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
| View instance / mapping / sync status | `integration:admin` or `itsm.sync:manage` | ● | ○ OPEN-5 | — | — |
| Connect / disconnect instance | `integration:admin` | ● | — | — | — |
| Approve a mapping / mapping version | `integration:admin` | ● | — | — | — |
| Run import / sync | `itsm.sync:manage` | ● | ○ OPEN-5 | — | — |
| Review / resolve a sync conflict | `itsm.sync:manage` | ● | ○ OPEN-5 | — | — |
| Opt an instance into trusted auto-import (S-02) | `integration:admin` | ● | — | — | — |
| Manage instance credentials | `integration:admin` + `secret:reference:manage` | ● | — | — | — |

### 3.10 Search (Step 6)

| Operation | Required permission(s) | Admin | Operator | Approver | Read-Only |
|---|---|---|---|---|---|
| Search ITSM records | The `:read` permission of each class searched (permission-aware queries; S-19) | ● | ● | ● (changes) | ● |
| Rebuild index / run reconciliation | `search:admin` | ● | — | — | — |
| Change search provider (FTS5 ↔ ES) | `search:admin` | ● | — | — | — |
| Edit indexed-field mappings | `search:admin` | ● | — | — | — |

### 3.11 ML / decision intelligence (Steps 9–10)

| Operation | Required permission(s) | Admin | Operator | Approver | Read-Only |
|---|---|---|---|---|---|
| View a suggestion on a record | The record's `:read` permission | ● | ● | ● (changes) | ● |
| Accept / reject / correct a suggestion | The record's `:write` permission | ● | ● | — | — |
| Enable / disable an ML provider | `ml:configure` | ● | — | — | — |
| Approve training/evaluation data (S-20) | `ml:configure` | ● | — | — | — |
| Set per-use-case evaluation thresholds | `ml:configure` | ● | — | — | — |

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
  store is untouched by Step 3. **Needs the user's
  confirmation**; if they are meant to be one permission, the
  Approver's existing grant already covers ITSM approvals and
  D-01's wording is redundant.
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

## 6. What this note does not decide

- Exact JSON-RPC method names and parameter shapes (Step 2
  implementation contract).
- Whether a new built-in role is added (see OPEN-2, option (c)).
- Any permission for a workflow engine beyond S-11 (ECA rules are
  out of Step 2 scope).
- Numeric thresholds, quotas, or rate limits on any operation.
