# Molecule ITSM — Device Model (OPEN-A3)

**Status: DESIGN ONLY — NOT IMPLEMENTED. 2026-12-02.**
This document closes OPEN-A3 (pulled into Step 15): how devices,
management endpoints, credential references, platform/version
facts and per-platform capabilities are stored.

**How to read the exists-vs-new claims.** Every statement below
about what exists today was checked against the actual tree at
commit `39e8a00` and RE-BASELINED 2026-12-02 to commit
`deaec11` (Kafka expansion, migration v17) — re-checked at
`deaec11`: no device, endpoint, or Relay tables exist; no
`platform` / `management_ip` / `credential_ref` column exists
on `itsm_cmdb_cis`; the CMDB tables cited are unchanged by
the expansion. `rust/src/migrations.rs` (the schema) and
`rust/src/itsm_step4.rs` (the CMDB code). Anything labelled
**PROPOSED (migration v18)** does not exist and is not asserted
as existing. If a later reader finds a claim here that does not
match the code, the code wins and this document is wrong.

## 1. What exists today (VERIFIED)

### 1.1 CMDB CIs — `itsm_cmdb_cis`

The CMDB table exists (migration v2/v4 era, in
`rust/src/migrations.rs`):

```
itsm_cmdb_cis (
    id TEXT PRIMARY KEY,
    number TEXT NOT NULL UNIQUE,          -- "CI-…" number
    version INTEGER NOT NULL DEFAULT 1,
    ci_class TEXT NOT NULL,
    ci_class_version INTEGER NOT NULL DEFAULT 1,
    name TEXT NOT NULL,
    display_name TEXT,
    description TEXT NOT NULL DEFAULT '',
    attributes_json TEXT NOT NULL DEFAULT '{}',
    status TEXT NOT NULL DEFAULT 'unknown',
    operational_state TEXT NOT NULL DEFAULT 'in-service',
    criticality TEXT NOT NULL DEFAULT 'medium',
    owner_id TEXT,
    owner_group TEXT,
    site TEXT,
    serial_number TEXT,
    asset_tag TEXT,
    discovery_source TEXT,
    last_verified_at TEXT,
    confidence TEXT NOT NULL DEFAULT 'unverified',
    lifecycle_state TEXT NOT NULL DEFAULT 'proposed',
    superseded_by_id TEXT,
    source TEXT NOT NULL DEFAULT 'api',
    external_id TEXT,
    origin_system TEXT NOT NULL DEFAULT 'molecule',
    origin_instance TEXT NOT NULL DEFAULT '',
    ownership TEXT NOT NULL DEFAULT 'molecule',
    created_by, created_at, updated_by, updated_at,
    deleted_at, deleted_by
)
-- indexes: (ci_class, name), (ci_class, serial_number),
-- (asset_tag), (lifecycle_state, status)
```

What this gives the device model: identity (`id`, `number`),
class, name, lifecycle, status, criticality, owner, site,
serial/asset tag, discovery source, confidence. What it does
NOT give: no management address, no port, no transport, no
platform, no OS version as a first-class field, no credential
reference, no Relay Group, no capability declarations. Those
live (where they live at all) inside the free-form
`attributes_json` object — which is untyped, unvalidated
against any device schema, and invisible to every query that
does not parse JSON. The CMDB model doc anticipated this:
its §3 lists `Switch` attributes `managementIp`,
`model`, `osVersion`, `portCount` as *class-specific attribute
examples* — illustrative, not enforced. **Verified fact: there
is no enforced device schema in the CMDB today.**

### 1.2 CI classes — `itsm_cmdb_classes`

Exists (`class_name` PK, `parent_class`, `display_name`,
`description`, `attributes_json` (the class's attribute
schema), `allowed_relationships_json`,
`lifecycle_states_json`, `abstract`, `active`, `version`,
audit columns). The class mechanism exists; a device class
with a proper attribute schema is a data change (a class
definition row), not a code change — but no device class
definition with management-endpoint attributes has been
verified to exist in a seeded database. **Gap A3-G1:** no
seeded, enforced device class definition; `attributes_json`
schemas for `Switch`/`Router`/`Firewall` etc. are not
recorded anywhere as data.

### 1.3 Relationships — `itsm_cmdb_rels`

Exists (`id`, `rel_type`, `from_ci_id`, `to_ci_id`,
`attributes_json`, `version`, audit columns; UNIQUE
`(rel_type, from_ci_id, to_ci_id)`; indexes on both ends).
Relationship types in the model doc: `depends-on`,
`connected-to`, `hosted-on`, `runs`, `located-in`,
`member-of`, `managed-by`, `provides`, `uses`,
`redundant-with`. The table can already express "this device
is hosted on that server" or "this service depends on that
device" — but there is no relationship type or convention for
"this device is managed via that endpoint" or "this device
belongs to that Relay Group", because endpoints and Relay
Groups do not exist as CIs or records. **Gap A3-G2.**

### 1.4 Secrets — `secrets` table

Exists (`id`, `name` UNIQUE, `kind`, `reference`,
`value_enc`, audit columns). Values are AES-256-GCM encrypted
(Security doc §1); values are never shown after save; rotation
is engine-generated. The secrets path is the right place for
device credentials to be referenced FROM — but today there is
no record that references a secret *as a device credential*:
the `clients` table (AAA client registry, §1.5) holds
`secret_enc` directly for TACACS+/RADIUS clients, which is a
different pattern (a per-client shared secret, not a
reference into `secrets`). **Gap A3-G3:** no
credential-reference record type for devices; no convention
for which secret kind a device credential is, what privilege
it carries, or when it expires.

### 1.5 AAA client registry — `clients` / `server_groups`

Exists (`clients`: `id`, `service`, `name`, `address`,
`secret_enc`, `enabled`; `server_groups`: `id`, `service`,
`name`, `members_json`, `description`). These are AAA client
records, not CIs (CMDB doc §1 is explicit: the CMDB does not
replace them; a CI may *link to* an AAA client record). The
`address` field here is the closest thing in the schema today
to a "management address" — but it is the address of a AAA
client (a device that talks TACACS+/RADIUS to Molecule), not
the address Molecule uses to manage a device. Confusing the
two would be a design error: the AAA client address is about
inbound AAA traffic; a management endpoint is about outbound
device management. **They must stay separate records.**

### 1.6 Changes link to CIs by id list

Exists: `itsm_changes.configuration_item_ids_json` (a JSON
array of CI ids) and `itsm_change_steps.ci_id` (one CI per
step). Changes already name their targets as CIs. What does
not exist is any resolution from "the change names CI X" to
"CI X is reachable at address A on port P via transport T
with credential reference R" — that resolution is exactly
what this document designs (§8).

### 1.7 What does NOT exist (verified absent)

- No `device`, `device_endpoint`, `management_endpoint`,
  `device_credential`, `device_platform`, `relay_group`, or
  `relay` table in `rust/src/migrations.rs` (checked: the
  full CREATE TABLE list, v1–v17).
- No `platform`, `os_version`, `management_ip`, `transport`,
  or `credential_ref` column on `itsm_cmdb_cis`.
- No per-platform capability record of any kind.
- No Relay Group record (the term `relayGroup` appears only
  in the Step 15 Relay Design doc's envelope, §3, as a
  proposed field — it has no table behind it yet).

## 2. Device identity + CI linkage

- **A device IS a CI.** No separate device identity is
  created. A device is a CI whose class is a concrete
  subclass of `NetworkDevice` (`Switch`, `Router`,
  `Firewall`, `WirelessController`, `AccessPoint`) or
  `Server` (`PhysicalServer`, `VirtualMachine`) — the class
  hierarchy from the CMDB doc §2.1. The CI's `id` is the
  device's identity everywhere: in change CI lists, in job
  envelopes (`target.ciId`), in evidence, in events.
- **One device, one CI.** A physical device that is also a
  AAA client keeps its AAA client record AND its CI; the two
  link (see §3.4 of the CMDB doc: the CI's `attributes_json`
  may carry `aaaClientId` as a reference — a link, not a copy).
  PROPOSED (v18): the link becomes a first-class nullable
  column (§9), because a link buried in `attributes_json`
  cannot be queried or permission-checked.
- **Identity facts that must be recorded on the CI:**
  `serial_number` and `asset_tag` (already columns, already
  unique per the duplicate rules — CMDB doc §6.2); the
  device's hostname as `name` (the display name); the site
  as `site` (already a column). **Gap A3-G4:** there is no
  field for the device's *management* hostname/IP distinct
  from its *identity* hostname — a device whose DNS name and
  management address differ has nowhere to record the
  difference except `attributes_json`. The endpoint record
  (§3) is the fix.
- **Decommissioning:** a decommissioned CI (`lifecycle_state:
  decommissioned`) must have no live endpoints and no live
  credential references — decommissioning a CI retires its
  endpoints (sets them `retired`, never deletes them, so the
  history survives) and marks its credential references
  `revoked` (the secret itself is rotated/revoked through the
  existing secrets path, not deleted silently). This is a
  Step 16 implementation rule, recorded here so the migration
  does not have to rediscover it.

## 3. Management endpoint

A management endpoint is the answer to "how does Molecule
reach this device?" It is a separate record from the CI,
because one device can have more than one (an in-band
management IP, an out-of-band console server path, a
NETCONF port alongside an SSH port), and because the endpoint
has its own lifecycle (an address changes; the device does
not).

**PROPOSED (migration v18) — `device_endpoints`:**

| Field | Type | Notes |
|---|---|---|
| `id` | text PK | `ep_…` |
| `ci_id` | text, FK → `itsm_cmdb_cis(id)` | The device this endpoint reaches |
| `kind` | enum (`ssh-cli`, `netconf`, `https-api`, `console`) | The transport family. `console` is out-of-band (recorded, not used by the Relay in Step 16 — the Relay speaks SSH/NETCONF/API only). |
| `address` | text | IP address or DNS name. Validated as an IP or a hostname at write time; never a URL with credentials. |
| `port` | integer | 22 / 830 / 443 / 8443 etc. by kind; validated per kind (e.g. `netconf` defaults 830, but an explicit port is required — no silent default that hides a misconfiguration). |
| `transport` | enum (`ssh`, `tls`, `plain`) | `plain` is refused for anything but loopback console paths — recorded as a validation rule, not a preference. |
| `is_primary` | boolean | Exactly one primary endpoint per CI per kind. The Relay uses the primary endpoint unless a job names another one explicitly. |
| `state` | enum (`active`, `retired`, `unreachable-noted`) | `unreachable-noted` is set by a failed reachability check (it is a note, not a deletion — the endpoint is still the configured one). |
| `last_reachable_at` | instant, nullable | Last successful reachability check; `null` = never checked. |
| `created_by`, `created_at`, `updated_by`, `updated_at` | | Standard audit columns. |

**Rules:**

- An endpoint's `address` is data, not a secret — but it is
  still operational information: endpoint reads require
  `itsm.cmdb:read` (the same permission as the CI), and
  endpoint addresses never appear in event payloads (events
  carry `managementEndpointRef`, the id, never the address —
  Relay Design §3).
- Changing an endpoint's address/port is a CI-affecting
  change: it is audited, it bumps the CI's `version`, and —
  because a wrong address sends a job to the wrong device —
  it requires the same permission as editing the CI
  (`itsm.cmdb:write`, per the Step 4 grants — verify the exact
  permission name in the Step 16 brief; the CMDB doc §9 item
  6 records the class-management permission as unresolved,
  and endpoint management rides on the CI permission until
  that is settled).
- **Gap A3-G5 (found while writing this doc):** the CMDB has
  no reachability concept at all today — `lastVerifiedAt` is
  about attribute verification, not network reachability.
  `last_reachable_at` is new, and the reachability check
  itself (who runs it, how often, what it costs) is a Step 16
  design detail, not decided here.

## 4. Platform + version facts

Platform facts are what let the Relay choose a driver and
let Core decide whether a capability is supported. They are
stored as facts with provenance, not as free text — because a
wrong platform fact sends a Junos command to an IOS box.

**PROPOSED (migration v18) — `device_platform_facts`:**

| Field | Type | Notes |
|---|---|---|
| `ci_id` | text PK, FK → `itsm_cmdb_cis(id)` | One row per CI (the current facts). History lives in the audit chain + evidence, not in a history table (same decision as the CMDB doc §8: no dedicated history table in phase 1). |
| `platform` | enum (`ios`, `ios-xe`, `nx-os`, `eos`, `junos`, `fortinet`, `paloalto`, `unknown`) | The platform family. `unknown` is the honest default — a CI with `unknown` platform gets read-only, driver-less treatment (no job is dispatched to it) until the platform is confirmed. |
| `platform_version` | text, nullable | The OS version string as reported by the device (e.g. `15.2(4)E7`, `17.6.5`). `null` = unknown. |
| `model` | text, nullable | Hardware model (e.g. `C3560CX`). `null` = unknown. |
| `serial_from_device` | text, nullable | The serial as the device reports it. Compared with the CI's `serial_number` at collection time: a mismatch is a reconciliation conflict (CMDB doc §6.1), never a silent overwrite. |
| `source` | enum (`manual`, `inventory.collect`, `import`, `discovery`) | Where the fact came from. |
| `collected_at` | instant, nullable | When the fact was last collected from the device (vs. typed in by hand). |
| `confidence` | enum (`unverified`, `single-source`, `multi-source`, `verified`) | Same vocabulary as the CI's `confidence` (CMDB doc §3). `verified` needs a human confirmation (CMDB doc §6.1 recommendation), not just two agreeing sources. |
| `updated_by`, `updated_at` | | |

**Rules:**

- Platform facts are written ONLY by `inventory.collect`
  (the Relay capability) or by an operator with
  `itsm.cmdb:write`, and every write records its `source`.
  An import never overwrites a device-collected fact without
  a reconciliation conflict record (CMDB doc §6.1: no silent
  last-write-wins).
- The `platform` enum is the same vocabulary as the render
  whitelist's `platform` field (Relay Design §12.2) and the
  capability table (§6). One vocabulary, three uses — a
  platform that is not in the enum cannot be rendered for,
  executed against, or collected from, until it is added by
  an audited data change.
- **First platform / intent (A1, OPEN):** which platform is
  built first, and which intent (which change type) is the
  first end-to-end Relay execution, is undecided (A1 in the
  open-decisions register). This doc does not pick it: the
  enum above lists all seven Molecule AAA vendors (IOS,
  IOS-XE, NX-OS, EOS, Junos, Fortinet, Palo Alto — the Phase
  A–D vendor set), but the first platform to be verified
  end-to-end is a user decision, and the other six stay
  `unknown` / `not-supported` until their turn.

## 5. Credential reference (never the credential)

- A device credential is a **reference** into the existing
  secrets path: the endpoint record (or the CI) carries a
  `credential_ref` — the `id` of a row in the `secrets`
  table — and NOTHING else. The value lives in `secrets`
  (AES-256-GCM, keyring DEK), is resolved by Core at dispatch
  time (Relay Design §3.5), and is never stored in the CMDB,
  never in an endpoint row, never in an event, never in a log.
- **PROPOSED (migration v18) — `device_credentials`:**

| Field | Type | Notes |
|---|---|---|
| `id` | text PK | `cred_…` |
| `ci_id` | text, FK → `itsm_cmdb_cis(id)` | The device this credential unlocks |
| `endpoint_id` | text, nullable, FK → `device_endpoints(id)` | Null = usable for any endpoint of this CI; set = scoped to one endpoint. Scoping is preferred (least privilege). |
| `secret_ref` | text, FK → `secrets(id)` | The reference. The value is never here. |
| `kind` | enum (`password`, `ssh-key`, `api-token`, `snmp-community`) | What sort of credential it is. `snmp-community` is recorded for completeness; the Relay does not use SNMP in Step 16 (no SNMP capability exists). |
| `privilege` | enum (`read-only`, `operator`, `admin`) | The privilege the credential carries ON THE DEVICE, as declared by the operator who stored it. Used for the OPEN-15-T11 ceiling check (refuse a job whose capability needs more privilege than the credential has). |
| `username` | text | The username the credential is for. A username is not a secret; it is stored in the clear so the job can be audited ("job ran as `netops`"). |
| `state` | enum (`active`, `suspended`, `revoked`) | `suspended` = temporarily unusable (e.g. after repeated `authentication` failures, Relay Design §9); `revoked` = terminal. |
| `expires_at` | instant, nullable | Credential expiry, where the device/AAA side imposes one. Core refuses to dispatch with an expired credential reference (fail closed). |
| `last_used_at` | instant, nullable | Last dispatch that used this reference. Audit, not authorization. |
| `created_by`, `created_at`, `updated_by`, `updated_at` | | |

- **Rotation:** rotation is engine-generated through the
  existing secrets path (Security doc §1: "rotation
  engine-generated"). Rotating a device credential means
  creating a new `secrets` row value and updating this
  record's `secret_ref` — the old reference is marked
  `revoked`, never reused. The Relay never rotates a
  credential itself.
- **Gap A3-G6:** today there is no way to record WHICH
  credential unlocks a device at all. An operator who wants
  to run a job against a device has no stored reference to
  resolve — which is one more reason `relay.job.submit`
  cannot be real until this migration lands.

## 6. Per-platform capability declarations

Whether a platform supports `config.dryrun`,
`config.rollback`, candidate-config, commit-confirm, or
config-replace is **data**, not a promise in a doc and not a
branch in the worker. The worker reads the declaration for
the target's platform and reports `not-supported` where the
platform cannot do it.

**PROPOSED (migration v18) — `device_platform_capabilities`
(seeded data, not per-device rows):**

| Field | Type | Notes |
|---|---|---|
| `platform` | enum, PK (one row per platform) | Same enum as §4. |
| `dry_run` | enum (`supported`, `not-supported`, `partial`) | `partial` means: supported for some command families, not others — the `notes` field must say which. |
| `commit_confirm` | enum (`supported`, `not-supported`) | Junos commit-confirm; IOS-XE config replace with rollback timer; etc. |
| `config_replace` | enum (`supported`, `not-supported`) | Whole-config replace vs. merge-only. |
| `rollback` | enum (`supported`, `not-supported`, `via-backup-only`) | `via-backup-only` means: no native rollback; the only rollback is restoring the stored backup (Relay `config.rollback` via backup). |
| `candidate_config` | enum (`supported`, `not-supported`) | A candidate datastore the device can validate without applying. |
| `netconf` | enum (`supported`, `not-supported`) | Whether NETCONF is a usable transport for this platform. |
| `notes` | text | Per-platform caveats (e.g. "IOS `configure replace` needs `archive` configured; without it, rollback is via-backup-only"). |
| `source` | text | Where the declaration came from (vendor doc title + version, or "verified on lab device X on <date>"). A declaration with source `assumed` is not a declaration — it is a gap, and the capability is `not-supported` until verified. |
| `verified_at` | instant, nullable | When the declaration was last verified against a real device or a vendor doc. |
| `updated_by`, `updated_at` | | |

**Seed values are NOT set in this doc.** The per-platform
truth (does IOS support commit-confirm? does NX-OS support
candidate config?) must be established from vendor
documentation in Step 16, with the source recorded per row.
Any row seeded without a source is a fabrication, and this
doc refuses to fabricate it. The mechanism (the table, the
enum, the `not-supported` honesty rule) is the design; the
contents are Step 16 work.

**Cisco tie-breaker (standing project rule, from the
NetworkSandbox work):** where vendors conflict, or a vendor
conflicts with the RFC/standard, Cisco docs/behaviour are the
reference. That rule governs the *interpretation* of a
capability where the vendor doc is ambiguous — it does not
invent a capability Cisco does not document.

**Seeded row — `fortios` (migration v21, issue #17,
EXPERIMENTAL).** The Relay platform identifier is `fortios`
(vendor `fortinet`); the doc's §4 enum lists vendor families
(`fortinet`), the Relay's platform vocabulary is the OS
identifier (`ios-xe`, `eos`, `fortios`) — the two are mapped
by the worker (`VENDOR_BY_PLATFORM`), not conflated.

| Field | Value |
|---|---|
| `platform` | `fortios` |
| `dry_run` | `not-supported` |
| `commit_confirm` | `not-supported` (CLI `end` commits immediately; no evidence for FortiOS NETCONF confirmed-commit) |
| `config_replace` | `not-supported` |
| `rollback` | `not-supported` |
| `candidate_config` | `not-supported` |
| `netconf` | `supported` — FortiOS 6.2+ exposes a NETCONF server (`config system global` / `set netconf enable`, SSH port 830, limited YANG). The row records DEVICE capability only: v0 has no NETCONF client, and the Relay uses CLI/SSH. Verify against the FortiOS CLI reference before production use. |
| `notes` | EXPERIMENTAL (issue #17 v0): read-only lab support only, verified against the Drones DRN-FGT emulator (FortiOS 7.4.1); no production support until the Relay Design §4.6 lifting criteria pass. Root/global VDOM only; per-VDOM collection unsupported. Backup uses the review-approved flash-write exception (`execute backup config flash molecule-backup.conf`). |
| `source` | FortiOS 7.4 CLI Reference + Drones DRN-FGT lab target |
| `verified_at` | NULL (unverified against a physical device) |
| `updated_by` | `migration-v21` |

Read-only Relay capabilities for fortios (`inventory.collect`,
`config.fetch`, `config.backup`, `config.diff`,
`precheck.run`) are supported in v0; `config.apply` /
`config.rollback` / `config.dryrun` are not dispatched at
all. See Relay Design §4.6 for the full v0 matrix, commands,
driver notes, facts producer, and lifting criteria.

## 7. Relay Group assignment

- A **Relay Group** is a named set of Relays that serve a
  site (or a network segment): `rg-site-b` serves Site B's
  devices. Devices are assigned to a Relay Group, and jobs
  are dispatched to a Relay in the device's group.
- **PROPOSED (migration v18) — `relay_groups` +
  `relay_group_members`:**

| Table | Fields | Notes |
|---|---|---|
| `relay_groups` | `id` PK (`rg_…`), `name`, `site` (nullable, FK to a Site-class CI), `description`, `created_by/at`, `updated_by/at` | A group serves a site; a group with no site is allowed (for a group that serves a segment, not a site) but must say so in `description`. |
| `relay_group_members` | `group_id` FK, `ci_id` FK → `itsm_cmdb_cis(id)`, `assigned_by/at` | The device→group assignment. UNIQUE `(group_id, ci_id)`. A CI in no group cannot receive Relay jobs (fail closed — the dispatch refuses with `no-relay-group`). A CI in two groups is refused at assignment time (one group per device, so a job's routing is unambiguous). |
| (same migration) `relays` | `id` PK (`relay_…`), `group_id` FK, `display_name`, `identity_ref` (the certificate/subject, R6), `state` (`enrolled`, `suspended`, `revoked`), `last_heartbeat_at`, `version` (worker version it reports), `created_by/at`, `updated_by/at` | The Relay instance record. Enrolment is human-approved (Relay Design §1.2); `state` transitions are audited. |

- **Assignment is operator data, not discovery.** An operator
  (or an approved import) assigns a device to a group; the
  Relay never self-assigns, and a device never moves groups
  silently. Moving a device between groups is audited and
  requires `itsm.cmdb:write`.
- **Gap A3-G7:** there is no site-to-group mapping today
  because there is no group. The `site` column on
  `itsm_cmdb_cis` exists, but nothing consumes it for routing.
  Until this migration lands, "which Relay serves this
  device" has no answer in the data.

## 8. Scope resolution: intent → CMDB → targets

This is the path a change's intent takes to become a job's
target list. Every step is Core-side, before dispatch; the
worker never resolves scope.

1. **Intent:** the change's `implementation_plan` names its
   steps; each step names a CI (`itsm_change_steps.ci_id`)
   and an action and an expected outcome (Change doc §4.1).
   The change's `configuration_item_ids_json` is the
   authoritative CI set for the change.
2. **CMDB lookup:** Core loads each CI from
   `itsm_cmdb_cis` and checks: the CI exists, is not deleted,
   is not decommissioned, and is in a lifecycle state that
   permits work (`active` — a `proposed` CI cannot be executed
   against, because it is not yet "really there"; CMDB doc
   §5). A CI that fails any check removes itself from the
   target list with a named reason, and the change's execution
   gate refuses if a *required* step's CI is unusable (the
   gate does not silently skip a step).
3. **Blast-radius expansion (read-only, advisory):** Core runs
   the CMDB topology query (CMDB doc §4.4 — bounded traversal
   over `depends-on`/`hosted-on`/`connected-to`, depth cap
   PROPOSED 10, per the CMDB doc's unresolved item 3) to show
   the operator what depends on the targets. The expansion is
   advisory: it never adds a target to the job. Adding a CI to
   the blast radius is a human decision recorded as a change
   to the CI set (which voids the approval if it is a material
   field — Change doc §5.6).
4. **Endpoint resolution:** for each target CI, Core picks the
   primary endpoint for the capability's transport (§3) and
   the credential reference scoped to that endpoint (§5).
   Missing endpoint → the target is unusable (named reason);
   missing credential → the target is unusable (named
   reason). Unusable targets do not silently become "skipped"
   in the execution log — they are recorded as
   `skipped-with-reason` (Change doc §4.1, `executionLog`
   outcome vocabulary).
5. **Platform + capability check:** Core reads the platform
   facts (§4) and the capability declaration (§6) for the
   target's platform. A capability the platform does not
   support makes the target `not-supported` for that step —
   recorded in the step row (`dryRunSupported` /
   `backupSupported` already exist on `itsm_change_steps`;
   a per-step capability-support record is PROPOSED for v18
   if the existing two flags prove insufficient — see gap
   A3-G8).
6. **Relay Group routing:** Core reads the device's group
   (§7) and dispatches the job to a Relay in that group. No
   group → no dispatch (fail closed).
7. **Envelope:** Core builds the envelope (Relay Design §3)
   with the resolved `managementEndpointRef`, the target CI
   id, the capability, and the plan ref — and the worker
   re-checks the target list against the envelope (§5 of the
   Relay Design doc) because the envelope crossed a trust
   boundary.

## 9. PROPOSED migration v18 — table list

All of the following are PROPOSED. None exists. The migration
number (v18) follows v17 (Kafka event catalogue expansion,
2026-12-02). This section previously read "if another step
lands a v17 first, this content renumbers" — that has now
happened: the Kafka expansion landed v17 first, so this
content renumbered to v18. The tables are the contract, the
number is a sequence detail.

| Table | Purpose | Section |
|---|---|---|
| `device_endpoints` | Management endpoints per CI | §3 |
| `device_platform_facts` | Platform/version/model facts per CI | §4 |
| `device_credentials` | Credential references per CI/endpoint | §5 |
| `device_platform_capabilities` | Per-platform capability declarations (seeded data) | §6 |
| `relay_groups` | Relay Groups (site/segment) | §7 |
| `relay_group_members` | Device → Relay Group assignment | §7 |
| `relays` | Relay instances (identity, state, heartbeat) | §7 |
| `relay_jobs` | Job rows (envelope ref, idempotency key, state, Relay, delegation ref, evidence refs, timings) | Relay Design §6 |
| `relay_job_events` | (or reuse the outbox — PROPOSED: jobs emit `molecule.relay.*` events through the existing outbox, no separate job-events table, unless Step 16 finds a reason) | Relay Design §6.1 |
| `device_evidence` | Evidence store rows (content hash, kind, retention class, permission scope) | Evidence Design doc |
| `render_templates` | Jinja2 templates (versioned, approved) + input schemas | Relay Design §12 |
| `rendered_plans` | Stored rendered plans (planRef, template + version, inputs hash, whitelist-schema version, validation result) | Relay Design §12 |

Also PROPOSED (columns, not tables): `itsm_cmdb_cis` gains
no new columns in v18 — device facts live in the new tables,
not as columns on the CI row, so that the CI table's shape
(and its existing indexes) is untouched. The one exception
under consideration is a nullable `aaa_client_id` link column
on `itsm_cmdb_cis` (see §2); whether it is a column or stays
in `attributes_json` is a Step 16 schema decision (OPEN-15-A3).

Event registration (additive, same pattern as Step 14):
`molecule.relay.*` (§6.1 of the Relay Design doc) and
`itsm.cmdb.endpoint.*` / `itsm.cmdb.device.*` types for
endpoint/credential/platform-fact writes — PROPOSED names, to
be registered in `event_schemas` by the Step 16 migration.

## 10. Gaps found (open items)

- **A3-G1** — No seeded, enforced device class definition:
  `Switch`/`Router`/`Firewall` attribute schemas
  (`managementIp`, `model`, `osVersion`) exist only as
  illustrative examples in the CMDB doc, not as data.
- **A3-G2** — No relationship type or convention for
  device→endpoint or device→Relay Group (endpoints and groups
  do not exist as records).
- **A3-G3** — No credential-reference record type for devices;
  no convention for secret kind, privilege, or expiry of a
  device credential.
- **A3-G4** — No field for a management hostname/IP distinct
  from the CI's identity hostname (fixed by §3's endpoint
  record).
- **A3-G5** — No reachability concept in the CMDB
  (`lastVerifiedAt` is attribute verification, not network
  reachability); the reachability check itself is undesigned.
- **A3-G6** — No way to record which credential unlocks a
  device (fixed by §5).
- **A3-G7** — No site-to-group mapping; `site` on the CI is
  not consumed for routing (fixed by §7).
- **A3-G8** — Per-step capability support: `itsm_change_steps`
  carries only `dryRunSupported` / `backupSupported` flags;
  whether a fuller per-step capability record is needed is
  undecided.
- **OPEN-15-A3** — `aaa_client_id` on the CI: new column vs.
  staying in `attributes_json`.

## 11. Open items from this document

- **A1** — First platform / first intent (recorded in the
  open-decisions register, Part C).
- **A4** — Drift baseline: what "the device's baseline config"
  is, who records it, and how drift is detected against it.
  The evidence store holds configs (§4.5 of the Relay Design
  doc); the baseline is a designated evidence record (or a
  designated config hash) per CI, and the rule for when a
  collected config becomes the new baseline (vs. a drift
  alert) is undecided. A4 is recorded in the open-decisions
  register, Part C.
- **OPEN-15-A3** — see §10 above.
- All of §10's gaps (A3-G1–A3-G8) are open until migration
  v18 lands and the seed data is verified.
