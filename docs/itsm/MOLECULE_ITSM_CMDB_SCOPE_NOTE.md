# Molecule ITSM — CMDB Scope Note (Step 1 Design Note)

**Status: NOT IMPLEMENTED — design note only. No CI class, CI, or
relationship in this document exists in the database. CMDB is a
Step 4 module; this note scopes it, it does not build it.**

- **Date:** 2026-12-01
- **Step:** Step 1 (design note commissioned as a Step 2 deliverable
  by the user decision record of 2026-12-01)
- **Decides:** D-04 (CMDB scope & relationship visualisation) —
  RESOLVED 2026-12-01
- **Governing sources:** `MOLECULE_ITSM_OPEN_DECISIONS.md` (D-04,
  S-01, S-05), `MOLECULE_ITSM_CMDB_MODEL.md` §§1–9,
  `MOLECULE_ITSM_NATIVE_DOMAIN_MODEL.md` §8,
  `MOLECULE_ITSM_FIELD_DICTIONARY.md` §§1, 10,
  `MOLECULE_ITSM_ARCHITECTURE.md` §§6–7,
  `MOLECULE_ITSM_IMPLEMENTATION_ROADMAP.md` (Step 4),
  `MOLECULE_ITSM_PERMISSION_MATRIX.md` (companion note)
- **Legend:** **VERIFIED** = checked against the repo or a governing
  doc. **DECIDED** = user decision record 2026-12-01. **PROPOSED** =
  this note's recommendation, not a decision. **OPEN** = unresolved;
  do not implement until decided.

## 0. The decision (binding)

**DECIDED** (D-04): bounded CI set confirmed — device, server,
service, network, application. List-first browser; relationship
graph deferred until list UX is proven. Minimal starting
relationship set: depends-on, hosted-on, connected-to, member-of.

## 1. What the CMDB is (and is not)

**VERIFIED** (CMDB Model §1; Domain Model §8): the CMDB is the
inventory of what exists; ITSM records are the history of what
happened to it. Neither replaces the other. Incidents, problems,
requests, and changes link to CIs; resolving a problem does not
change a CI, and changing a CI does not close an incident.

The CMDB is **not** a discovery tool in phase 1 (no network
scanning, no agent), **not** a federated CMDB (no federation —
see §7), and **not** a graph database (see §6). CIs are created
by operators, by import, or by adapters — never by silent
auto-discovery.

## 2. Bounded CI set

### 2.1 The five classes (decided)

| D-04 class | Meaning | Maps to in the CMDB Model class tree (§2.1) |
|---|---|---|
| `device` | A physical or logical network device | `NetworkDevice` and its children: Switch, Router, Firewall, WirelessController, AccessPoint |
| `server` | A physical or virtual compute host | `Server` and its children: PhysicalServer, VirtualMachine |
| `service` | A logical service, business or IT | `NetworkService` (e.g. "VPN service", "DNS service"), `Service` (e.g. "Site B LAN"), `ServiceOffering` |
| `network` | A network construct | `Network` and its children: Link, Vlan, Subnet, IpAddress, VpnTunnel |
| `application` | A software application | `Application`, `BusinessApplication` |

### 2.2 The mapping problem (flagged, not resolved)

The CMDB Model doc §2.1 defines a much larger class tree than
D-04's five labels. The tree also contains: `Endpoint`
(Workstation, Printer), `OperatingSystem`, `Location` (Site,
Building, Room, Rack), `Organisation` (Team, Vendor), and
`Document / Policy` (Certificate, AaaPolicy, Contract). D-04
names none of these, and the two sources do not state how the
five labels relate to the tree.

**PROPOSED** reconciliation (needs a decision, OPEN-1):

- The five D-04 classes are the **phase-1 concrete classes**:
  only CIs of these five classes (and their children in the tree
  above) may be created in phase 1.
- The remaining tree branches (`Endpoint`, `OperatingSystem`,
  `Location`, `Organisation`, `Document / Policy`) are
  **deferred, not deleted**: the class-inheritance mechanism
  (CMDB Model §2.2) is built so they can be added later as
  managed, audited operations without a code change, but no CI
  of those classes exists in phase 1.
- Two consequences that need explicit confirmation:
  - **Location:** CIs carry a `locationId` field and a
    `located-in` relationship in the CMDB Model (§3, §4.1), but
    if `Location` classes are deferred, there is no Location CI
    to point at. **PROPOSED:** in phase 1, location is a plain
    text attribute (`site` as a string) on the CI, not a CI
    reference; `located-in` is deferred with the Location
    classes.
  - **Vendor / Certificate / Contract:** a `Link` CI's `carrier`
    attribute is a `ci-reference` to a `Vendor` in the CMDB
    Model's examples (§3). **PROPOSED:** in phase 1, `carrier`
    is a plain text attribute; the `ci-reference` form arrives
    with the `Organisation` classes.

If the user instead intends the five labels as *groupings* over
the full tree (i.e. Endpoint counts as "device", Location counts
as "network"), the scope is larger than this note assumes — that
reading must be stated explicitly, because it changes the Step 4
work by the deferred branches.

### 2.3 Class definitions

**VERIFIED** (CMDB Model §2.2): a class definition is a managed
record — `className`, `parentClass` (nullable for the root),
`displayName`, `description`, `attributes` (attribute name, type
from the custom-field type system, required, validation,
default), `allowedRelationships` (which relationship types this
class may participate in, and in which direction), `lifecycleStates`,
`icon`/`colour` (display only), `version`, `active`. Class
definitions are versioned; CIs record the class version they
were validated against (`ciClassVersion`).

- **Inheritance rule:** a child class's attribute set is the
  union of its ancestors' attributes plus its own. An attribute
  redefined by a child must be *compatible* (same type, equal or
  tighter validation) — a child may not widen a parent's
  attribute.
- **Abstract classes** (`ConfigurationItem`, `Hardware`,
  `NetworkDevice`, `Network`, `Logical`, `Location`,
  `Organisation`) cannot be instantiated directly; they carry
  shared attributes and rules.
- **Adding a class** is a managed, audited operation (permission
  `itsm.cmdb:manage` — CMDB Model §2.2 recommendation; see
  Permission Matrix OPEN-1 on `:write` vs `:manage`). It does not
  require a code change.
- **Removing a class with live CIs is refused** (deactivate it
  instead; existing CIs keep their class).

## 3. Core attributes per CI class

**VERIFIED** (CMDB Model §3): common fields (Field Dictionary
§1) apply, with `lifecycleState` drawn from the CI lifecycle
(§4) and `number` using prefix `CI-`. Additional fields:

| Field | Type | Required | Notes |
|---|---|---|---|
| `ciClass` | `string` | Yes | Must be a concrete (non-abstract), active class; immutable after creation (reclassification is a new CI + a superseded link, §4 — not an in-place class change) |
| `ciClassVersion` | `integer` | Yes | Engine-derived; the class-definition version the CI was validated against |
| `name` | `string` | Yes | 1–200 chars; unique within (`ciClass`, `site` scope) where the class defines a uniqueness scope; the display name |
| `displayName` | `string` | No | 1–200 chars; defaults to `name` |
| `description` | `text` | No | Max 16 KiB |
| `attributes` | `object` | Yes | Keys must match the class's attribute schema (inherited + own) for `ciClassVersion`; values validated per the custom-field type system; unknown keys refused at creation but preserved per the unknown-field rule on sync/import |
| `status` | `enum(operational, degraded, down, maintenance, decommissioned, unknown)` | Yes | Default `unknown` — a CI whose state has never been confirmed is `unknown`, never `operational`. `operational` requires a confirmation event (operator, import, or ITSM verification) |
| `operationalState` | `enum(in-service, out-of-service, standby)` | Yes | Default `in-service`; `standby` for redundant members |
| `criticality` | `enum(low, medium, high, critical)` | Yes | Default `medium`; drives incident impact defaults and change risk review |
| `ownerId` / `ownerGroup` | `string \| null` | No | Owner user/group; required before a CI leaves `proposed` (see §4) |
| `locationId` | `uuid \| null` | No | See §2.2: deferred in phase 1 (plain-text site attribute instead); the relationship is authoritative and the field is a cache when Location classes exist |
| `serialNumber` | `string \| null` | No | 1–100 chars; unique among CIs of the same class where the class declares it |
| `assetTag` | `string \| null` | No | 1–100 chars; unique across all CIs when set |
| `discoverySource` | `string \| null` | No | Where this CI's data came from (`manual`, `import:<name>`, `adapter:<system>`, `onboarding`) — provenance, immutable per value |
| `lastVerifiedAt` | `instant \| null` | No | Last time any source confirmed this CI's attributes; `null` = never verified |
| `confidence` | `enum(unverified, single-source, multi-source, verified)` | Yes | Derived from the number of independent sources that agree; default `unverified` |
| `supersededById` | `uuid \| null` | No | Set when this CI is superseded (§4); the superseding CI id |

Class-specific attribute examples (**VERIFIED**, CMDB Model §3 —
illustrative; the class definitions carry the authoritative
lists):

- **device — Switch:** `managementIp` (`ip-address`), `model`,
  `osVersion`, `portCount` (`integer`).
- **device — Firewall:** `managementIp`, `policyVersion`,
  `haPeerId` (`ci-reference`).
- **network — Vlan:** `vlanId` (`integer`, 1–4094), `siteId`
  (`ci-reference`), `subnetIds` (`ci-reference[]`).
- **network — Subnet:** `cidr` (`subnet`), `gateway`
  (`ip-address`), `dhcpScope` (`boolean`).
- **network — Link:** `circuitId`, `bandwidthMbps` (`integer`),
  `carrier` (text in phase 1 — see §2.2), `endpointAId` /
  `endpointBId` (`ci-reference`).

**OPEN-2:** the class-specific attributes above use deferred
custom-field types (`ip-address`, `subnet`, `ci-reference` — see
the Data Model Note §2.1). Either the phase-1 CI attributes use
plain `text` for addresses (with validation deferred), or the
network custom-field types are pulled into Step 4 with the CMDB.
Recommendation: pull `ip-address`, `subnet`, and `ci-reference`
into Step 4 as CMDB-enabling types — they are the reason the
network types exist — but that is a decision, not a fact.

## 4. CI lifecycle states

**VERIFIED** (CMDB Model §5):

```
Proposed ──► Active ──► Maintenance ──► Active ──► Decommissioned
 │              │              │                        ▲
 │              │              └──── (retired from     │
 │              │                    maintenance)      │
 │              └────► Superseded (by a new CI) ───────┘
 │                         (terminal for the old CI)
 └────► Cancelled (proposed CI never built; terminal)
```

| Transition | Rule |
|---|---|
| `proposed → active` | Requires owner (user or group), class-required attributes complete, and (where the class declares it) a unique identity (serial/asset tag) recorded. This is the "we really have this" gate. |
| `active → maintenance` | Requires a reason and, where the maintenance is planned, a linked change or maintenance window. While in `maintenance`, the CI is excluded from "operational" counts and its dependents' impact analysis notes it. |
| `maintenance → active` | Requires confirmation that the CI is back (status re-confirmed, not assumed). |
| `active → decommissioned` | Requires a reason; refused while open incidents/problems/changes reference the CI unless the operator confirms the impact (dependents named). A decommissioned CI is retained (history), not deleted. |
| `active → superseded` | Requires `supersededById` (the replacement CI, which must itself be `active` or `proposed`). The old CI's relationships are offered for migration to the new CI (operator-confirmed, audited) — never auto-rewired silently. |
| `proposed → cancelled` | Terminal; requires a reason. |

**Status vs lifecycle — VERIFIED** (CMDB Model §5): `lifecycleState`
is the administrative state; `status` (§3) is the *observed*
condition. They are separate fields: a CI can be lifecycle-`active`
and status-`down` (that is precisely what an incident means), and
a CI in lifecycle-`maintenance` has status `maintenance`. The
engine keeps them consistent where the mapping is definitional
(decommissioned lifecycle ⇒ decommissioned status) and leaves the
rest to events and operators.

## 5. Relationships — starting set (decided)

**VERIFIED** (CMDB Model §4): relationships are **first-class
records**, not attributes. A relationship has: `id`, `type`,
`fromCiId`, `toCiId`, `direction` (the type defines it),
`createdBy`, `createdAt`, `updatedBy`, `updatedAt`, `version`,
`source`, and optional `attributes` (typed, per relationship type
— e.g. a `connected-to` relationship may carry `interface`,
`speedMbps`). Relationships are versioned and audited like any
record.

### 5.1 The four starting types (DECIDED)

| Type | Direction / meaning | Example | Cardinality |
|---|---|---|---|
| `depends-on` | A depends on B (B's failure degrades A) | Service → NetworkService; Application → Server | Many-to-many; cycles refused (§5.2) |
| `hosted-on` | A runs on B | VirtualMachine → PhysicalServer; Application → Server | Many-to-one (an A has one host; a host has many guests) |
| `connected-to` | A is physically/logically connected to B | Switch ↔ Switch; Switch ↔ Router | **Symmetric** (stored once, read both ways); interface attributes on the relationship |
| `member-of` | A is a member of B (grouping) | AccessPoint → WirelessController (managed set); Switch → Site (membership) | Many-to-many |

Semantics and directionality:

- **`depends-on`** is the primitive for impact analysis. "What
  depends on X" is a query over the inverse direction, not a
  second stored relationship. Transitive `depends-on` is the
  blast-radius rule (see §6).
- **`hosted-on`** is directional and many-to-one: a guest has
  exactly one host. The inverse view is `runs` (Server →
  Application) — `runs` is a *view*, not a fifth stored type,
  and must not be created as a separate relationship.
- **`connected-to`** is symmetric: stored once, readable from
  either end; the API never requires the caller to know which end
  was stored first. It may carry interface attributes
  (`interface`, `speedMbps`).
- **`member-of`** is grouping, not dependency: membership does
  not imply that B's failure degrades A (that is `depends-on`).
  A CI may be a member of many groups.

### 5.2 Relationship rules (VERIFIED, CMDB Model §4.2–§4.3)

- **Typed endpoints:** a relationship type declares which CI
  classes may be its `from` and `to` ends (e.g. `hosted-on`
  requires `to` to be a host-capable class). The engine refuses a
  relationship whose endpoints violate the declaration.
- **Symmetric types** (`connected-to`) are stored once and
  readable from either end.
- **No dangling relationships:** deleting (soft-deleting) a CI
  does not delete its relationships; they are marked with the
  CI's deleted state and excluded from topology queries, and the
  deletion is refused while a `depends-on` relationship with
  dependents exists unless the operator confirms the impact (the
  confirmation names the dependents).
- **Acyclicity:** `depends-on`, `hosted-on`, and `located-in`
  must be acyclic: the engine refuses a relationship that would
  create a cycle, checked at write time. The check is bounded —
  a cycle check that cannot complete within a bounded traversal
  fails the write rather than hanging.
- **Decommission guard:** decommissioning a CI is refused while
  open incidents/problems/changes reference it unless the
  operator confirms the impact (dependents named) — see §4.

### 5.3 Deferred relationship types (not in phase 1)

From CMDB Model §4.1, these exist in the model but are **not**
in the D-04 starting set and are deferred until a use case
requires them: `runs` (inverse view of `hosted-on` — never a
stored type), `located-in` (deferred with the Location classes,
§2.2), `managed-by`, `provides`, `uses` (consumption, weaker
than `depends-on`), `redundant-with` (failover pairs; symmetric).
Deferral means: the type names are reserved, no relationship of
those types may be created in phase 1, and adding one later is a
managed, audited configuration change, not a code change.

## 6. List-first browser; graph deferred

**DECIDED** (D-04): list-first browser; relationship graph
deferred until list UX is proven.

What "list-first" means concretely (**PROPOSED**):

- The CMDB browser is a filterable, sortable list of CIs (by
  class, status, lifecycle, criticality, owner, site), with a CI
  detail view showing its attributes, its relationships (as
  lists: "depends on", "depended on by", "hosted on", "hosts",
  "connected to", "member of"), and its linked ITSM records.
- List UX is "proven" when: the list is keyboard-navigable, the
  filters cover the common operator questions, and the detail
  view answers "what does this depend on?" and "what breaks if
  this fails?" as text — the two questions topology answers
  (CMDB Model §4.4). The proof is a Step 4 acceptance check,
  not a feeling; **OPEN-3:** who signs off that list UX is
  proven (user, or a Step 4 exit criterion the user approves).

What is deferred, and why:

- **Visual relationship graph (nodes/edges drawing):** deferred
  because it is expensive, hard to make accessible (keyboard and
  screen-reader), and the list + detail views answer the same
  questions. The graph is a *rendering* of data the engine
  already has; deferring it defers no data.
- **What is NOT deferred:** the engine-side traversal that a
  graph would need. **VERIFIED** (CMDB Model §4.4): topology is
  a *derived view*, not stored data — given a CI (or a set), the
  engine traverses relationships (respecting type and depth) and
  returns the subgraph. The engine owns the traversal and the
  permission filtering (a user sees only CIs they have
  `cmdb:read` for, and relationships between visible CIs). The
  traversal is built in Step 4 (bounded BFS, depth cap default
  10 — **OPEN-4**: the depth cap is an unresolved decision in
  CMDB Model §4.3); only the visual drawing is deferred.
- Blast-radius computation is a query with a stated depth and a
  stated rule (transitive `depends-on` only, or all types — the
  caller states it, the result states what was traversed), never
  an unlabeled number.

## 7. Federation and scale — deferred

- **Federation: deferred, with the reason.** There is no
  federated CMDB in phase 1: one Molecule instance, one SQLite
  file (D-19: single instance, single workspace), one CMDB.
  Reconciliation with external CMDBs (S-01/S-06: Helix CMDB 23.3
  read) happens through the adapter/sync path as *import* into
  the local CMDB, not as federation — imported CIs are
  external-owned read-only mirrors (S-01) until ownership is
  declared. Federation (querying multiple CMDBs as one) would
  need a tenancy/isolation design (D-19: out of scope) and a
  second source of truth, both of which contradict the
  local-first, single-file architecture. If federation is ever
  wanted, it is a new architecture decision, not a Step 4
  extension.
- **No graph database in phase 1** (**VERIFIED**, CMDB Model
  §4.3): the engine maintains the relationship graph in SQLite
  (adjacency rows). If traversal performance becomes a problem
  at scale, the remedy is indexing/caching, not a new database
  without separate approval.
- **Reconciliation and duplicate detection** (CMDB Model §6)
  are Step 4 scope but are not expanded here: reconciliation
  never silently overwrites a local value, and duplicate
  detection is a proposal to the operator, never an automatic
  merge. **OPEN-5:** the exact duplicate-detection rules (which
  fields constitute identity per class) are a Step 4
  implementation detail; the class definitions carry the
  uniqueness scopes (§3).

## 8. CMDB and ITSM — how they connect

**VERIFIED** (CMDB Model §7; Domain Model §8):

- Incidents, problems, requests, and changes link to CIs
  (CI links are a normal field on ITSM records).
- A CI's `criticality` drives incident impact defaults and
  change risk review.
- Decommissioning a CI is guarded by open ITSM references (§4).
- A CI in `maintenance` lifecycle is excluded from "operational"
  counts and its dependents' impact analysis notes it.
- Nothing auto-closes, auto-resolves, or auto-reopens an ITSM
  record because a CI changed state — the two lifecycles are
  independent.

## 9. Open questions

- **OPEN-1 — Five labels vs the full class tree.** Are the five
  D-04 classes the only creatable classes in phase 1 (this
  note's proposal), or groupings over the full tree? Blocks Step
  4 class seeding.
- **OPEN-2 — Network custom-field types in Step 4.** CI
  attributes need `ip-address`, `subnet`, and `ci-reference`
  (or plain `text` with deferred validation). Needs a decision;
  see Data Model Note OPEN-1.
- **OPEN-3 — Who signs off "list UX is proven"?** The trigger
  for un-deferring the graph needs an owner and a criterion.
- **OPEN-4 — Traversal depth cap.** CMDB Model §4.3 proposes a
  default BFS depth cap of 10, marked unresolved. Confirm or set
  another number; the cap must exist (an unbounded traversal is
  a denial-of-service shape).
- **OPEN-5 — Duplicate-detection identity rules.** Which fields
  constitute identity per class (serial, asset tag, name+site)?
  The class definitions carry the answer; the rules need to be
  written at Step 4.
- **OPEN-6 — `member-of` target in phase 1.** The CMDB Model's
  example has Switch → Site (membership), but Site is a Location
  class deferred under §2.2. In phase 1, `member-of` targets are
  WirelessController (for AccessPoints) and groups that exist as
  CIs — Site membership arrives with the Location classes.
  Confirm, or keep Site as a phase-1 exception.

## 10. What this note does not decide

- Exact table/column names (implementation phase; Architecture §6
  gives the recommended `itsm_cmdb_ci` / `itsm_cmdb_rel` prefix).
- JSON-RPC method names and shapes for CMDB operations.
- The visual graph design (deferred — see §6).
- Reconciliation algorithms beyond the stated never-silently-
  overwrite rule (Step 4).
