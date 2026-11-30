# Molecule — ITSM CMDB Model

> **Status: ARCHITECTURE ONLY — NOT IMPLEMENTED.**
> Nothing in this document describes code that exists today. Labels
> **Verified / Assumption / Recommendation / Unresolved decision**
> are used as defined in `MOLECULE_ITSM_ARCHITECTURE.md` §0.
> This document covers master-spec §4.5: the Configuration
> Management Database. It is deliberately **not** a flat inventory
> table: it is a typed, related, reconciled model of configuration
> items (CIs) with inheritance, relationships, and topology.
> Canonical CI fields are defined here (§3); the common ITSM
> fields (field dictionary §1) apply to CIs as well. Custom
> fields on CIs follow
> `MOLECULE_ITSM_CUSTOM_FIELDS_AND_EXTENSIONS.md` (a CI class
> defines which custom fields its CIs carry).
>
> **Relationship to the rest of Molecule (Verified context):**
> Molecule already has device-adjacent records — the AAA client
> registry (`aaa.tacacs.listClients` / `aaa.radius.listClients`,
> with name/address/service/enabled) and server groups — but those
> are AAA client records, not CIs, and the CMDB does not replace
> them. A CI may *link to* an AAA client record (and vice versa);
> neither is the other's system of record. Vendor device adapters
> are explicitly out of scope for the current phase (**Verified**),
> so the CMDB is populated by operator entry, import, discovery
> data supplied by an approved source, and ITSM fulfilment (e.g.
> device onboarding) — never by a live device session the system
> does not have.

## 1. What the CMDB is (and is not)

| It is | It is not |
|---|---|
| The authoritative inventory of *what exists*, what it depends on, and what state it is in | A live monitoring system (no polling, no metrics — health/state here is *recorded* state, updated by events and operators, not a live probe) |
| Typed: every CI has a class, and the class defines its attributes, its allowed relationships, and its lifecycle | A flat table with a `type` string column and free-text attributes |
| Related: relationships are first-class, typed, directional records — the topology is derived from them | A list of devices with a "notes" field describing connections |
| Reconciled: multiple sources of truth about the same CI are detected, compared, and resolved by rule + human decision | A write-only dump where the last import wins silently |
| The anchor for ITSM records: incidents, problems, requests, and changes link to CIs, and CI history is the record of what happened to it | A replacement for ITSM records — an incident is not a CI attribute |

**Honesty rule:** a CI attribute the system does not know is
`null`/`unknown` — never an inferred value. A CI whose data came
from a single import is labelled with that provenance; a CI that
has been verified against a second source is labelled as such.
The CMDB reports its own confidence; it does not pretend to
certainty it does not have.

## 2. CI classes (typed, with inheritance)

### 2.1 Class hierarchy

Classes form an inheritance tree. A child class inherits the
parent's attributes, relationship rules, and lifecycle, and adds
its own. The tree below is the **recommended** phase-1 set —
**Unresolved decision:** the final class list is confirmed with
the user at implementation time, but the *mechanism* (inheritance,
per-class attribute sets, per-class relationship rules) is the
architectural commitment.

```
ConfigurationItem (abstract root — every CI)
├── Hardware
│   ├── NetworkDevice
│   │   ├── Switch
│   │   ├── Router
│   │   ├── Firewall
│   │   ├── WirelessController
│   │   └── AccessPoint
│   ├── Server
│   │   ├── PhysicalServer
│   │   └── VirtualMachine
│   └── Endpoint
│       ├── Workstation
│       └── Printer
├── Software
│   ├── OperatingSystem
│   ├── Application
│   └── NetworkService          (a logical service, e.g. "VPN service", "DNS service")
├── Network
│   ├── Link                    (a circuit / interconnect)
│   ├── Vlan
│   ├── Subnet
│   ├── IpAddress               (an allocated address — see §2.3)
│   └── VpnTunnel
├── Logical
│   ├── Service                 (a business/IT service, e.g. "Site B LAN")
│   ├── ServiceOffering         (a catalog-backed offering)
│   └── BusinessApplication
├── Location
│   ├── Site
│   ├── Building
│   ├── Room
│   └── Rack
├── Organisation
│   ├── Team
│   └── Vendor
└── Document / Policy (leaf classes for policies, certificates, contracts)
    ├── Certificate
    ├── AaaPolicy               (links to the AAA policy domain — a reference, not a duplicate)
    └── Contract
```

### 2.2 Class definition

A class definition is a managed record: `className`,
`parentClass` (nullable for the root), `displayName`,
`description`, `attributes` (the class's attribute schema —
attribute name, type from the custom-field type system, required,
validation, default), `allowedRelationships` (which relationship
types this class may participate in, and in which direction —
see §4), `lifecycleStates` (the states a CI of this class may be
in — see §5), `icon`/`colour` (display only), `version`,
`active`. Class definitions are versioned; CIs record the class
version they were validated against.

- **Inheritance rule:** a child class's attribute set is the
  union of its ancestors' attributes plus its own. An attribute
  redefined by a child must be *compatible* (same type, equal or
  tighter validation) — a child may not widen a parent's
  attribute, because that would invalidate the parent's
  guarantees.
- **Abstract classes** (`ConfigurationItem`, `Hardware`,
  `NetworkDevice`, `Network`, `Logical`, `Location`,
  `Organisation`) cannot be instantiated directly; they exist to
  carry shared attributes and rules.
- **Adding a class** is a managed, audited operation
  (permission `itsm.cmdb:manage` — **Recommendation**); it does
  not require a code change. Removing a class with live CIs is
  refused (deactivate it instead; existing CIs keep their class).

### 2.3 Special cases

- **`IpAddress` as a CI:** an allocated IP address is a CI (it
  has a lifecycle: allocated/reserved/released, an owner, an
  expiry, and a relationship to its subnet and its host). This
  is what makes IP-allocation requests (§4.4) verifiable: the
  allocation *is* the creation of the CI. Overlap detection
  (§6) is a CMDB query, not a human memory.
- **`Vlan` as a CI:** a VLAN id at a site is a CI, so a VLAN
  request that collides with an existing VLAN id is refused by
  a CMDB lookup, not discovered after the fact.
- **`NetworkService` vs `Service`:** `NetworkService` is a
  technical service running on infrastructure (DNS, VPN, AAA);
  `Service` is the business/IT service a user experiences
  ("Site B LAN"). A `Service` *uses* one or more
  `NetworkService`s (relationship §4). Keeping them distinct is
  what lets an incident on a DNS server be traced to the
  business service it degrades.

## 3. CI fields

Common fields (field dictionary §1) apply, with
`lifecycleState` drawn from the CI lifecycle (§5) and `number`
using prefix `CI-`. Additional fields:

| Field | Type | Required | Validation | Ownership | Provenance |
|---|---|---|---|---|---|
| `ciClass` | `string` | Yes | Must be a concrete (non-abstract), active class; immutable after creation (reclassification is a new CI + a superseded link — see §5.4, not an in-place class change) | operator / import | input |
| `ciClassVersion` | `integer` | Yes | The class-definition version the CI was validated against | engine | derived |
| `name` | `string` | Yes | 1–200 chars; unique within (`ciClass`, `site` scope) where the class defines a uniqueness scope — see §6.2; the *display* name | operator / import | input |
| `displayName` | `string` | No | 1–200 chars; defaults to `name` | operator | input |
| `description` | `text` | No | Max 16 KiB | operator | input |
| `attributes` | `object` | Yes | Keys must match the class's attribute schema (inherited + own) for `ciClassVersion`; values validated per the custom-field type system; unknown keys refused at creation but preserved per the unknown-field rule on sync/import | operator / import / adapter | input + derived |
| `status` | `enum(operational, degraded, down, maintenance, decommissioned, unknown)` | Yes | Default `unknown` — a CI whose state has never been confirmed is `unknown`, never `operational`. `operational` requires a confirmation event (operator, import, or ITSM verification) | operator / system | input + derived |
| `operationalState` | `enum(in-service, out-of-service, standby)` | Yes | Default `in-service` for most classes; `standby` for redundant members | operator | input |
| `criticality` | `enum(low, medium, high, critical)` | Yes | Default `medium`; drives incident impact defaults and change risk review | operator | input |
| `ownerId` / `ownerGroup` | `string \| null` | No | Owner user / group; required before a CI leaves `draft`-equivalent state — see §5 | operator | input |
| `locationId` | `uuid \| null` | No | Must reference an existing `Location`-class CI; a CI's location is a relationship (`located-in`) *and* a denormalised field for query convenience — the relationship is authoritative, the field is a cache, and the two are kept in sync by the engine | operator | input |
| `serialNumber` | `string \| null` | No | 1–100 chars; unique among CIs of the same class where the class declares it (see §6.2) | operator / import | input |
| `assetTag` | `string \| null` | No | 1–100 chars; unique across all CIs when set | operator / import | input |
| `discoverySource` | `string \| null` | No | Where this CI's data came from (`manual`, `import:<name>`, `adapter:<system>`, `onboarding`) — provenance, immutable per value, updated when a new source contributes | engine | derived |
| `lastVerifiedAt` | `instant \| null` | No | Last time any source confirmed this CI's attributes (reconciliation, verification, or operator confirmation); `null` = never verified | engine | derived |
| `confidence` | `enum(unverified, single-source, multi-source, verified)` | Yes | Derived from the number of independent sources that agree (§6.1); default `unverified` | engine | derived |
| `supersededById` | `uuid \| null` | No | Set when this CI is superseded (§5.4); the superseding CI id | operator | input |

**Class-specific attribute examples** (illustrative — the class
definitions carry the authoritative lists): `Switch` —
`managementIp` (`ip-address`), `model`, `osVersion`,
`portCount` (`integer`); `Firewall` — `managementIp`,
`policyVersion`, `haPeerId` (`ci-reference`); `Vlan` —
`vlanId` (`integer`, 1–4094), `siteId` (`ci-reference`),
`subnetIds` (`ci-reference[]`); `Subnet` — `cidr`
(`subnet`), `gateway` (`ip-address`), `dhcpScope`
(`boolean`); `Link` — `circuitId`, `bandwidthMbps`
(`integer`), `carrier` (`ci-reference` to `Vendor`),
`endpointAId` / `endpointBId` (`ci-reference`);
`Certificate` — `expiresAt` (`datetime`), `issuer`,
`subject`.

## 4. Relationships

Relationships are **first-class records**, not attributes.
A relationship has: `id`, `type`, `fromCiId`, `toCiId`,
`direction` (the type defines it), `createdBy`, `createdAt`,
`updatedBy`, `updatedAt`, `version`, `source`, and optional
`attributes` (typed, per relationship type — e.g. a
`connected-to` relationship may carry `interface`,
`speedMbps`).

### 4.1 Relationship types

| Type | Direction / meaning | Example | Cardinality guidance |
|---|---|---|---|
| `depends-on` | A depends on B (B's failure degrades A) | Service → NetworkService; Application → Server | Many-to-many; cycles refused (see §4.3) |
| `connected-to` | A is physically/logically connected to B | Switch ↔ Switch; Switch ↔ Router | Symmetric (stored once, read both ways); interface attributes on the relationship |
| `hosted-on` | A runs on B | VirtualMachine → PhysicalServer; Application → Server | Many-to-one (an A has one host; a host has many guests) |
| `runs` | A runs B (the inverse view of `hosted-on`, for services) | Server → Application; NetworkDevice → OperatingSystem | Many-to-many |
| `located-in` | A is physically in B | Switch → Rack; Rack → Room; Room → Building; Building → Site | Many-to-one up the location chain; cycles refused |
| `member-of` | A is a member of B (grouping) | AccessPoint → WirelessController (managed set); Switch → Site (membership) | Many-to-many |
| `managed-by` | A is managed by B | Switch → Network management system / team | Many-to-one |
| `provides` | A provides B (service provision) | NetworkService → Service; Server → NetworkService | Many-to-many |
| `uses` | A uses B (consumption, weaker than `depends-on`) | BusinessApplication → DNS service | Many-to-many |
| `redundant-with` | A is redundant with B (failover pair/group) | Firewall ↔ Firewall (HA pair); Link ↔ Link | Symmetric; members of a redundancy group share a group id where useful |

### 4.2 Rules

- **Typed endpoints:** a relationship type declares which CI
  classes may be its `from` and `to` ends (e.g. `hosted-on`
  requires `to` to be a host-capable class). The engine refuses
  a relationship whose endpoints violate the declaration.
- **Symmetric types** (`connected-to`, `redundant-with`) are
  stored once and readable from either end; the API never
  requires the caller to know which end was stored first.
- **No dangling relationships:** deleting (soft-deleting) a CI
  does not delete its relationships; they are marked with the
  CI's deleted state and excluded from topology queries, and
  the deletion is refused while a `depends-on` relationship
  with dependents exists unless the operator confirms the
  impact (the confirmation names the dependents — the operator
  decides with the facts in front of them).
- **Relationships are versioned and audited** like any record:
  who created/changed them, when, and why.
- **Inverse views:** `depends-on` is the primitive; "what
  depends on X" (impact analysis) is a query over the inverse
  direction, not a second stored relationship.

### 4.3 Graph integrity

- `depends-on`, `hosted-on`, and `located-in` must be **acyclic**:
  the engine refuses a relationship that would create a cycle
  (checked at write time; the check is bounded — a cycle check
  that cannot complete within a bounded traversal fails the
  write rather than hanging).
- **Recommendation:** the engine maintains the relationship
  graph in SQLite (adjacency rows) and answers topology/impact
  queries by bounded traversal (BFS with a depth cap, default
  10 — **Unresolved decision**). No graph database is introduced
  in phase 1; if traversal performance becomes a problem at
  scale, the remedy is indexing/caching, not a new database
  without separate approval.

### 4.4 Topology

Topology is a **derived view**, not stored data: given a CI (or
a set), the engine traverses relationships (respecting type and
depth) and returns the subgraph — nodes (CIs with class, status,
criticality) and edges (relationships with type). The renderer
draws it; the engine owns the traversal and the permission
filtering (a user sees only CIs they have `cmdb:read` for, and
relationships between visible CIs). Topology answers the two
questions operators actually ask: "what does this depend on?"
(upstream, `depends-on`/`hosted-on`/`connected-to`) and "what
breaks if this fails?" (downstream, the inverse — blast radius).
Blast-radius computation is a query with a stated depth and a
stated rule (transitive `depends-on` only, or all types —
the caller states it, the result states what was traversed),
never an unlabeled number.

## 5. CI lifecycle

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
| `maintenance → active` | Requires a confirmation that the CI is back (status re-confirmed, not assumed). |
| `active → decommissioned` | Requires a reason; decommissioning is refused while open incidents/problems/changes reference the CI unless the operator confirms the impact (dependents named). A decommissioned CI is retained (history), not deleted. |
| `active → superseded` | Requires `supersededById` (the replacement CI, which must itself be `active` or `proposed`). The old CI's relationships are offered for migration to the new CI (operator-confirmed, audited) — never auto-rewired silently. |
| `proposed → cancelled` | Terminal; requires a reason. |

**Status vs lifecycle:** `lifecycleState` (above) is the
administrative state; `status` (§3: operational/degraded/down/
maintenance/decommissioned/unknown) is the *observed* condition.
They are separate fields: a CI can be lifecycle-`active` and
status-`down` (that is precisely what an incident means), and a
CI in lifecycle-`maintenance` has status `maintenance`. The
engine keeps them consistent where the mapping is definitional
(decommissioned lifecycle ⇒ decommissioned status) and leaves
the rest to events and operators.

## 6. Reconciliation and duplicate detection

### 6.1 Reconciliation

Reconciliation is the process of comparing what different
sources say about the same CI and resolving the differences.
Sources: manual entry, file import, adapter sync, ITSM
fulfilment (onboarding), and (later) discovery feeds.

- **Matching:** a candidate record matches an existing CI by
  identity rules, in order: (1) same `id`/`externalId` for the
  source; (2) same serial number + class; (3) same asset tag;
  (4) same management IP + class; (5) same name + site + class.
  The rule that matched is recorded (provenance).
- **Comparison:** for a matched pair, each attribute is
  compared. Agreements raise `confidence` (`single-source` →
  `multi-source` → `verified` when two independent sources
  agree on the class-required attributes — **Recommendation:**
  `verified` requires agreement of two sources *and* a
  human/operator confirmation or a verification event, not
  agreement alone).
- **Conflicts:** an attribute on which sources disagree is a
  **reconciliation conflict** — a record (`id`, `ciId`,
  `attribute`, `valuesBySource[]`, `state: open / resolved`,
  `resolution: { chosenValue, chosenSource, resolvedBy,
  reason, resolvedAt }`). Conflicts are resolved by a human
  decision (which source wins, per attribute) or by a
  precedence rule declared in advance (e.g. "manual entry beats
  import for `ownerId`; import beats manual for `osVersion`").
  **No silent last-write-wins.** An import never overwrites a
  manually confirmed value without either a declared precedence
  rule or a conflict record.
- **Reconciliation runs** are asynchronous jobs (§5.7 of the
  architecture doc): an import or sync triggers a run, the run
  produces a report (matched/created/conflicted counts), and
  the report is audited. A run never auto-deletes CIs.

### 6.2 Duplicate detection

Duplicates are detected, not assumed away:

- **Hard duplicates** (same serial + class, same asset tag, or
  same management IP + class where the class declares the
  attribute unique) are refused at creation with `CONFLICT`
  naming the existing CI — unless the operator explicitly
  creates the CI as a duplicate-of record with a reason
  (e.g. a legitimately re-used serial after RMA — the reason is
  audited).
- **Soft duplicates** (same name + site + class, or fuzzy
  name/IP matches) produce a **duplicate candidate** record
  for human review (merge / keep-both-with-reason / not-a-
  duplicate). Merging two CIs moves the loser's relationships
  and ITSM links to the winner, marks the loser `superseded`,
  and audits the merge — the loser's history is preserved via
  the supersession link, never destroyed.
- **Unresolved decision:** the fuzzy-matching threshold and
  algorithm (exact-match rules are phase 1; fuzzy matching is
  phase 1 only if a bounded, explainable rule is agreed —
  **Recommendation:** exact rules first, fuzzy as a later,
  separately approved addition, because an unexplained fuzzy
  merge is worse than a missed duplicate).

### 6.3 What reconciliation never does

- Never deletes a CI because a source stopped reporting it.
  A CI absent from a source is flagged `stale` (with
  `lastSeenAt` per source) and reported; deletion/
  decommissioning is a human decision.
- Never changes a CI's class, lifecycle, or status on the
  strength of one import alone.
- Never treats the absence of data as data (a source that does
  not report `osVersion` does not clear the stored value).

## 7. CMDB and ITSM — how they connect

- Incidents link to the affected CI(s); the incident's impact
  defaults from the CI's `criticality` (operator-overridable,
  with the override recorded).
- Problems link to CIs; the known-error workaround names the
  affected CI classes.
- Requests link to CIs (the switch for a port activation, the
  subnet for an IP allocation); fulfilment creates/updates CIs
  (onboarding creates the CI; IP allocation creates the
  `IpAddress` CI; VLAN provisioning creates the `Vlan` CI).
- Changes link to CIs; the change calendar's conflict detection
  uses CI overlap (§7 of the change document); the blast-radius
  query (§4.4) is the change's impact analysis.
- Knowledge articles link to CIs (`appliesTo`, `relatedCiIds`).
- The CMDB is the **inventory of record**; the AAA client
  registry is the **AAA client record**. Where both hold a
  device, they link (CI `attributes` may carry
  `aaaClientId` as a reference — a link, not a copy of the
  AAA record).

## 8. Scale, performance, and integrity notes

- **Recommendation:** index the relationship table on both
  `(fromCiId, type)` and `(toCiId, type)`; index CIs on
  `(ciClass, name)` and on unique attributes (serial, asset
  tag, management IP where declared unique). These are
  implementation details, stated here so the schema phase does
  not have to rediscover them.
- Topology/impact traversals are bounded (depth cap, §4.3) and
  run as read operations; a traversal that exceeds its bound
  returns a partial result labelled as partial (with the depth
  reached), never a silently truncated "complete" graph.
- CI history: every attribute change is an audit event; the
  current row is the current truth and the audit chain is the
  history. There is no separate history table in phase 1
  (**Unresolved decision** — a dedicated CI history/version
  table is a later optimisation, not a phase-1 requirement).

## 9. Unresolved decisions (consolidated for this document)

1. Final CI class list (§2.1).
2. `verified` confidence — agreement alone vs agreement +
   confirmation (§6.1).
3. Topology traversal depth cap — 10 proposed (§4.3).
4. Fuzzy duplicate matching in phase 1 — proposed: no (§6.2).
5. Dedicated CI history/version table — deferred (§8).
6. Permission for class-definition management
   (`itsm.cmdb:manage` proposed, §2.2).
7. Whether CI reclassification is ever allowed in place —
   proposed: no, supersession only (§3, `ciClass`).

## 10. Traceability

| Master-spec area | Section above |
|---|---|
| §4.5 typed CI classes | §2 |
| §4.5 relationships (depends-on, connected-to, hosted-on, runs, located-in, member-of, managed-by, provides, uses, redundant-with) | §4 |
| §4.5 inheritance | §2.2 |
| §4.5 reconciliation | §6.1 |
| §4.5 duplicate detection | §6.2 |
| §4.5 topology (not a flat inventory) | §4.4 |
| §4.5 CI lifecycle | §5 |
| §4.5 CI fields | §3 |
