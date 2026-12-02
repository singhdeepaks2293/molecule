# Molecule ITSM — Open Decisions

**Track G · Research and documentation only · 2026-12-01**

> **DECISION RECORD — 2026-12-01:** the user answered all 42 open
> items (S-01–S-20, D-01–D-22) in a decision record dated
> 2026-12-01. Every item in Parts A and B now carries a
> **Decision (2026-12-01)** entry and a RESOLVED, RESOLVED–CONDITIONAL,
> or RESOLVED–PROCESS status. Tally: Part A 20/20 (17 RESOLVED,
> 3 RESOLVED–CONDITIONAL); Part B 22/22 (21 RESOLVED, 1 RESOLVED–PROCESS).
> The conditions register and full tally are at the end of this document.
> A further decision update (2026-12-01) — Kafka / Laya / Elasticsearch — is recorded in the section
> of that name below; it amends S-10/S-11, closes D-09, confirms Laya, and confirms ES Model B.

> \*\*CORRECTION — 2026-12-01: this document was corrected to cover
> master-spec §22 verbatim.\*\* The previous version (D-01–D-22) did
> not cover §22: no master-spec text file exists in the repo, so
> that list was reconstructed from the topics the commissioning
> brief assigned to §22 and to §§14/18–21, and its numbering was
> this track's, not a quote of the spec. The coordinator has since
> supplied the authoritative §22 list — the 20 items in Part A
> below (S-01–S-20), numbered 1–20 exactly as in the spec text.
> This version's primary section is that list, verbatim in
> substance, each with a recommended default, trade-offs, and what
> is needed to decide. **Nothing below was decided at first writing (2026-12-01); all 42 items were decided by the user decision record of 2026-12-01 — see each item's Decision entry.** The previous
> D-01–D-22 items are not deleted: those not covered by §22 are
> preserved in full in the appendix (Part B), clearly labelled as
> additional decisions raised during architecture, not §22; the
> few that overlap a §22 item are annotated with the overlap
> instead of being duplicated.
> >
> **Nothing below was decided at first writing (2026-12-01); all 42 items were decided by the user decision record of 2026-12-01 — see each item's Decision entry.** Each item gives a recommended
> default, trade-offs, and what is needed to decide. A recommended
> default is a proposal, not a decision — do not implement any of
> them without the user's explicit approval.
> >
> Legend: **VERIFIED** = checked against the repo. **ASSUMPTION** =
> from the brief. **RECOMMENDATION** = this track's proposal.
> **[NO BASIS]** = the sibling docs in `docs/itsm/` give no basis
> for a recommendation on that point; the item says so explicitly
> and names what evidence would supply one.

## Decision update (2026-12-01) — Kafka / Laya / Elasticsearch

**Source:** user decision update dated 2026-12-01, "Decision update — 2026-12-01 · user intent recorded:
Kafka / Laya / Elasticsearch". All three picks are adopted/committed, with stated goals. This update amends
the 2026-12-01 decision record; it changes no resolved status, and it records no implementation —
architecture only.

### Kafka — adopted + NEW platform mandate (amends S-10/S-11; closes D-09)

- **User's stated goal:** "so in future I can trigger workflow based on ITSM, and every module must produce
  events in this tool which can be used."
- **Mandate:** event emission is **mandatory for every module** — AAA, network, ITSM, security, secrets, and
  any future module. Every domain operation writes a versioned event to the SQLite outbox **in the same
  transaction as the state change**.
- **Universal event envelope:** event type + schema version, aggregate type/ID, actor, timestamp,
  causation_id/correlation_id, redacted payload — never secrets, never Layer-3 snapshots, attachments by
  reference only.
- **Workflows trigger on events**, via the in-engine ECA rules engine (S-11). Kafka is the **transport**,
  never the workflow engine and never storage of record. Now (ITSM phase): ITSM events trigger workflows
  (assign, notify, create approval request, linked tasks). Future (shared phase): because every module
  already emits, cross-module rules ("critical incident → freeze change queue → notify network on-call")
  drop in with no re-instrumentation.
- **Kafka's job:** carry the event stream to other instances and external consumers when a broker is
  connected. Until then the outbox already gives the full usable event stream locally.
- **Step 5 scope grows accordingly:** universal event envelope + schema registry/versioning + per-module
  emission checklist (existing modules retrofitted) + Kafka producer in-engine behind a trait. Topic
  families per module (`molecule.itsm.*.v1`, `molecule.network.events.v1`, `molecule.security.events.v1`, …),
  keyed by aggregate ID, TLS + SASL/ACLs.
- **Broker pick (self-hosted vs managed): deferred to first connect** — no blocker.

### Laya — adopted (confirmed)

- Bundled Option A (direct Rust/ONNX, Python-free runtime), one resident checkpoint, **similar-incident
  suggestions first** — read-only, never auto-merge, evaluation-gated (Steps 9–10), local-only inference
  (D-08).
- Composition: new-incident events from the universal stream can trigger suggestion generation automatically
  — suggestions only.
- Checkpoint pick stays at the Step 9 evaluation note.

### Elasticsearch — adopted, scope = platform-wide "search anything"

- **User's stated goal:** "so I can search through anything like Google."
- **S-19 confirmed and extended:** all §8 classes ON by default (incidents, changes, problems, requests,
  CMDB/CIs, knowledge, users, devices/clients, audit metadata, secret metadata), and the scope is
  **platform-wide** — every module's records become searchable through reviewed, versioned, allow-list field
  mappings. New module or new field = mapping review before indexing; never drift.
- **What "like Google" means here:** one search box across all record types, ranked cross-type results,
  snippets, filters, typo-tolerant matching — with the index kept fresh by the **same event stream**
  (event-driven indexing: record changed → event → reindex).
- **Hard limits that survive "anything":** secret values, tokens, passwords, keys are **never indexed**,
  under any setting; redaction fail-closed. Results are **permission-aware** — only what the user is allowed
  to see; snippets rebuilt from the permitted record. Audit searchable on action/actor/record reference
  only, never payloads. ES down → visible degrade to FTS5; never stale results presented as current (D-10).
- **Deployment model — CONFIRMED 2026-12-01: Model B first** (one-command local: pinned official Docker
  image, single node, loopback-only, dedicated volume, 4 GiB default budget, explicit enable, never
  default-on). Model A (operator-managed external) remains supported as the alternative. The dossier allows
  reversing the A-first order when users won't run ES themselves; the user's stated goal ("search that just
  works") is the reason for B-first. **Bundling gate still applies before B ships: licence sign-off +
  OpenSearch evaluation.**

### How the three picks compose into one pipeline

Every module → transactional outbox event → fans out to: **ECA workflows · ES indexer · Laya suggestions ·
Kafka transport**. SQLite remains authoritative throughout; neither Kafka nor ES becomes a system of record.

### Standing conditions (unchanged, with one extension)

- All three active on one host → **16 GB RAM recommended**; 8 GB hosts run ES externally or at the 2 GiB
  floor (provisional, S-18).
- S-18 measurement gate now covers ES index growth from **platform-wide** indexing + Laya + Kafka client
  before any figure is published.
- All other items stand as recorded 2026-12-01.

## How to use this list

- Owner for all items until assigned: the user (via the
  coordinator). Each decision needs: the user's pick, the date,
  and any conditions — recorded here when made.
- Items blocking Step 1 approval are marked **BLOCKS STEP 1**.
  Items blocking a later step name that step.
- "What is needed to decide" is concrete: a document, a test,
  vendor research, or a user answer — not "more discussion".
- Numbering: **S-01–S-20** are spec §22 items 1–20, in spec order.
  **D-01–D-22** (appendix) keep their previous Track G numbers
  so existing cross-references (e.g. in the implementation
  roadmap) still resolve.

---

## Part A — Spec §22 open decisions (S-01–S-20)

### S-01 — Which external system owns incidents, changes, problems, requests and CMDB by default?

- **Question (spec §22 item 1):** which external system owns each
  of the five aggregates — incidents, changes, problems, requests,
  CMDB — by default, when an external system is connected?
- **Recommended default:** \*\*no external system owns any aggregate
  by default.\*\* Molecule is the system of record for its own
  store (Architecture doc: SQLite is the default system of
  record), and the external platform remains the owner of its own
  records. Ownership is declared \*\*per aggregate, per instance,
  per field\*\* in the mapping/instance configuration
  (Synchronization doc §2.2: direction and ownership are per-field;
  a field with no declared direction is `disabled` by default —
  closed by default). Until such a declaration exists, an imported
  record is an **external-owned, read-only mirror** (inbound only;
  Molecule edits disabled with an explanation). One Molecule record
  correlates to one external record per instance by default
  (Synchronization doc §2.1), so a single default owner per
  aggregate cannot be assumed across instances either.
- **Trade-offs:** per-aggregate/per-field ownership is safe and
  matches the closed-by-default posture, but it is configuration
  work per instance and a mis-declared owner silently routes
  writes to the wrong system. A blanket default ("ServiceNow owns
  everything") would be simpler but would be wrong the moment a
  second instance exists, and would let Molecule overwrite a
  system of record it does not own.
- **Needed to decide:** a per-aggregate ownership table per
  instance (which system owns incidents / changes / problems /
  requests / CMDB, and per-field where they differ); the user
  confirms whether any aggregate is ever Molecule-owned by
  default, or whether external-owned mirror is the universal
  default. **BLOCKS STEP 1** (ownership constrains direction,
  conflict policy, and the UI).
- **Decision (2026-12-01, user decision record):** No external system owns any aggregate by default, and Molecule owns no aggregate wholesale by default. Ownership follows record origin, per record, per instance: imported records are external-owned read-only mirrors (inbound only; Molecule edits disabled with an explanation); Molecule-created records are Molecule-owned (SQLite is the system of record for Molecule's store, not for external business objects), with no outbound push until direction is declared. Aggregate/per-field ownership exists only as explicit configuration, resolved per aggregate → per instance → per field. The mapper rejects at validation time any declaration routing writes into a field the target does not own; ownership changes on aggregates with existing records require explicit confirmation and are audit-logged. 1:1 correlation per instance (Synchronization doc §2.1); no relay sync between instances by default. Direction: writes flow owner → mirror only. Conflict policy: owner-wins — non-owner edits are blocked at UI/API, so cross-system write conflicts cannot be created by default; inbound refresh overwrites mirror values (a mirror is a cache, not a merge participant); no last-write-wins across systems. UI: ownership badge (owner system + instance + external ID), disabled edit with reason string, per-field lock indicators where overrides differ from the aggregate default. The common case (import-only mirroring) requires zero ownership declarations — the table above is the pre-filled default in instance setup. Carried forward from the earlier agreed S-01 resolution in this thread. This sharpens the recommended default: store-level SoR ≠ object ownership.
- **Deliverable:** Deferred (non-blocking, flagged as later S-items): ownership transfer/adoption (a Molecule-created incident later taken over by the ITSM) needs an explicit, audited migration path; mirror delete/tombstone semantics when the owner deletes; CMDB practice note — recommend CI creation happen externally, but do not enforce it as a default.
**Status:** RESOLVED (decided 2026-12-01).

### S-02 — Should imported external changes require manual review or support trusted auto-import?

- **Question (spec §22 item 2):** must every imported external
  change pass human review, or may trusted sources auto-import?
- **Recommended default:** \*\*manual review by default; trusted
  auto-import only as an explicit per-instance opt-in.\*\* Import
  and synchronize are separate operations with separate audit
  entries (Synchronization doc §1), and the framework's recommended
  order is import first (one-way, reviewed), then synchronize
  (Adapter Framework §6 step 5: "syncing unreviewed data propagates
  errors both ways"). The normalization pipeline already produces
  the triage for this: `Fully normalized` / `Partially normalized` /
  `Needs review` (held as a draft, invisible to workflows, SLA and
  search) / `Blocked` / `Rejected` (Normalization doc §7). Only
  `Fully normalized` records from an explicitly trusted instance
  may auto-import; `Needs review` and `Blocked` records never
  auto-import, under any trust setting.
- **Trade-offs:** review-everything is safe but creates a queue
  that can stall a busy integration; trusted auto-import keeps
  flow but a bad mapping or a bad source then writes bad records
  at machine speed. The middle ground (auto-import only
  fully-normalized records from named trusted instances) bounds
  the blast radius to records the pipeline already fully
  understood.
- **Needed to decide:** the trust criteria for an instance
  (what makes an instance "trusted"); the user names which
  instances, if any, are trusted; whether auto-import covers
  changes only or all aggregates. **Blocks:** Steps 7–8.

- **Decision (2026-12-01, user decision record):** Manual review by default. Trusted auto-import is an explicit, audited, per-instance Admin opt-in. Trust criteria (all required): named instance + approved versioned mapping + successful tenant verification + recorded opt-in. Only Fully normalized records from trusted instances auto-import; Needs review / Blocked / Rejected never auto-import under any trust setting. The trusted-instance list starts empty. Auto-import covers inbound data updates on all five aggregates but never fields excluded by S-03.
**Status:** RESOLVED (decided 2026-12-01).

### S-03 — Which fields can external systems update after import?

- **Question (spec §22 item 3):** once a record is imported,
  which of its fields may an external system change?
- **Recommended default:** **none, until declared.** Direction is
  declared per field and field level wins over record level; a
  field with no declared direction is `disabled`
  (Synchronization doc §2.2). The recommended default allow-list,
  once declared per instance in the approved mapping, is:
  descriptive and operational fields — title, description,
  priority/urgency/impact (where an explicit enum mapping exists),
  category, comments/worklogs, and CI links. \*\*Never
  inbound-updatable by default:\*\* `approval_state`,
  `execution_state`, verification state, audit fields, and any
  lifecycle transition that would skip an approval (a transition
  must go through the platform's workflow, not around it —
  Adapter Framework §4.2; an illegal proposed transition is
  `Needs review` / `Blocked`, Normalization doc §4). Status may be
  inbound-updatable only where the mapping declares it and the
  transition is legal in Molecule's state machine.
- **Trade-offs:** a narrow allow-list is safe but means external
  updates to unlisted fields are dropped or queued, which can look
  like sync "losing" data; a broad allow-list keeps records fresh
  but lets an external system rewrite fields Molecule is supposed
  to own (see S-01). Every field added to the list is a field
  whose external value can overwrite a Molecule value, so the
  list should grow by approved mapping change, not by drift.
- **Needed to decide:** the per-aggregate field-direction table
  (inbound / outbound / bidirectional / read-only mirror /
  disabled) per instance, as part of the mapping approval.
  **Blocks:** Steps 7–8.
- **Decision (2026-12-01, user decision record):** None until declared (closed by default, §2.2; field level wins over record level). Default allow-list once declared per instance in the approved mapping: title, description, priority/urgency/impact (only with explicit enum mapping), category, comments/worklogs, CI links. Never inbound-updatable: approval_state, execution_state, verification state, audit fields, and any transition that skips an approval (illegal proposals → Needs review/Blocked). Status is inbound-updatable only where declared and the transition is legal in Molecule's state machine. The list grows only by approved mapping change.
- **Deliverable:** Per-aggregate field-direction table per instance, produced at mapping approval (Steps 7–8).
**Status:** RESOLVED (decided 2026-12-01).

### S-04 — What is the default conflict policy?

- **Question (spec §22 item 4):** when Molecule and an external
  system disagree about the same record, what happens by default?
- **Recommended default:** the Synchronization doc §5 policy, which
  already forbids the dangerous default: \*\*global last-write-wins
  is forbidden as a policy\*\* (it silently discards work and is
  un-auditable). Instead, per-field and per-ownership: fields the
  external system owns resolve external-wins (overwrite audited
  with old/new); fields Molecule owns resolve Molecule-wins (the
  incoming value is not applied, and the non-application is
  logged); disjoint-field changes safe-merge automatically (the
  common case, and the default path); genuinely contested fields
  (same field changed both sides, no ownership rule) go to
  **manual review** with old / incoming / current / ownership /
  proposed resolution all shown, and the record stays `conflict`
  until resolved; policy violations are rejected/quarantined, not
  silently applied.
- **Trade-offs:** ownership-based resolution plus safe merge
  resolves most conflicts without a human, but it depends entirely
  on S-01/S-03 being declared correctly — an undeclared owner
  turns a resolvable conflict into a manual-review item. Manual
  review for everything would be safe but noisy; any form of
  automatic last-write-wins would be quiet but lossy.
- **Needed to decide:** the ownership table (S-01) and the
  field-direction table (S-03) that this policy reads; the user
  confirms the policy and the low-risk field list, if any, that
  may resolve without review. (Overlaps former D-16, preserved in
  the appendix.) **Blocks:** Steps 7–8.
- **Decision (2026-12-01, user decision record):** Synchronization doc §5 as written. Global last-write-wins is forbidden. Per-field, per-ownership: external-owned fields → external-wins (audited old/new); Molecule-owned fields → Molecule-wins (non-application logged); disjoint-field changes → automatic safe-merge (default path); contested same-field with no ownership rule → manual review showing old/incoming/current/ownership/proposed resolution, record stays `conflict` until resolved; policy violations rejected/quarantined. The only fields that auto-resolve without an ownership declaration are derived sync metadata (sync timestamps, provider metadata) — expressed as Molecule-owned derived fields, never as LWW (supersedes D-16 framing).
**Status:** RESOLVED (decided 2026-12-01).

### S-05 — Should attachment contents be copied locally, referenced remotely or configurable?

- **Question (spec §22 item 5):** for attachments on imported /
  synchronized records, does Molecule store a local copy, keep a
  remote reference, or leave it configurable?
- **Recommended default:** \*\*referenced remotely by default;
  configurable per instance; copied locally only where justified.\*\*
  The framework's standing rule is that attachments travel by
  reference where possible and are fetched on demand through
  authorized calls, never bulk-downloaded into events or the outbox
  (Adapter Framework §4.2, §7), with size/type limits declared per
  platform in the capability profile. A local copy is justified
  only where the platform offers no stable reference, or where
  offline access to the attachment is a stated requirement — and
  then only for that instance, within its declared size/type
  limits, with the copy subject to the record's retention policy
  (a copied attachment is a copy of the record's data, including
  any secret pasted into it).
- **Trade-offs:** references keep Molecule light and avoid storing
  a second copy of potentially sensitive files, but the attachment
  disappears (or changes) if the external system deletes or
  revises it, and offline use fails. Local copies are durable and
  offline-capable but cost disk, need retention/deletion
  propagation, and widen the secret-leak surface (an attachment
  can contain credentials). Making it per-instance configurable
  gives both, at the cost of a setting the operator must
  understand per instance.
- **Needed to decide:** the per-instance choice (reference vs
  copy), the size/type limits per platform, and whether copied
  attachments inherit record retention. **Blocks:** Steps 7–8.

- **Decision (2026-12-01, user decision record):** Referenced remotely by default; fetched on demand through authorized calls; never bulk-downloaded into events/outbox. Per-instance configurable. Local copy only where the platform offers no stable reference or offline access is a stated requirement — then only for that instance, within declared per-platform size/type limits. Copied attachments inherit the record's retention class and deletion propagation (including tombstoning and secret-redaction exposure rules).
**Status:** RESOLVED (decided 2026-12-01).

### S-06 — Which BMC Helix product/release/deployment profiles are required first?

- **Question (spec §22 item 6):** for BMC Helix, which product,
  release, and deployment profiles does the first adapter support?
- **Recommended default:** \*\*first profile: BMC Helix ITSM SaaS,
  release 26.2, platform REST API\*\* (plus the Simplified REST API
  v2 where it is the verified path, e.g. work notes) \*\*with BMC
  Helix CMDB 23.3 read\*\* — i.e. the newest release actually
  reviewed in the BMC dossier (platform REST 26.2,
  `docs.helixops.ai`; Simplified REST v2; AR System REST v1; CMDB
  23.3). **Second profile: on-premises** (customer AR System
  server, same API families, different host/port/TLS/token
  behaviour — dossier §1). The adapter must record the tenant's
  deployment type and release at connect time, because behaviour
  differs by release (dossier §1: docs reviewed span 22.1–26.2
  for the platform and 23.3 for CMDB).
- **Trade-offs:** starting from the newest reviewed release gives
  the best-documented surface, but a user on an older release or
  on-prem gets nothing until the second profile lands. Starting
  from the oldest release a user actually has would serve that
  user first but would build on the least-reviewed surface.
- **Needed to decide:** \*\*[NO BASIS in the dossiers for which
  profile the user actually needs first]\*\* — the dossier reviews
  releases; it does not rank them against the user's estate. The
  user must state their Helix deployment (SaaS vs on-prem) and
  release; if it is not SaaS 26.2, the first profile changes to
  match, and the dossier's 26.2 findings become
  `supported_untested` for that release until a tenant test.
  **Blocks:** Step 8 (BMC adapter).
- **Decision (2026-12-01, user decision record):** First profile = Helix ITSM SaaS, release 26.2, platform REST API (+ Simplified REST v2 where verified, e.g. work notes) + CMDB 23.3 read. Second profile = on-prem AR System (same API families; distinct host/port/TLS/token behaviour). Adapter records deployment type and release at connect time.
- **Condition (reopen trigger):** The user's actual Helix deployment/release is unknown [NO BASIS]. If the estate is not SaaS 26.2, the first profile switches to match the estate and the 26.2 findings become `supported_untested` for that release until a tenant test.
**Status:** RESOLVED–CONDITIONAL (decided 2026-12-01; reopens only on the named trigger).

### S-07 — Should Jira Cloud, Data Center or both be supported?

**Question (spec §22 item 7):** does the Jira Service Management
  adapter support Jira Cloud, Jira Data Center, or both?

**Recommended default:** \*\*Jira Cloud only, first; Data Center
  later, after separate verification.\*\* The Jira dossier's
  confidence is HIGH for the JSM Cloud REST API and the Cloud
  platform API v3, and Data Center is "entirely unverified" —
  different API versions (platform v2, product-versioned JSM API),
  different auth (personal access tokens), different rate limits,
  wiki-markup rich text — and is explicitly "out of scope for v1;
  separate verification required" (dossier §§3, 19, 20).

**Trade-offs:** Cloud-only ships sooner on verified ground, but
  leaves self-hosted users with nothing; adding Data Center from
  the start doubles the API surface (v3 vs v2, OAuth 3LO vs PAT,
  ADF vs wiki markup) on unverified documentation.

**Needed to decide:** user confirms whether they have Data
  Center tenants at all; if yes, a Data Center verification pass
  (official docs + tenant fixtures) before any Data Center
  commitment. **Blocks:** Step 8 (Jira adapter).

- **Decision (2026-12-01, user decision record):** Jira Cloud only in v1 (HIGH-confidence dossier ground: JSM Cloud REST + platform v3). Data Center is not claimed, not shipped, not stubbed as “supported” in v1.
- **Condition (reopen trigger):** If the user has DC tenants, commission a separate DC verification pass (official docs + tenant fixtures: platform v2, PAT auth, wiki markup, rate limits) before any DC commitment.
**Status:** RESOLVED–CONDITIONAL (decided 2026-12-01; reopens only on the named trigger).

### S-08 — What minimum API versions should be supported?

**Question (spec §22 item 8):** for each platform, what is the
  oldest API version Molecule supports?

**Recommended default:** \*\*pin the version reviewed in each
  dossier as the floor, and support nothing older until it is
  verified.\*\* Reviewed (i.e. newest verified, not vendor-stated
  minimum) versions: ServiceNow Table API **v2** (pin v2; v1's
  empty-result 404-vs-200 difference is a verified adapter
  hazard — ServiceNow dossier §3); BMC Helix platform REST
  **26.2** / Simplified REST **v2** / AR System REST **v1** / CMDB
  **23.3**; Jira Cloud platform API **v3** + JSM Cloud REST API
  (unversioned per-resource); ManageEngine REST API **v3**
  (v1 deprecated); Freshservice API **v2** (v1 deprecated May
  2023); Ivanti OData REST API + REST API V2 (`odatav2`);
  SolarWinds Service Desk API **v2.1** (Accept-header versioned);
  OpenText SMAX EMS REST API (version-fragmented — no single
  version could be pinned from the dossier, so no floor can be
  stated yet). Unsupported platform versions are refused at
  connect time with a clear error, not discovered mid-sync
  (Adapter Framework §4.1).

**Trade-offs:** a floor at the reviewed version keeps the
  adapter on verified ground, but a user on an older platform
  version is refused rather than degraded; supporting older
  versions widens reach but multiplies the fixture/test matrix
  and the version-specific hazards (e.g. ServiceNow v1/v2).

**Needed to decide:** \*\*[NO BASIS in the dossiers for true
  vendor minimums or end-of-support dates]\*\* — no dossier states
  a vendor minimum or an EOL date; the floors above are
  "reviewed versions adopted as floors", not vendor facts. What
  is needed: vendor lifecycle/EOL checks per platform at
  implementation time, plus tenant tests on the oldest version
  the user actually runs before that version is claimed as
  supported. **Blocks:** Step 8.
- **Decision (2026-12-01, user decision record):** Reviewed versions adopted as floors; nothing older supported until verified; unsupported versions refused at connect time with a clear error. Floors: ServiceNow Table API v2 (v1's 404-vs-200 hazard is why); Helix platform REST 26.2 / Simplified v2 / AR REST v1 / CMDB 23.3; Jira Cloud platform v3 + JSM Cloud REST; ManageEngine v3; Freshservice v2; Ivanti OData + REST V2 (`odatav2`); SolarWinds v2.1 (Accept-header). SMAX: no floor can be stated — the SMAX adapter is gated until a version is pinned from verified docs. These are reviewed-version floors, not vendor minimums; vendor lifecycle/EOL checks and oldest-tenant tests are required at implementation before any version is claimed as supported.
**Status:** RESOLVED (decided 2026-12-01).

### S-09 — Should custom third-party adapter development be supported in the first release?

- **Question (spec §22 item 9):** may third parties build their
  own adapters against Molecule in the first release?
- **Recommended default:** **No.** The framework states it
  plainly: "No custom adapter ships in the first phase; the SDK
  surface is designed now so first-party adapters do not
  accidentally depend on internals a custom adapter cannot use"
  (Adapter Framework §1, item 10), and its consolidated
  unresolved item 7 leaves the custom-SDK delivery shape
  (in-process Rust trait vs. out-of-process sidecar) open, with
  in-process Rust trait as the recommendation. The first release
  ships first-party adapters plus the \*\*generic REST/OpenAPI
  adapter\*\* as a first-class adapter — that is the third-party
  escape hatch in v1: any REST API described by OpenAPI can be
  connected without a custom adapter build.
- **Trade-offs:** deferring custom adapters keeps the first
  release's support surface to adapters Molecule itself can test
  and fix, but a user with an in-house ITSM has no supported path
  except the generic adapter (which is configuration, not code,
  and cannot cover every platform quirk). Supporting custom
  adapters from day one would need the SDK frozen, versioned,
  and supported before any first-party adapter has proven it.
- **Needed to decide:** user confirms the deferral; if custom
  adapters are wanted in v1, the delivery shape (in-process Rust
  trait vs. sidecar/WASM) must be decided first, as it constrains
  everything the SDK can promise. **Blocks:** Step 8.

- **Decision (2026-12-01, user decision record):** No. First release ships first-party adapters + the generic REST/OpenAPI adapter as the first-class third-party escape hatch. SDK surface is designed now so first-party adapters never depend on internals a custom adapter couldn't use; delivery shape (in-process Rust trait recommended vs sidecar/WASM) is decided only when custom adapters are commissioned post-v1.
**Status:** RESOLVED (decided 2026-12-01).

### S-10 — What Kafka deployment model is required for distributed Molecule environments?

- **Question (spec §22 item 10):** when Molecule runs
  distributed, how is Kafka deployed?
- **Recommended default:** \*\*no Kafka in a standard install; in
  distributed environments Kafka is an operator-managed broker
  that Molecule connects to — Molecule never bundles, installs,
  or operates the broker.\*\* Kafka is a transport, never a workflow
  engine and never storage of record; local SQLite remains
  authoritative, and if Kafka is down local operation continues
  with events accumulating in the outbox (Event-Driven
  Architecture doc §§2, 6). The producer is recommended to live
  in-engine behind a trait so local builds can compile it out
  entirely (feature flag), keeping the default binary Kafka-free
  and lightweight. Topics: one per domain family
  (`molecule.itsm.*.v1`, `molecule.network.events.v1`,
  `molecule.security.events.v1`), keyed by aggregate ID, TLS +
  SASL/ACLs.
- **Trade-offs:** operator-managed Kafka keeps Molecule
  lightweight and puts broker operations (upgrades, retention,
  ACLs) with whoever already runs infrastructure, but it makes
  distributed Molecule depend on an operator capability that a
  single-desktop user does not have. A Molecule-bundled broker
  would be simpler to start but would import a JVM service, its
  resource budget, and its operational burden into a local-first
  desktop product.
- **Needed to decide:** \*\*[NO BASIS in the docs for self-hosted
  vs. managed]\*\* — the docs describe the transport contract, not
  which deployment model the user's environment requires. The user
  (or their operator) must pick self-hosted broker vs. managed
  Kafka service; the Kafka client crate (`rdkafka` vs. a pure-Rust
  client) and in-engine vs. sidecar producer are also still open
  (Event doc §11 items 2–3). (Overlaps former D-09, preserved in
  the appendix.) **Blocks:** Step 5.
- **Decision (2026-12-01, user decision record):** No Kafka in a standard install. In distributed environments Kafka is an operator-managed broker Molecule connects to — never bundled, installed, or operated by Molecule. Kafka is transport only: never workflow engine, never storage of record; SQLite stays authoritative; broker outage → local operation continues, outbox accumulates. Producer lives in-engine behind a trait, feature-flagged so default builds are Kafka-free. Topics `molecule.itsm.*.v1`, `molecule.network.events.v1`, `molecule.security.events.v1`, keyed by aggregate ID, TLS + SASL/ACLs. Self-hosted vs managed is the operator's choice, not Molecule's — Molecule is agnostic and supports both via a broker connection profile.
- **Decision update (2026-12-01):** Kafka adopted + new platform mandate amending this item: event emission is mandatory for every module (AAA, network, ITSM, security, secrets, any future module); every domain operation writes a versioned event to the SQLite outbox in the same transaction as the state change (universal envelope: event type + schema version, aggregate type/ID, actor, timestamp, causation_id/correlation_id, redacted payload — never secrets, never Layer-3 snapshots, attachments by reference only). Step 5 scope grows: universal envelope + schema registry/versioning + per-module emission checklist (existing modules retrofitted) + Kafka producer in-engine behind a trait. Broker pick (self-hosted vs managed) deferred to first connect. See "Decision update (2026-12-01) — Kafka / Laya / Elasticsearch".
- **Deliverable:** Client-crate pick (rdkafka vs pure-Rust) at the Step 5 evaluation note, judged on cross-platform build cost and dependency weight.
**Status:** RESOLVED (decided 2026-12-01).

### S-11 — Which workflow capabilities belong in ITSM versus a later shared workflow phase?

- **Question (spec §22 item 11):** where is the line between
  workflows that ship with ITSM and workflows that wait for a
  later shared workflow phase?
- **Recommended default:** **ITSM phase:** event-condition-action
  rules scoped to ITSM aggregates, as specified in the
  Event-Driven Architecture doc §7 — a stored, versioned condition
  language (field paths, comparisons, AND/OR groups, time-window
  and correlation conditions) with THEN actions that are separate
  domain operations through the engine (assign, notify, create a
  linked task), each emitting its own event with `causation_id`;
  approval-request creation (a workflow creates an approval
  request and stops — approval ≠ execution); deterministic checks
  shipped as rules first (e.g. "change has no rollback plan", "no
  pre-check recorded" — Intelligence Architecture doc §7.2).
  **Later shared phase:** cross-module workflows (AAA, network,
  ITSM in one rule), scheduled/time-based triggers, multi-step
  human-task orchestration, and any workflow that executes device
  changes (those always go through approval → execution →
  verification, never through a workflow's own authority —
  Event doc §7.3). Kafka stays a transport in both phases; it is
  never the workflow engine.
- **Trade-offs:** a narrow ITSM workflow set ships sooner and is
  testable against ITSM events alone, but users will quickly ask
  for a rule that spans modules ("on critical incident, freeze
  the change queue and notify the network on-call") and find it
  absent. Drawing the line late risks building a second workflow
  engine; drawing it early risks building the shared engine
  before any module has proven the ITSM one.
- **Needed to decide:** **[PARTIAL BASIS]** — the docs describe
  ITSM workflow mechanics in detail but never draw the
  ITSM-vs-shared boundary explicitly. The user confirms the line
  above (or moves capabilities across it); the workflow
  service-identity/authorization model and max chain depth are
  separately open (Event doc §11 item 7). **Blocks:** Step 5
  (event architecture) and Step 12 (shared workflows, if any).

- **Decision (2026-12-01, user decision record):** ITSM phase ships: ECA rules scoped to ITSM aggregates (stored, versioned condition language per Event doc §7); THEN actions as separate engine domain operations, each emitting its own event with causation_id; approval-request creation only (approval ≠ execution); deterministic checks shipped as rules first. Later shared phase: cross-module rules, scheduled/time triggers, multi-step human-task orchestration, and anything executing device changes (always approval → execution → verification). Kafka is never the workflow engine in either phase.
- **Decision update (2026-12-01):** Amended by the Kafka mandate: workflows trigger on **events** via the in-engine ECA rules engine; Kafka is transport only, never the workflow engine. Event emission is now mandatory for every module, so cross-module rules in the later shared phase need no re-instrumentation. See "Decision update (2026-12-01) — Kafka / Laya / Elasticsearch".
- **Deliverable:** Workflow service-identity/authorization model and a numeric max chain depth (enforcement is decided; the number is set) in the Step 5 design note.
**Status:** RESOLVED (decided 2026-12-01).

### S-12 — What retention policy applies to original external payloads?

- **Question (spec §22 item 12):** how long are the original
  external payloads (Layer 3 source snapshots) kept?
- **Recommended default:** \*\*snapshots inherit the source
  record's retention class; they are not kept longer than the
  record, and they are deleted/tombstoned with it.\*\* The
  normalization doc's standing rules: Layer 3 snapshots are
  immutable (re-fetch creates a new version, never overwrites),
  access-controlled like secrets (never emitted in events, never
  logged), "subject to the same retention/redaction policy as the
  record", and "personal data in snapshots follows the record's
  retention policy; snapshots are not exempt from deletion
  (tombstoning applies to all three layers)" (Normalization doc
  §§2, 8). Rejected records keep a snapshot only if policy allows
  (Normalization doc §7); auth-failure payloads are not retained
  beyond the audit entry.
- **Trade-offs:** inheriting record retention keeps one policy to
  reason about and guarantees a deleted record leaves no verbatim
  payload behind — but it also destroys the audit evidence of
  what the source said, exactly when a dispute about a deleted
  record arises. A longer snapshot retention preserves evidence
  but keeps personal data (and possibly embedded secrets) longer
  than the record itself, which needs its own justification.
- **Needed to decide:** \*\*[NO BASIS in the docs for a numeric
  duration]\*\* — no doc states a snapshot retention number; the
  30-day outbox / 90-day DLQ figures in the Event doc §5.6 are
  outbox/DLQ retention, not snapshot retention, and must not be
  quoted as such. What is needed: the per-class retention table
  (which is itself former D-21, preserved in the appendix) to
  state snapshot retention per record class, and a decision on
  whether any class keeps snapshots after record deletion.
  **Blocks:** Steps 2, 6.
- **Decision (2026-12-01, user decision record):** Snapshots inherit the source record's retention class; never kept longer than the record; deleted/tombstoned with it across all three layers. Immutable (re-fetch = new version). Access-controlled like secrets; never in events or logs. Rejected records keep a snapshot only if policy allows; auth-failure payloads not retained beyond the audit entry. No class keeps snapshots after record deletion. The 30-day outbox / 90-day DLQ figures are not snapshot retention and are never quoted as such. Numeric durations follow the D-21 policy decided below — with no-auto-deletion as the default, snapshots persist until the record's explicit, audited deletion; numeric per-class durations exist only if the user opts into retention classes (Step 1 policy table).
**Status:** RESOLVED (decided 2026-12-01).

### S-13 — Should Laya be an optional bundled provider, a separately installed provider or a separately managed local service?

- **Question (spec §22 item 13):** how is Laya delivered — bundled
  with Molecule, installed separately, or run as a local service
  the operator manages?
- **Recommended default:** \*\*optional bundled provider, using the
  direct Rust/ONNX path — and only that path, in the first
  instance.\*\* The Laya dossier's §13 assessment and §10
  recommendation: Option A (direct Rust integration via
  `laya-onnx`, classic checkpoints, in-process on ONNX Runtime)
  is "recommended as the primary (and only initially-shipped)
  path" — the only option satisfying "no mandatory Python" and
  "in-process Rust" simultaneously, disabled by default, one
  checkpoint at a time. Option B (isolated local Python inference
  service, sidecar process) is "a second, opt-in phase only" —
  that is the separately-installed-provider shape, for users who
  explicitly enable intelligence and accept the Python sidecar.
  Option C (controlled local HTTP service, `laya-serve`) is "not
  recommended as the primary design" — keep it only as a fallback
  for consuming a `laya-serve` an operator already runs for other
  tools, treated as an untrusted external service. Option D
  (PyO3) is "not justified. Do not pursue."
- **Trade-offs:** bundling Option A keeps the install single-artifact
  and Python-free at runtime, but ships a \~0.6–1.7 GB model
  directory and an in-process native library (a native crash can
  crash the engine process — mitigated by a dedicated thread,
  time-boxing, and treating every failure as "Laya unavailable").
  A separately installed Python sidecar isolates faults best but
  is the worst packaging story (Python 3.10+ venv + PyTorch +
  checkpoint download) and conflicts with the lightweight
  posture unless it is a clearly-separated optional add-on. A
  separately managed HTTP service reuses upstream's server but
  has the largest surface (a port, an API key, upstream's own
  warning when listening beyond loopback without one).
- **Needed to decide:** user picks the delivery shape (bundled
  Option A first is the recommendation; B as a later phase; C
  only as consume-existing); the `laya-onnx` crates.io status and
  ORT version pin must be re-checked at implementation time
  (Laya dossier §14 D2). **Blocks:** Steps 9–10.

- **Decision (2026-12-01, user decision record):** Optional bundled provider, Option A only (direct Rust via laya-onnx, classic checkpoints, in-process ONNX Runtime), disabled by default, one checkpoint at a time, dedicated thread + time-boxing, every failure treated as “Laya unavailable.” Option B (Python sidecar) = later opt-in phase only. Option C (laya-serve) = consume-existing only, treated as untrusted external service. Option D (PyO3) not pursued.
- **Decision update (2026-12-01):** Laya adoption **confirmed** — bundled Option A, one resident checkpoint, similar-incident suggestions first (S-14), local-only inference (D-08). New-incident events from the universal stream may trigger suggestion generation (suggestions only). Checkpoint pick stays at the Step 9 evaluation note.
- **Condition (reopen trigger):** Re-check laya-onnx crates.io status and the ORT pin at implementation time (dossier §14 D2).
**Status:** RESOLVED (decided 2026-12-01).

### S-14 — Which Laya decision use case should be the first evaluated prototype?

- **Question (spec §22 item 14):** which decision use case does
  the first Laya prototype serve?
- **Recommended default:** \*\*similar-incident / duplicate-and-
  related suggestions first.\*\* It is the lowest blast radius of
  the ITSM use cases in the Intelligence Architecture doc §7.2 —
  read-only recommendations (candidate duplicates and related
  incidents/problems with shared evidence), never auto-merge —
  and the same "start with the lowest blast radius" reasoning
  already recommended it in former D-11. Change-risk assessment
  only after the first use case passes evaluation: it is the
  highest-risk ITSM use case (Intelligence Architecture doc §7.4)
  and ships only with sufficient historical data, a held-out
  evaluation meeting pre-agreed thresholds, and demonstrated
  calibration/abstention. Triage classification (incident/request
  category from title/description) is the candidate second use
  case. The prototype runs on a controlled sample dataset and only
  after architecture approval, and is not wired into production
  routing until a second explicit approval informed by its
  evaluation (ML Evaluation doc §10).
- **Trade-offs:** starting small proves the harness (provider,
  calibration, evaluation gate) with the least harm if it is
  wrong; starting with the riskiest use case (change risk) would
  prove more but fails harder — a wrong "low risk" can green-light
  a bad change. The cost of starting small is that the most
  valuable use case arrives last.
- **Needed to decide:** user picks the use-case order; per-use-case
  evaluation thresholds (including false-positive rate) to be set
  in Step 9, not guessed now (ML Evaluation doc §8 gate).
  (Overlaps former D-11, preserved in the appendix.)
  **Blocks:** Steps 9–10.
- **Decision (2026-12-01, user decision record):** Similar-incident / duplicate-and-related suggestions first — read-only recommendations with shared evidence, never auto-merge. Second: triage classification. Change-risk assessment last, gated on sufficient historical data, held-out evaluation meeting pre-agreed thresholds, and demonstrated calibration/abstention. Prototype runs on a controlled sample dataset after architecture approval; production wiring requires a second explicit approval informed by evaluation. Absorbs D-11.
- **Decision update (2026-12-01):** First use case **confirmed** — similar-incident / duplicate-and-related suggestions, read-only, never auto-merge, evaluation-gated. New-incident events from the universal stream can trigger suggestion generation automatically (suggestions only).
- **Deliverable:** Per-use-case thresholds (incl. false-positive rate) set in Step 9 — not guessed now.
**Status:** RESOLVED (decided 2026-12-01).

### S-15 — Should local ML inference be supported without Python installed?

- **Question (spec §22 item 15):** can Molecule run local ML
  inference on a machine with no Python?
- **Recommended default:** \*\*Yes — via the Rust + ONNX Runtime
  path, which is Python-free at runtime.\*\* The Elasticsearch
  doc §8.1 verdict: "local inference without Python installed is
  feasible. The serving path is Rust + ONNX Runtime (+ tokenizer).
  Python is needed only *before* runtime, to export a model to
  ONNX" (the Laya one-time export, `tools/export_onnx.py`, needs
  Python/PyTorch at export/build time, not at runtime — Laya
  dossier §§0, 5). The Intelligence Architecture doc §8.4 reaches
  the same conclusion. The Python sidecar path (Laya Option B)
  does need Python — but it is opt-in and separate, never the
  shipped default.
- **Trade-offs:** the Python-free path covers the classic Laya
  checkpoints only — no vega engine, no multimodal input, no
  `Learner` (Laya dossier §5.3). Getting the full Python feature
  set without Python installed is not possible; the choice is
  between classic-checkpoints-without-Python and
  full-features-with-Python.
- **Needed to decide:** user confirms Python-free inference as a
  requirement for the shipped path (rather than merely a nice
  property); the `ort` crate pin (2.0.0-rc.15, pin exactly — no
  stable 2.0 release exists) and the ONNX Runtime version it
  downloads must be recorded next to the Laya version and
  checkpoint revision. **Blocks:** Steps 9–10.

- **Decision (2026-12-01, user decision record):** Yes — Python-free runtime is a requirement for the shipped path, via Rust + ONNX Runtime + tokenizer. Python exists only at export/build time (one-time ONNX export). The Python sidecar (Option B) is opt-in, separate, never the shipped default; full vega/multimodal/Learner features are explicitly out of scope for the Python-free path.
- **Deliverable:** Record exact pins next to each other at implementation: ort crate (2.0.0-rc.15 at decision time — pin exactly, re-verify), downloaded ONNX Runtime version, Laya version, checkpoint revision.
**Status:** RESOLVED (decided 2026-12-01).

### S-16 — Which model formats and runtimes are acceptable?

- **Question (spec §22 item 16):** which model formats may
  Molecule load, and on which runtimes?
- **Recommended default:** \*\*ONNX (`.onnx`) on ONNX Runtime via
  the `ort` crate — the primary and only initially-accepted
  format/runtime\*\* (Elasticsearch doc §8.2). `safetensors` is
  acceptable as a *source* artifact (the format checkpoints ship
  in — Laya dossier §8.3), converted to ONNX once at build/export
  time; it is not loaded directly by the engine unless a pure-Rust
  loader is adopted. **Not accepted:** GGUF / llama.cpp formats
  (a different runtime family; do not introduce a second inference
  runtime) and PyTorch checkpoints (`.pt` / `.bin`) at runtime
  (they require PyTorch/Python — export to ONNX at build time
  instead). Hugging Face `candle` (pure Rust, no C++ runtime) is
  the documented fallback if the C++ dependency becomes a problem
  — "do not adopt both; pick `ort` first, keep candle as the
  documented fallback" (Elasticsearch doc §8.2). Community ONNX
  exports use opset 18; pin the opset the pinned `ort`/ONNX
  Runtime supports and verify parity.
- **Trade-offs:** one format and one runtime keeps the inference
  surface small, testable, and Python-free; it also means any
  model that cannot be exported to ONNX (notably the vega engine —
  no evidence the Rust SDK supports it) cannot run in Molecule
  without the Python sidecar.
- **Needed to decide:** the `ort` RC pin + ONNX Runtime version +
  supply-chain choice (default `download-binaries` fetches a
  precompiled runtime from a third-party CDN at build time;
  alternatives are vendored `load-dynamic` or build-from-source —
  Elasticsearch doc §8.1) and the opset pin; user confirms the
  ONNX-only rule. **Blocks:** Steps 9–10.
- **Decision (2026-12-01, user decision record):** ONNX (.onnx) on ONNX Runtime via ort — the only accepted format/runtime initially. safetensors accepted as a source artifact, converted once at build/export. Not accepted at runtime: GGUF/llama.cpp (no second inference runtime), .pt/.bin (export instead). candle is the documented fallback only — not adopted alongside ort. Opset 18 pinned subject to verification against the pinned ORT + parity tests. Supply chain: the default CDN download-binaries fetch is not acceptable for shipped builds — use vendored load-dynamic or build-from-source; mechanism chosen at implementation with supply-chain review.
**Status:** RESOLVED (decided 2026-12-01).

### S-17 — Should Elasticsearch be a separately managed external service or an optional local deployment?

- **Question (spec §22 item 17):** how is Elasticsearch provided
  — a service the operator runs, or a local deployment Molecule
  offers?
- **Recommended default:** \*\*separately managed external service
  first; optional local deployment second; never bundled as a
  mandatory or default-on component.\*\* That is the Elasticsearch
  doc §7.9 recommendation (Model A first, Model B second): Model A
  — the operator runs ES themselves (own host, Docker host, or
  Elastic Cloud) and gives Molecule a URL + credential; cleanest
  licence position, no installer weight, ES can live on a
  different host with real resources. Model B — Molecule offers a
  one-command optional setup (pinned official Docker image,
  single node, loopback-only, dedicated data volume, 4 GiB
  default budget) that the user explicitly enables; disabled by
  default, never part of the default install. The SQLite FTS5
  provider stays the default in both cases, and the ES provider
  degrades cleanly to FTS5 when ES is down (never serve stale ES
  results as current). Elastic Cloud (Model D) is not recommended
  as a Molecule-endorsed path (paid; sends ITSM text to a third
  party). OpenSearch (Apache 2.0) should be evaluated as the
  permissively-licensed alternative before any bundling commitment
  (Elasticsearch doc §9 D1).
- **Trade-offs:** external-first keeps Molecule lightweight and
  avoids the ELv2 redistribution question, but asks the operator
  to run ES; local-Docker-second is simpler on one machine but
  imports a Docker dependency Molecule does not otherwise have
  and a \~2–4 GiB RAM cost.
- **Needed to decide:** user confirms the A-first/B-second order
  (the dossier notes the coordinator may reverse it if target
  users cannot run ES themselves); licence review sign-off before
  any bundling. **Blocks:** Steps 6, 11.
- **Decision (2026-12-01, user decision record):** Model A first (operator-managed external ES: URL + credential), Model B second (optional one-command local setup: pinned official Docker image, single node, loopback-only, dedicated volume, 4 GiB default budget, explicit enable, never default-on). FTS5 remains the default provider in all cases; ES outage → visible degrade to FTS5, never stale-as-current. Elastic Cloud not endorsed. OpenSearch evaluation and licence sign-off are prerequisites before any bundling commitment. Absorbs D-10 fallback rule.
- **Decision update (2026-12-01):** **Deployment model CONFIRMED: Model B first** (one-command local: pinned official Docker image, single node, loopback-only, dedicated volume, 4 GiB default budget, explicit enable, never default-on); Model A remains supported as the alternative. The A-first order in the 2026-12-01 decision is reversed for this deployment because the user's stated goal is "search that just works" — the dossier allows reversing the order when users won't run ES themselves. **Bundling gate still applies before B ships: licence sign-off + OpenSearch evaluation.** Scope is platform-wide "search anything" (see S-19 update). ES Model B vs A is no longer pending — confirmed 2026-12-01.
**Status:** RESOLVED (decided 2026-12-01).

### S-18 — What maximum resource budget should optional Elasticsearch and ML services use?

- **Question (spec §22 item 18):** what is the resource ceiling
  for the optional Elasticsearch and ML services?
- **Recommended default:** \*\*Elasticsearch local deployment:
  4 GiB container (2 GiB heap) by default\*\* — the "recommended
  local default" in the Elasticsearch doc §4.2, with 2 GiB
  container / 1 GiB heap as the floor ("a floor, not a
  recommendation") and 8 GiB / 4 GiB heap only as an opt-in for a
  large corpus; never below 1 GiB container and never heap above
  50% of the container. \*\*ML inference: one resident checkpoint
  only\*\* (`max_loaded=1` equivalent) — a classic Laya checkpoint
  is \~0.6–0.8 GB fp16 weights (ONNX fp32 exports 1.3–1.7 GB per
  graph — Laya dossier §8.3) plus ONNX Runtime overhead
  (\~+22 MB binary impact in one measured case; peak RSS is
  dominated by the model + activations — Elasticsearch doc §8.1).
  Combined, the optional services must leave room for the Electron
  app + Rust engine + SQLite on top: on an 8 GB host a 4 GiB ES
  container plus the rest of Molecule is already tight, which is
  itself the strongest argument for keeping ES off by default.
- **Trade-offs:** a generous budget makes search and inference
  comfortable but can starve the core product on a modest host;
  a tight budget keeps Molecule light but means slow cold starts
  and GC pressure (ES) or checkpoint reload cost (ML, one
  resident at a time).
- **Needed to decide:** **[NO MEASURED BASIS]** — every figure
  above is a Molecule estimate, not a vendor spec (Elastic
  publishes no universal production RAM/CPU minimum; Laya
  publishes no inference RAM minimum), and the docs require
  measurement before any figure is promised to users
  (Elasticsearch doc §9 D4). What is needed: cold-start, RSS,
  and index-size measurements on a representative corpus and
  host, then the ceilings above confirmed or revised. Do not
  publish the 2/4 GiB figures as guarantees until measured.
  **Blocks:** Steps 6, 9–11.
- **Decision (2026-12-01, user decision record):** Provisional working ceilings, not guarantees: ES local: 4 GiB container / 2 GiB heap default; 2 GiB / 1 GiB floor; 8 GiB / 4 GiB opt-in for large corpus; never below 1 GiB container; heap never above 50% of container. ML: one resident checkpoint only (~0.6–0.8 GB fp16 weights; ONNX fp32 exports 1.3–1.7 GB per graph; RSS dominated by model + activations). Optional services must leave room for Electron + engine + SQLite; ES stays off by default.
- **Condition (reopen trigger):** [NO MEASURED BASIS] — cold-start, RSS, and index-size measurements on a representative corpus/host are required before any figure is published to users; ceilings confirmed or revised then.
**Status:** RESOLVED–CONDITIONAL (decided 2026-12-01; reopens only on the named trigger).

### S-19 — Which search data classes may be indexed by default?

- **Question (spec §22 item 19):** which classes of data go into
  the search index by default?
- **Recommended default:** \*\*index by default the classes in the
  Search Provider Architecture doc §8:\*\* incidents, changes,
  problems, requests, CMDB/CIs, and knowledge (full text +
  filters; knowledge is "the highest-value class"); users
  (display name, username — directory-style search, no credential
  fields); devices/clients (hostname, address, client name); audit
  on action/actor/record reference only (never on payloads that
  might contain sensitive data); secrets by **metadata only**
  (name, description, references — never secret values). Indexing
  is allow-list-only per record type (Search Security doc §4.1):
  fields not on the mapping's allow-list are not indexed, and a
  new field is unsearchable until its mapping is reviewed and
  versioned. **Never indexed, by default or otherwise:** secret
  values, tokens, passwords, private keys, TOTP seeds, recovery
  codes, session tokens, and credential material pasted into any
  record (redacted at indexing; redaction is fail-closed — if it
  fails, the document is not indexed).
- **Trade-offs:** indexing the full §8 set makes search genuinely
  useful from day one, but every class indexed is a class whose
  permission enforcement must be correct (three-layer enforcement:
  index carries authorization metadata, queries are
  permission-aware, snippets are built from the re-fetched
  permitted record — Search Security doc §5). Indexing fewer
  classes by default is safer but makes search feel incomplete
  until an admin enables more.
- **Needed to decide:** user confirms the per-class default
  (on/off per class, not just the class list — the list is
  grounded in §8, the on/off default per class is the decision);
  the exact per-type field mappings are specified at
  implementation time with the module owners. **Blocks:** Step 6.

- **Decision (2026-12-01, user decision record):** Default ON per class: incidents, changes, problems, requests, CMDB/CIs, knowledge (full text + filters); users (display name, username only); devices/clients (hostname, address, client name); audit (action/actor/record reference only, never payloads); secrets (metadata only: name, description, references). Allow-list-only per record type; new fields unsearchable until mapping reviewed and versioned. Never indexed: secret values, tokens, passwords, private keys, TOTP seeds, recovery codes, session tokens, credential material pasted anywhere — redaction is fail-closed (failure → document not indexed). Three-layer permission enforcement (index authz metadata, permission-aware queries, snippets from re-fetched permitted record).
- **Decision update (2026-12-01):** S-19 **confirmed and extended to platform-wide scope** ("search anything"): all §8 classes ON by default, and every module's records become searchable through reviewed, versioned, allow-list field mappings; new module or new field = mapping review before indexing, never drift. One search box across all record types, ranked cross-type results, snippets, filters, typo-tolerant matching; index kept fresh by the event stream (event-driven indexing). Hard limits unchanged: secrets/tokens/passwords/keys never indexed, redaction fail-closed; results permission-aware; audit on action/actor/reference only; ES down → visible degrade to FTS5 (D-10).
- **Deliverable:** Exact per-type field mappings with module owners at implementation.
**Status:** RESOLVED (decided 2026-12-01).

### S-20 — What data may be used for model training and evaluation?

- **Question (spec §22 item 20):** which data may be used to train
  and evaluate models?
- **Recommended default:** \*\*only redacted, explicitly approved,
  labelled Molecule data — and only through the dataset rules in
  the ML Evaluation and Governance docs.\*\* Concretely: training,
  calibration, and held-out sets are three disjoint datasets per
  use case, versioned, with provenance (source, time range,
  inclusion/exclusion criteria, labelling method) — Evaluation
  doc §4. Allowed: incident/request title + description and other
  allow-listed features named on the model card (Governance doc
  §8: data minimisation — models receive only the features their
  card allow-lists; raw record text only where the card justifies
  it). Synthetic data may supplement, never replace, real held-out
  data for rare classes, with proportion and generation method
  recorded. **Never allowed:** secrets, tokens, passwords, or
  private keys in any dataset (dataset construction passes through
  the same redaction as search indexing; a dataset containing a
  secret is a data incident — quarantine, delete affected copies,
  audit it); raw audit payloads; unredacted personal data. Training
  on production data requires explicit approval naming the data
  class and the purpose (Governance doc §3.2). `human_confirmed`
  findings become training labels only via the explicit
  dataset-curation step, never automatically (Governance doc §4,
  unresolved — default recommendation: curation only). The first
  prototype uses a controlled sample dataset with no production
  secrets or unredacted personal data (Evaluation doc §10).
- **Trade-offs:** a narrow, approved, redacted data diet is
  trustworthy but small — Molecule deployments are small, so
  held-out sets will be small and confidence intervals wide
  (Evaluation doc §4 assumption), and below the per-use-case
  minimum the honest outcome is "insufficient data", not a model
  trained on hope. A broader diet (all production text) would
  train faster but would leak secrets and personal data into
  model artifacts and break the local-first privacy posture.
- **Needed to decide:** user approves, per use case, the data
  classes and purpose (production-data training approval names
  both); the controlled sample dataset's contents and source
  (Evaluation doc §11 item 4 — still open); per-use-case dataset
  minimum sizes. **BLOCKS STEP 1** (architectural: it constrains
  what the intelligence track may ever touch).
- **Decision (2026-12-01, user decision record):** Only redacted, explicitly approved, labelled Molecule data, through the ML Evaluation/Governance rules: three disjoint versioned datasets per use case (train/calibration/held-out) with provenance; model-card feature allow-list (data minimisation); synthetic data supplements, never replaces, real held-out data (proportion + method recorded). Never: secrets/tokens/passwords/keys in any dataset (secret found = data incident: quarantine, delete copies, audit); raw audit payloads; unredacted personal data. Production-data training requires explicit approval naming data class and purpose. human_confirmed findings become labels only via explicit curation, never automatically. First prototype uses a controlled sample dataset with no production secrets or unredacted PII; below per-use-case minimum the outcome is “insufficient data,” not a trained model.
- **Deliverable:** Per-use-case data-class/purpose approvals and sample-dataset contents/source at Steps 9–10 (Evaluation doc §11 item 4); per-use-case minimum sizes at Step 9.
**Status:** RESOLVED (decided 2026-12-01).

## Summary table — Part A (§22)

| # | Decision | Blocks | Status |
| --- | --- | --- | --- |
| S-01 | Default ownership per aggregate | Step 1 | Resolved |
| S-02 | Manual review vs trusted auto-import | Steps 7–8 | Resolved |
| S-03 | Fields external systems may update | Steps 7–8 | Resolved |
| S-04 | Default conflict policy | Steps 7–8 | Resolved |
| S-05 | Attachments: copy / reference / configurable | Steps 7–8 | Resolved |
| S-06 | BMC Helix profiles required first | Step 8 | Resolved–Conditional |
| S-07 | Jira Cloud / Data Center / both | Step 8 | Resolved–Conditional |
| S-08 | Minimum API versions | Step 8 | Resolved |
| S-09 | Custom third-party adapters in v1 | Step 8 | Resolved |
| S-10 | Kafka deployment model (distributed) | Step 5 | Resolved |
| S-11 | Workflow capabilities: ITSM vs shared phase | Steps 5, 12 | Resolved |
| S-12 | Retention of original external payloads | Steps 2, 6 | Resolved |
| S-13 | Laya delivery shape | Steps 9–10 | Resolved |
| S-14 | First Laya use case (prototype) | Steps 9–10 | Resolved |
| S-15 | Local ML inference without Python | Steps 9–10 | Resolved |
| S-16 | Acceptable model formats / runtimes | Steps 9–10 | Resolved |
| S-17 | Elasticsearch: external vs local | Steps 6, 11 | Resolved |
| S-18 | Resource budget (ES + ML) | Steps 6, 9–11 | Resolved–Conditional |
| S-19 | Search data classes indexed by default | Step 6 | Resolved |
| S-20 | Data usable for training / evaluation | Step 1 | Resolved |

All 20 Part A items are now decided (17 RESOLVED, 3 RESOLVED–CONDITIONAL) — see the Decision Record (2026-12-01) section at the end of this document.

---

## Part B — Appendix: additional decisions raised during architecture (not §22)

The items below are the previous version's D-01–D-22, preserved in
full. They are **not** spec §22 items: they were reconstructed from
the topics the commissioning brief assigned to §22 and to
§§14/18–21, and their numbering is this track's. Where one overlaps
a §22 item, the overlap is noted on the item and the §22 item in
Part A is the authoritative home for that question — the appendix
entry is kept so its reasoning is not lost, not as a second copy of
the decision. The roadmap's cross-references to D-01, D-05, D-06,
D-09, and D-11 still resolve here.

## D-01 — ITSM permission set (new engine permissions)

- **Question:** which new permissions (e.g. `itsm.incident:write`,
  `itsm.change:approve`, `itsm.cmdb:write`, `integration:admin`,
  `search:admin`, `ml:configure`) are added, and how do they map
  to Admin / Operator / Read-Only / Approver and any new roles?
- **Recommended default:** minimal additive set mirroring the 13
  existing permissions; Read-Only gets read-only ITSM; Operator
  gets incident/change write + apply-request, no approvals, no
  integration admin; Approver gets `itsm.change:approve` only.
- **Trade-offs:** fine-grained permissions are safer but multiply
  test matrix (each operation × each role); coarse permissions are
  simpler but risk over-privilege.
- **Needed to decide:** Step 1 permission-design note listing every
  ITSM operation × role; user confirms the matrix.
- **Blocks:** Step 2.
- **Decision (2026-12-01, user decision record):** Minimal additive set mirroring the existing 13 permissions. Read-Only: read-only ITSM. Operator: incident/change write + apply-request; no approvals, no integration admin. Approver: `itsm.change:approve` only. Admin: all, incl. `integration:admin`, `search:admin`, `ml:configure`.
- **Deliverable:** Step 1 permission-design note listing every ITSM operation × role.
**Status:** RESOLVED (decided 2026-12-01).

## D-02 — Unify ITSM approvals with AAA approvals?

- **Question:** one approvals list (AAA + ITSM) or two separate
  lists (existing AAA Approvals UI-23 untouched, new ITSM list)?
- **Recommended default:** separate lists. The two kinds have
  different separation-of-duties rules and different audit
  semantics; merging risks confusing them.
- **Trade-offs:** separate = clearer, but two queues to watch;
  unified = one queue, but needs a kind discriminator everywhere
  (filters, permissions, audit) and a migration of the AAA screen.
- **Needed to decide:** user pick; if unified, a Step 1 design
  note on the merged model.
- **Blocks:** Step 3 UI design.
- **Decision (2026-12-01, user decision record):** Separate lists. AAA Approvals UI-23 untouched; new ITSM approvals list. Different separation-of-duties and audit semantics; no kind discriminator migration.
**Status:** RESOLVED (decided 2026-12-01).

## D-03 — ITSM dashboard widgets & saved views

- **Question:** which dashboard widgets ship (Step 2), and are
  saved views per-user only, shareable, or both — and where are
  they stored?
- **Recommended default:** the widget set in the UI/UX spec §3;
  saved views per-user, stored via the engine (never renderer
  localStorage), sharing deferred.
- **Trade-offs:** sharing needs a sharing/permission model;
  per-user-only is simpler but less useful for teams.
- **Needed to decide:** user pick on widget set + sharing.
- **Blocks:** Step 2 dashboard build.
- **Decision (2026-12-01, user decision record):** Ship the widget set in UI/UX spec §3. Saved views per-user only, stored via the engine (never renderer localStorage). Sharing deferred until a sharing/permission model exists.
**Status:** RESOLVED (decided 2026-12-01).

## D-04 — CMDB scope & relationship visualisation

- **Question:** which CI types and relationship types are in
  scope for Step 4, and is the CMDB browser list-first or does it
  get a visual relationship graph?
- **Recommended default:** bounded CI set (device, server,
  service, network, application — to be confirmed in Step 1);
  list-first browser; graph deferred until list UX is proven.
- **Trade-offs:** a graph is impressive but expensive and
  hard to make accessible; list-first is testable and keyboard-
  friendly.
- **Needed to decide:** Step 1 CMDB scope note; user confirms
  CI/relationship list.
- **Blocks:** Step 4.
- **Decision (2026-12-01, user decision record):** Bounded CI set confirmed: device, server, service, network, application. List-first browser; relationship graph deferred until list UX is proven. Minimal starting relationship set: depends-on, hosted-on, connected-to, member-of — finalized in the Step 1 CMDB scope note.
**Status:** RESOLVED (decided 2026-12-01).

## D-05 — Separation-of-duties rules for ITSM

- **Question:** beyond "requester cannot approve own change",
  is there also "approver cannot execute own approved change",
  and are there quorum rules (e.g. two approvers for high-risk
  changes)?
- **Recommended default:** requester≠approver (engine-enforced,
  as in AAA); approver≠executor for high-risk changes only;
  quorum deferred.
- **Trade-offs:** stricter rules are safer but can deadlock a
  small team (cf. Phase D A-D1 sole-admin hazard — any rule must
  be checked against "can this leave zero eligible approvers?").
- **Needed to decide:** user pick; Step 1 rule table incl. the
  zero-eligible-approver check.
- **Blocks:** Step 3.
- **Decision (2026-12-01, user decision record):** requester ≠ approver, always, engine-enforced (as in AAA). approver ≠ executor for high-risk changes only. Quorum deferred. Every rule must pass the zero-eligible-approver check (sole-admin hazard) in the Step 1 rule table.
**Status:** RESOLVED (decided 2026-12-01).

## D-06 — ITSM data model & custom fields

- **Question:** fixed schema vs custom fields; if custom fields,
  which types, who can define them, and how do definition changes
  migrate existing values?
- **Recommended default:** fixed core schema + typed custom
  fields (text/number/date/enum/boolean), definable by Admins
  only; definition changes preserve old values (migration is
  explicit, never silent).
- **Trade-offs:** custom fields add flexibility and a migration
  burden; fixed-only is simpler but may not fit real ITSM data.
- **Needed to decide:** Step 1 data-model design; user confirms
  custom-field scope.
- **Blocks:** Step 2. **BLOCKS STEP 1** (model constrains all
  later steps).
- **Decision (2026-12-01, user decision record):** Fixed core schema + typed custom fields (text/number/date/enum/boolean), definable by Admins only; definition changes preserve old values — migration is explicit, never silent.
- **Deliverable:** Step 1 data-model design note.
**Status:** RESOLVED (decided 2026-12-01).

## D-07 — Decision Intelligence nav placement

- **Question:** is Decision Intelligence its own top-level nav
  section, or a subsection of Intelligence & Search?
- **Recommended default:** subsection of Intelligence & Search
  until it has enough screens to justify its own section
  (keeps nav short; revisit at Step 12).
- **Trade-offs:** own section is more discoverable; subsection
  is less clutter for a feature that starts as one queue.
- **Needed to decide:** user pick (low-stakes; reversible).
- **Blocks:** Step 9 UI design.
- **Decision (2026-12-01, user decision record):** Subsection of Intelligence & Search until screen count justifies its own section; revisit at Step 12. Low-stakes, reversible.
**Status:** RESOLVED (decided 2026-12-01).

## D-08 — Cloud transmission for ML inference

- **Question:** may record content ever be sent to a cloud ML
  provider, and if so under what opt-in, approval, and indicator?
- **Recommended default:** local-only inference by default;
  cloud requires explicit per-provider Admin opt-in + a visible
  "cloud inference active" indicator + per-call field exclusion.
  (Security doc §9, rule 11.)
- **Trade-offs:** cloud models may be more capable; but any
  cloud transmission is a data-exfiltration surface and a
  compliance question the user must own.
- **Needed to decide:** user pick; if cloud is ever allowed, the
  provider(s) and the exact data classes permitted.
- **Blocks:** Steps 9–10. **BLOCKS STEP 1** (architectural).

- **Decision (2026-12-01, user decision record):** Local-only inference by default. Cloud requires explicit per-provider Admin opt-in + visible “cloud inference active” indicator + per-call field exclusion (Security doc §9 rule 11). No cloud provider is approved at present — the allow-list starts empty. Any future provider needs its own approval naming exact permitted data classes.
**Status:** RESOLVED (decided 2026-12-01).
- **Overlap note:** touches S-20 (what data may be used for
  training/evaluation) and S-15 (local inference), but asks a
  distinct question — cloud transmission — that no §22 item
  covers. Kept as its own item.

## D-09 — Kafka: adopt, and as what?

- **Question:** is Kafka adopted at all, and if so as an
  optional transport alongside the SQLite outbox, or as the
  default event backbone?
- **Recommended default:** SQLite outbox is the default and the
  only behaviour in a standard install; Kafka is an optional,
  opt-in transport for multi-instance deployments, evaluated
  in Step 5.
- **Trade-offs:** Kafka adds a broker to a local-first product
  (operational burden, new dependency needing approval); the
  outbox alone cannot serve multi-instance fan-out.
- **Needed to decide:** user pick; Step 5 evaluation note.
- **Blocks:** Step 5.
- **Decision (2026-12-01, user decision record):** SQLite outbox is the default and the only behaviour in a standard install. Kafka is an optional, opt-in transport for multi-instance deployments only, never the default backbone. Deployment model per S-10.
- **Decision update (2026-12-01):** **CLOSED by the Kafka mandate** — Kafka is adopted (see S-10 and "Decision update (2026-12-01) — Kafka / Laya / Elasticsearch"): event emission is mandatory for every module; Kafka remains transport only, never the default backbone. Status stays RESOLVED.
**Status:** RESOLVED (decided 2026-12-01).
- **Overlap note:** overlaps S-10 (Kafka deployment model for
  distributed environments). S-10 is the authoritative home for
  the deployment-model question; this item is kept for the
  prior adopt-or-not question, which S-10 assumes answered.

## D-10 — Search default & Elasticsearch fallback

- **Question:** FTS5 is the default (ASSUMPTION from the brief) —
  but what happens when Elasticsearch is configured and then
  goes down: degrade to FTS5, fail honestly, or serve stale ES
  results?
- **Recommended default:** degrade to FTS5 with a visible
  "search degraded — Elasticsearch unavailable" notice; never
  serve stale ES results as current.
- **Trade-offs:** fallback needs both indexes maintained;
  fail-honest is simpler but search goes dark when ES does.
- **Needed to decide:** user pick; Step 6 design note.
- **Blocks:** Steps 6, 11.
- **Decision (2026-12-01, user decision record):** Degrade to FTS5 with a visible “search degraded — Elasticsearch unavailable” notice; never serve stale ES results as current; both indexes maintained while ES is configured. Consistent with S-17.
- **Decision update (2026-12-01):** Fallback rule **confirmed unchanged** and now applies to the platform-wide search scope: ES down → visible degrade to FTS5; never stale results presented as current. The index is kept fresh by the event stream (event-driven indexing).
**Status:** RESOLVED (decided 2026-12-01).
- **Overlap note:** adjacent to S-17 (ES deployment model) and
  S-19 (indexed data classes) but asks a distinct question —
  fallback behaviour when ES is down — that no §22 item covers.

## D-11 — First Laya use case & evaluation thresholds

- **Question:** which use case(s) does the Step 10 prototype
  serve (e.g. similar-incident suggestions, change-risk
  assessment, triage classification), and what per-use-case
  evaluation thresholds (incl. false-positive rate) gate it?
- **Recommended default:** similar-incident suggestions first
  (lowest blast radius — read-only recommendations); change-
  risk assessment only after the first use case passes
  evaluation; thresholds set per use case in Step 9, not guessed
  now.
- **Trade-offs:** starting with the riskiest use case proves
  more but fails harder; starting small proves the harness.
- **Needed to decide:** user pick on use-case order; Step 9
  evaluation-harness design with threshold placeholders.
- **Blocks:** Steps 9–10.
- **Decision (2026-12-01, user decision record):** Merged into S-14: similar-incident suggestions first; thresholds set per use case in Step 9. This entry remains only so roadmap cross-references resolve.
**Status:** RESOLVED (decided 2026-12-01; via merge into S-14).
- **Overlap note:** merged into S-14. S-14 is the authoritative
  home for the first-use-case question; this entry is kept so the
  roadmap's D-11 cross-reference still resolves and the
  threshold-setting point (Step 9) is not lost.

## D-12 — Adapter order (Step 8)

- **Question:** confirm the spec's recommended adapter order
  (1 ServiceNow, 2 BMC Helix, 3 Jira SM, 4 ManageEngine,
  5 Ivanti, 6 Freshservice, 7 OpenText SMAX, 8 SolarWinds),
  or change it?
- **Recommended default:** keep the order as specified.
- **Trade-offs:** order reflects presumed user need/coverage;
  reordering on preference alone wastes the Step 1 research.
- **Needed to decide:** change only with documented technical
  justification AND verified API research.
- **Blocks:** Step 8.
- **Decision (2026-12-01, user decision record):** Keep the spec order: 1 ServiceNow, 2 BMC Helix, 3 Jira SM, 4 ManageEngine, 5 Ivanti, 6 Freshservice, 7 OpenText SMAX, 8 SolarWinds. Changes require documented technical justification and verified API research. (SMAX position held; its build is gated by S-08's version pin.)
**Status:** RESOLVED (decided 2026-12-01).

## D-13 — Webhook listener vs polling-only

- **Question:** does Molecule ever open a local network listener
  for inbound webhooks, or is all provider contact outbound
  (polling) only?
- **Recommended default:** polling/outbound-only by default; a
  listener is opt-in, off by default, and needs its own
  security design (TLS/auth, HMAC verification, rate limits)
  before approval.
- **Trade-offs:** webhooks are fresher and cheaper than polling;
  a listener is the highest-risk new boundary (Security doc B4)
  in a local-first desktop app.
- **Needed to decide:** user pick; if a listener is wanted, a
  Step 7 security design.
- **Blocks:** Step 7. **BLOCKS STEP 1** (architectural).

- **Decision (2026-12-01, user decision record):** Polling/outbound-only by default. A listener is opt-in, off by default, and requires its own Step 7 security design (TLS/auth, HMAC verification, rate limits) before approval. No listener ships in v1 unless explicitly commissioned with that design.
**Status:** RESOLVED (decided 2026-12-01).

## D-14 — TLS pinning for provider endpoints

- **Question:** pin provider certificates, or rely on standard
  CA validation?
- **Recommended default:** standard CA validation, no pinning
  (pinning breaks legitimate provider cert rotation and creates
  outages).
- **Trade-offs:** pinning resists CA compromise; CA validation
  is the industry default and operationally survivable.
- **Needed to decide:** user pick (recommendation is to accept
  the default unless the user has a specific threat in mind).
- **Blocks:** Step 7.
- **Decision (2026-12-01, user decision record):** Standard CA validation, no pinning (pinning breaks legitimate provider cert rotation). Revisit only against a specific stated threat.
**Status:** RESOLVED (decided 2026-12-01).

## D-15 — Providers without webhook signing

- **Question:** for providers that cannot sign webhooks, is
  polling the only integration mode, or is unsigned-webhook
  receipt acceptable with other controls?
- **Recommended default:** polling only. Unsigned inbound events
  are not trustworthy enough to mutate ITSM records.
- **Trade-offs:** polling is slower; unsigned webhooks with IP
  allowlisting + shared-secret query params are weaker controls
  that still admit spoofing.
- **Needed to decide:** user pick; per-provider capability
  table from Step 1 research.
- **Blocks:** Step 7/8.
- **Decision (2026-12-01, user decision record):** Polling only. Unsigned inbound events never mutate ITSM records; IP allowlists and shared-secret query params are not accepted substitutes.
**Status:** RESOLVED (decided 2026-12-01).

## D-16 — Conflict-resolution defaults

- **Question:** which fields (if any) may resolve by
  last-write-wins, and which always require human resolution?
- **Recommended default:** last-write-wins only for explicitly
  declared low-risk fields (e.g. sync timestamps, provider
  metadata); status, approvals, assignments, and all
  approval-bearing fields always require human resolution with
  both versions shown.
- **Trade-offs:** more auto-resolution = fewer interruptions but
  more silent overwrites; human-everything = safe but noisy.
- **Needed to decide:** Step 1 field-classification table;
  user confirms the low-risk list.
- **Blocks:** Steps 7–8.
- **Decision (2026-12-01, user decision record):** Merged into S-04. Low-risk auto-resolving list = sync timestamps and provider metadata only, expressed as ownership-based resolution, never last-write-wins (Sync doc §5 forbids LWW as policy). Status, approvals, assignments, and all approval-bearing fields follow S-04 (owner-wins or human resolution). Note: this supersedes this entry's recommended default, which framed low-risk auto-resolution as last-write-wins — the document's own overlap note already flagged that framing as superseded by Synchronization doc §5.
**Status:** RESOLVED (decided 2026-12-01; via merge into S-04).
- **Overlap note:** merged into S-04. S-04 is the authoritative
  home — and note S-04's recommendation follows the
  Synchronization doc §5 rule that global last-write-wins is
  forbidden, which supersedes this entry's "last-write-wins for
  low-risk fields" framing: any per-field auto-resolution must
  be expressed as ownership-based resolution (S-04), not as
  last-write-wins. This entry is kept to preserve the
  low-risk-field list question.

## D-17 — DEK rotation

- **Question:** is data-encryption-key rotation supported, and
  if so, how (re-encrypt all secrets, dual-DEK transition)?
- **Recommended default:** deferred — no DEK rotation in the
  ITSM scope; record as a known limitation (the current engine
  has no DEK-rotation path — VERIFIED gap, not a design choice
  made here).
- **Trade-offs:** rotation is good hygiene but is a
  high-risk migration (re-encrypting every secret; a bug loses
  all secrets). Deferring leaves long-lived DEKs.
- **Needed to decide:** user pick + a dedicated design if
  rotation is wanted; not to be folded silently into a step.
- **Blocks:** none immediately; recorded for hardening (Step 13).

- **Decision (2026-12-01, user decision record):** Deferred — no DEK rotation in ITSM scope, recorded as a known limitation (verified engine gap, not a design choice). If ever wanted: dedicated design + user approval; never folded silently into a step. Logged in Step 13 hardening backlog.
**Status:** RESOLVED (decided 2026-12-01).

**Step 13 note (2026-12-01):** the catastrophic half of this item
is fixed without implementing rotation: `load_dek` no longer mints
a fresh key when stored key material is corrupt/unreadable — it
fails startup with a clear refusal (see
`MOLECULE_ITSM_STEP13_HARDENING.md` H2). Rotation itself stays
deferred per the decision above: no rotation or escrow exists;
recovery from a corrupt key is backup restore or accepting loss
of encrypted secrets.

## D-18 — Plaintext HTTP to local loopback endpoints

- **Question:** may the engine talk plaintext HTTP to
  localhost-only services (local Elasticsearch, local Kafka,
  local model server), or is TLS required even there?
- **Recommended default:** plaintext HTTP allowed only to
  loopback (`127.0.0.1`/`::1`) and only behind an explicit,
  permission-gated setting naming the endpoint; everything
  else requires HTTPS.
- **Trade-offs:** loopback plaintext is standard for local
  services and avoids cert management; a blanket ban would
  make local ES/Kafka/model servers painful to run.
- **Needed to decide:** user pick.
- **Blocks:** Steps 5, 10, 11.
- **Decision (2026-12-01, user decision record):** Plaintext HTTP allowed only to loopback (127.0.0.1/::1) and only behind an explicit, permission-gated setting naming the endpoint. Everything else requires HTTPS.
**Status:** RESOLVED (decided 2026-12-01).

## D-19 — Tenancy / workspace isolation model

- **Question:** is Molecule single-instance/single-workspace
  only, or is there a multi-workspace/multi-tenant model (and
  what isolates workspaces — separate DBs, separate indexes)?
- **Recommended default:** single instance, single workspace
  (the product as built — VERIFIED: one `molecule.db` per
  data dir). Per-instance separation is the isolation model;
  multi-tenancy is out of scope.
- **Trade-offs:** multi-tenancy would serve MSP-style use but
  is a large architectural change with cross-tenant leak risk.
- **Needed to decide:** user confirms single-workspace scope,
  or commissions a tenancy design.
- **Blocks:** Steps 1, 6, 11. **BLOCKS STEP 1**.

- **Decision (2026-12-01, user decision record):** Single instance, single workspace (verified: one molecule.db per data dir). Per-instance separation is the isolation model; multi-tenancy out of scope. MSP-style use would require a commissioned tenancy design.
**Status:** RESOLVED (decided 2026-12-01).

## D-20 — Engine log retention & rotation

- **Question:** how long is `<userData>/logs/engine.log` kept,
  when does it rotate, and what is the size cap?
- **Recommended default:** rotate at 10 MiB, keep 5 files
  (RECOMMENDATION — numbers are a starting point, not
  measured); rotation never deletes the current audit chain
  (audit lives in SQLite, not the log).
- **Trade-offs:** generous retention aids debugging; unbounded
  logs fill disks on long-running installs.
- **Needed to decide:** user pick on numbers, or accept the
  default at Step 13.
- **Blocks:** Step 13.
- **Decision (2026-12-01, user decision record):** Rotate at 10 MiB, keep 5 files (starting numbers, not measured; revisit at Step 13). Rotation never touches the audit chain — audit lives in SQLite, not the log.
**Status:** RESOLVED (decided 2026-12-01).

**Step 13 note (2026-12-01):** implemented at the decided numbers
(rotate at 10 MiB, keep 5 files) in `src/main/log-rotation.ts`,
wired into `src/main/bridge.ts`; verified by
`scripts/log-rotation-test.mjs` (13 checks, run inline by
`scripts/step13-verify.mjs`). Rotation never touches the audit
chain. The numbers remain the starting point, not measured values.

## D-21 — Retention / deletion policy defaults

- **Question:** default retention for incidents/changes/audit
  rows/outbox events/search index entries/attachments, and who
  may delete or expire records?
- **Recommended default:** no automatic deletion by default
  (explicit, permission-gated, audited deletion only);
  retention policies are opt-in configuration, defined in
  Step 1, with deletion propagating to index + outbox +
  attachments.
- **Trade-offs:** auto-retention controls disk growth and
  privacy exposure; auto-deletion risks destroying evidence
  (audit rows especially — deletion of audit rows must itself
  be audited and permission-gated).
- **Needed to decide:** user pick on per-class retention;
  Step 1 policy table.
- **Blocks:** Steps 2, 6.
- **Decision (2026-12-01, user decision record):** No automatic deletion by default. Deletion is explicit, permission-gated, audited; retention policies are opt-in configuration defined in Step 1. Deletion propagates to search index + outbox + attachments + Layer 1–3 snapshots (S-12). Deletion of audit rows must itself be audited and permission-gated. Numeric per-class durations exist only if/when the user opts into retention classes.
**Status:** RESOLVED (decided 2026-12-01).
- **Overlap note:** the per-class retention table this item
  calls for is also what S-12 needs (snapshot retention inherits
  the record's retention class). S-12 does not replace this item.

## D-22 — Packaging tool & distribution

- **Question:** which packaging tool (electron-builder or
  similar) and distribution channel for the built app?
- **Recommended default:** no recommendation yet — this needs
  a small evaluation (electron-builder vs alternatives) at
  Step 13, not a guess now. (VERIFIED: packaging is an open
  item since Phase A; still unchosen.)
- **Trade-offs:** electron-builder is the common choice but
  adds build complexity and signing/notarisation questions
  per OS; alternatives vary by platform.
- **Needed to decide:** Step 13 packaging evaluation note;
  user pick.
- **Blocks:** Step 13 / any release.
- **Decision (2026-12-01, user decision record):** No tool picked now — a Step 13 packaging evaluation is commissioned (electron-builder as leading candidate vs alternatives; signing/notarisation per OS). A pick is required before any release; this is a scheduled evaluation, not an open architecture question.
**Status:** RESOLVED–PROCESS (decided 2026-12-01; packaging evaluation at Step 13 gates any release).

**Step 13 note (2026-12-01):** evaluation complete — see
`docs/itsm/MOLECULE_ITSM_PACKAGING_EVALUATION.md`. **Recommendation:
adopt electron-builder v26, Linux-first (`dir` + `AppImage`,
`rpm` secondary).** Evidence: a trial `--linux dir` build
succeeded (305 MB unpacked; engine binary real +x at
`resources/engine/`, answers `app.ping`; packaged app boots and
renders the login page). Two follow-ups are required before any
release: a bridge change (engine lookup in
`process.resourcesPath` — the packaged app currently starts with
the engine down) and a config refinement (stop duplicating the
engine inside `app.asar`). No packaging dependency was added and
no release was cut; adoption needs a user-approved step.

## Summary table — Part B (appendix, not §22)

| # | Decision | Blocks | Status |
| --- | --- | --- | --- |
| D-01 | ITSM permission set | Step 2 | Resolved |
| D-02 | Unify approvals? | Step 3 UI | Resolved |
| D-03 | Dashboard widgets & saved views | Step 2 | Resolved |
| D-04 | CMDB scope & graph | Step 4 | Resolved |
| D-05 | Separation of duties | Step 3 | Resolved |
| D-06 | Data model & custom fields | Step 1/2 | Resolved |
| D-07 | Decision Intelligence nav | Step 9 UI | Resolved |
| D-08 | Cloud ML transmission | Steps 9–10 | Resolved |
| D-09 | Kafka adoption | Step 5 | Resolved |
| D-10 | Search fallback (ES down) | Steps 6/11 | Resolved |
| D-11 | First Laya use case & thresholds | Steps 9–10 | Resolved |
| D-12 | Adapter order | Step 8 | Resolved |
| D-13 | Webhook listener vs polling | Step 7 | Resolved |
| D-14 | TLS pinning | Step 7 | Resolved |
| D-15 | Unsigned-webhook providers | Steps 7–8 | Resolved |
| D-16 | Conflict-resolution defaults | Steps 7–8 | Resolved |
| D-17 | DEK rotation | Step 13 | Resolved |
| D-18 | Loopback plaintext HTTP | Steps 5/10/11 | Resolved |
| D-19 | Tenancy model | Step 1 | Resolved |
| D-20 | Log retention/rotation | Step 13 | Resolved |
| D-21 | Retention/deletion defaults | Steps 2/6 | Resolved |
| D-22 | Packaging tool | Step 13 | Resolved–Process |

All 22 Part B items are now decided (21 RESOLVED, 1 RESOLVED–PROCESS) — see the Decision Record (2026-12-01) section at the end of this document.

## Decision Record (2026-12-01) — conditions register and tally

**Source:** user decision record dated 2026-12-01, "Molecule ITSM — Decision Record: answers to all open items
(S-01–S-20, D-01–D-22)", plus the S-01 resolution already agreed in this thread. Every Part A and Part B item above
now carries a **Decision (2026-12-01)** entry. No item in this document remains unresolved.

### Tally

- **Part A (spec §22): 20/20 answered** — 17 RESOLVED, 3 RESOLVED–CONDITIONAL (S-06, S-07, S-18).
- **Part B (appendix): 22/22 answered** — 21 RESOLVED (incl. D-11 via merge into S-14, D-16 via merge into S-04),
  1 RESOLVED–PROCESS (D-22).
- **Step 1 blockers cleared:** S-01, S-20, D-06, D-08, D-13, D-19.
- **Step 1 deliverables now commissioned:** permission matrix (D-01), SoD rule table with zero-eligible-approver check
  (D-05), data-model note (D-06), CMDB scope note (D-04), retention policy table (D-21 → S-12).

### Conditions register (facts that would reopen a conditional decision)

| Item | Needed fact / measurement | Owner | Reopens |
| --- | --- | --- | --- |
| S-06 | User's Helix deployment (SaaS vs on-prem) + release | User | First-profile choice; 26.2 findings → supported_untested |
| S-07 | Whether DC tenants exist | User | DC verification pass commissioning |
| S-08 | Vendor EOL/lifecycle per platform; oldest tenant version tests; SMAX version pin | Implementation (Step 8) | Supported-version claims; SMAX build gate |
| S-10 | Operator's broker choice (self-hosted vs managed); crate evaluation | Operator / Step 5 note | Connection profile; crate pick only |
| S-13 / S-15 / S-16 | laya-onnx crates.io status; ort/ORT/opset pins re-verified | Implementation (Steps 9–10) | Pins only, not the delivery decision |
| S-17 | ES Model B confirmed 2026-12-01 (one-command local, first); licence sign-off + OpenSearch evaluation before B ships | Implementation (Steps 6, 11) | Bundling commitment for Model B |
| S-18 | Cold-start / RSS / index-size measurements, now covering ES index growth from platform-wide indexing + Laya + Kafka client | Steps 6, 9–11 | Published resource figures |
| S-20 | Per-use-case data approvals; sample dataset contents; minimum sizes | User + Steps 9–10 | Prototype data only, not the policy |
| D-22 | Packaging evaluation note | Step 13 | Tool pick before release |

### Decision update (2026-12-01) — Kafka / Laya / Elasticsearch

See the section of that name near the top of this document: Kafka adopted + mandatory event emission for every module (amends S-10/S-11, closes D-09); Laya confirmed (Option A, similar-incident suggestions first); Elasticsearch adopted with platform-wide "search anything" scope; ES deployment Model B CONFIRMED first, Model A still supported; bundling gate (licence sign-off + OpenSearch evaluation) still applies before B ships.

### Step 8 outcome (2026-12-01) — adapters implemented, SMAX gated, OPEN-8-1 opened

Step 8 is implemented and verified (see
`docs/itsm/MOLECULE_ITSM_STEP8_ADAPTERS.md`, `README.md` Step 8
section, `docs/phase-c-contract.md` Step 8 section). Outcomes
against the decisions in this document:

- **S-08 / SMAX version pin — gate stands, correctly.** A
  version-pin attempt from verified SMAX documentation was made
  (2026-12-01, web research): EMS REST API docs exist across
  releases (docs.microfocus.com 2022.11 bulk/query pages), but the
  API is versioned by product release (2022.11, 2023.05, 24.x, 25.x,
  26.x), not by a URI version, and there is no version endpoint.
  No version could be pinned from verified docs, so SMAX stays
  registered `not-implemented`/`gated` with the reason recorded in
  its profile and registry note. This is a correct Step 8 outcome,
  not a failure to hide. The gate reopens on a verified version pin
  from OpenText docs or a tenant's installed version.
- **S-06 / S-07 — conditionals carried, not resolved.** The Helix
  first profile is SaaS 26.2 (conditional on the user's estate)
  and Jira is Cloud-only in v1; both await a tenant test. The
  conditions register entries for S-06/S-07 still apply.
- **OPEN-8-1 (new, needs user decision):** Helix AR-JWT in-engine
  login + refresh is NOT built in Step 8. The token is
  operator-obtained (POST `/api/jwt/login`, 1 h default lifetime)
  and stored as an engine secret. Simplified REST v2 (RSSO OAuth)
  is not implemented in v1. If in-engine login is wanted, it needs
  a user decision (it is a credential-flow change, not a bug fix).
- **Other Step 8 findings needing a tenant test (not user decisions
  yet):** ManageEngine Cloud `authtoken` acceptance is
  unverified/contradictory (tenant test F1/F2 decides); Jira
  approvals decision payload shape to confirm before approvals
  write is used; Ivanti default-mapping field names are a starting
  template (confirm against the tenant's `$metadata`); SolarWinds
  pagination params are unverified in official docs (secondary
  only).
- **OPEN-7-1 still open:** no TLS client crate; `https:` refused,
  so real (non-loopback) platform connections cannot work yet.
  Crate pick remains a user decision.
- **Step 7 latent defects fixed by Step 8 verification:** (1)
  `capabilities_discover` wrote `verified_at` (NULL for unprobed
  capabilities) into NOT NULL `updated_at` — discovery failed
  with an internal error for any instance with unprobed
  capabilities; (2) the connection test mapped non-2xx statuses
  through the generic mapper, so SolarWinds 406 reported
  `validation_failed` instead of `version_unsupported`. Both are
  fixed in the build; see the README/contract Step 8 sections for
  the full list.

## Decision resolution (2026-12-01) — open items resolved as approved direction

**Source:** user record dated 2026-12-01, "Molecule — Open Decisions Resolution".
Project state at the time: Steps 6, 7 and 8 completed; Step 9 (Intelligence
Foundation) in progress.

**Status discipline — read first.** This record approves architectural
directions and decisions ONLY. It does **not** authorize implementation,
dependency installation, schema changes, migrations, source modification,
or scaffolding — each of those needs separate approval. Every item below
therefore carries status **RESOLVED — APPROVED DIRECTION (implementation
NOT authorized)** unless it says otherwise. Nothing in this section makes
anything implemented or verified. Conditional approvals stay conditional;
their conditions are recorded with the item. Standing gates are unchanged
(see "Standing gates" below). Earlier evidence-based resolutions are not
re-opened by this record (see "Reconciliation" below).

### The 13 approved decisions

| # | Decision (user's words, condensed) | Status | Open item |
|---|---|---|---|
| 1 | Approver roles receive `itsm.incident:read` for relevant incident context | RESOLVED — APPROVED DIRECTION (implementation NOT authorized) | OPEN-8 |
| 2 | Retain companion grants already implemented: `itsm.change:read`, `itsm.approval:decide`, `itsm.request:read`, `itsm.knowledge:read` | RESOLVED — CONFIRMED (already implemented in Steps 3–4; not rolled back) | §2 of the permission matrix |
| 3 | `change:approve` and `itsm.change:approve` remain distinct | RESOLVED — CONFIRMED (already implemented in Step 3; AAA and ITSM approval permissions remain separate) | OPEN-6 |
| 4 | Step 7 permission split approved: `integration:admin` = connection tests + OpenAPI import/configuration administration; `itsm.sync:manage` = synchronization operational management | RESOLVED — CONFIRMED (already implemented in Step 7) | OPEN-5 |
| 5 | Kafka client `rdkafka 0.39.0` approved **conditionally** on dependency, licensing, compatibility, security and build verification | RESOLVED — APPROVED DIRECTION, CONDITIONAL (conditions not yet verified; no crate added; implementation NOT authorized) | OPEN-13 |
| 6 | TLS-capable HTTP client direction, `ureq` + `rustls`, approved **conditionally** on dependency verification. HTTPS must use proper certificate validation | RESOLVED — APPROVED DIRECTION, CONDITIONAL (dependency verification pending; no crate added; implementation NOT authorized) | OPEN-7-1 |
| 7 | Helix AR-JWT lifecycle must be implemented in-engine. Operator-supplied tokens are a temporary workaround | RESOLVED — APPROVED DIRECTION (implementation NOT authorized) | OPEN-8-1 |
| 8 | Include `molecule.itsm.notifications.v1` Kafka topic | RESOLVED — APPROVED DIRECTION (topic named; producer NOT built; implementation NOT authorized) | Notification topic item |
| 9 | Adopt dedicated `events:manage`; replay and destructive capabilities must not be implicitly granted | RESOLVED — APPROVED DIRECTION (`events:manage` already implemented in Step 5 and confirmed; `events:replay` / `events:admin` are planned boundaries, NOT implemented) | OPEN-9 |
| 10 | Approve `chrono-tz` for IANA timezone-aware scheduling, calendars and SLA calculations | RESOLVED — APPROVED DIRECTION (implementation NOT authorized; no crate added) | Chrono-tz item (new) |
| 11 | Knowledge publishing must enforce governed approval policies and auditable revision-specific approval | RESOLVED — APPROVED DIRECTION (gate NOT wired; implementation NOT authorized) | OPEN-7 |
| 12 | SLA historical evaluation context must remain immutable. Corrections must be auditable | RESOLVED — APPROVED DIRECTION (implementation NOT authorized) | SLA immutable-fields item |
| 13 | Class-definition management must be restricted; `:write` must not implicitly authorize schema/class management | RESOLVED — APPROVED DIRECTION (dedicated permission planned, e.g. `itsm.cmdb:manage`; NOT implemented) | OPEN-1 |

### Permission decisions (2026-12-01 resolution)

- Approvers must be able to inspect relevant incidents, changes and
  approval context (decision 1 above; grant approved, implementation
  pending separate approval).
- Companion grants are confirmed, not rolled back (decision 2).
- AAA and ITSM approval permissions remain separate (decision 3).
- Integration administration and synchronization management remain
  separate (decision 4).
- Event configuration management remains separate from replay and
  destructive actions (decision 9).
- Operator must not implicitly gain class-definition management
  (decision 13).

### Notification events (2026-12-01 resolution)

Approved for inclusion (direction only — **NOT YET IMPLEMENTED**, no
schema change authorized):

- `notification.requested`
- `notification.delivery.started`
- `notification.delivery.completed`
- `notification.delivery.failed`
- `notification.delivery.retry_scheduled`

Constraints (part of the decision, not guidance): notification events
must not be authoritative, must avoid sensitive content, and must not
roll back ITSM transactions. Recorded in the event catalogue (§16) and
the Kafka topic table (`molecule.itsm.notifications.v1`, §11).

### Event permission boundaries (2026-12-01 resolution)

- `events:read` — implemented in Step 5 (all roles).
- `events:manage` — implemented in Step 5 (Admin-only among built-in
  roles) and confirmed by this record; it covers event-system
  administration, and replay/destructive capabilities must NOT be
  implicitly granted by it.
- `events:replay` — separate permission **if implemented** (planned
  boundary, NOT implemented, NOT authorized by this record).
- `events:admin` — only **if justified by a distinct boundary**
  (planned boundary, NOT implemented, NOT authorized by this record).

Detail: permission matrix §7.7.

### SLA historical immutability (2026-12-01 resolution)

Approved direction (implementation NOT authorized). The following must
be preserved for every SLA evaluation instance:

- Original SLA policy identity/version
- Original calculation inputs
- Start timestamp
- Original breach target
- Calendar version/reference
- Timezone context
- Initial evaluation context

Existing SLA instances must not be silently recalculated from modified
policy definitions. Corrections to historical context must be auditable.
Verification items: Test Strategy §8.

### Smaller items (2026-12-01 resolution)

| Item | Resolution | Status |
|---|---|---|
| Reopening | Same incident when reopening the same lifecycle; new linked incident for a genuinely recurring resolved issue | RESOLVED — APPROVED DIRECTION (implementation NOT authorized) |
| Emergency freeze override | Explicitly governed, reason-required, audited and time-limited | RESOLVED — APPROVED DIRECTION |
| Retrospective emergency approval | 24 hours proposed default | RESOLVED — APPROVED DIRECTION (default proposed, not a hard rule) |
| ECAB approval | Explicit expiry | RESOLVED — APPROVED DIRECTION |
| SoD R2 | Approver/executor separation for high/critical risk; not a blanket rule for all changes | RESOLVED — CONFIRMED (matches the Step 3 implementation) |
| Catalog conditional fields, help text, defaults | Must round-trip (persist, not drop) | RESOLVED — APPROVED DIRECTION (implementation NOT authorized) |
| CMDB OPEN-1/3/5/6 scope note | Retained as written | RETAINED (no change) |
| SLA pause precision | Tracked (whole-minute truncation is a known semantics question, not silently changed) | TRACKED |
| Upgrade grant seeding | Must be auditable | RESOLVED — APPROVED DIRECTION (includes Step 7 OPEN-7-2: the Step 7 seeding gap must be fixed; fix NOT yet implemented) |
| Event payloads | Continue excluding free-text bodies | RETAINED (no change) |
| Search audit sweep | Must not advance high-water mark past failed/unprocessed records | RESOLVED — APPROVED DIRECTION (implementation NOT authorized) |
| User deletion lifecycle event | Add a deletion lifecycle event if user deletion is supported | RESOLVED — APPROVED DIRECTION, CONDITIONAL on user deletion being supported (no `users.delete` exists today) |
| Reindex improvement | Tracked; shadow swap considered where justified | TRACKED |
| Outbound sync | Remains incomplete until implemented and verified | UNCHANGED (not implemented, not verified) |
| OpenAPI import | Remains paste-only unless separately approved | RETAINED (no change) |
| SMAX | Remains gated (S-08) | RETAINED (gate stands) |
| Helix/Jira conditionals | Remain tenant-dependent (S-06/S-07) | RETAINED (conditions register still applies) |
| Topic mappings | Reconcile `itsm.sync.*` and `itsm.catalog.*` topic mappings before Kafka producer implementation | RESOLVED — APPROVED DIRECTION; reconciliation is a **gate** on the Kafka producer (see "Standing gates") |

### Verification requirements (2026-12-01 resolution)

Do **not** claim verified interoperability without tenant evidence for:

- ManageEngine `authtoken` acceptance
- Jira approvals payload shape
- Ivanti field names
- SolarWinds pagination parameters

Still **UNVERIFIED** (this record changes nothing about them):

- Kill-mid-write transaction crash test
- Kafka retry exhaustion wall-clock test

New verification items created by this record (Test Strategy §8):
SLA historical immutability, knowledge-publish governed approval,
search audit-sweep high-water mark, catalog conditional-field
round-trip, SLA pause precision, reopening semantics, emergency freeze
override governance, ECAB expiry, notification-event constraints.

### Standing gates (restated, unchanged by this record)

- Laya production wiring requires a second approval after prototype
  evaluation.
- Elasticsearch Model B requires licence sign-off and OpenSearch
  evaluation before it ships.
- Kafka producer requires canonical topic mapping reconciliation
  (including the `itsm.sync.*` / `itsm.catalog.*` reconciliation
  above).
- Dependencies must be verified before implementation (this covers
  rdkafka 0.39.0, ureq + rustls, and chrono-tz — all three remain
  conditional until their verification is done and recorded).

### Reconciliation with earlier resolutions (no contradictions)

- **OPEN-11 / OPEN-12 / OPEN-19** were already resolved by
  implementation evidence in Step 5 verification (2026-12-01) and are
  NOT re-opened or changed by this record.
- **OPEN-10** (notification fan-out/inbox) was narrowed by Step 5
  verification to fan-out/inbox. This record approves the
  notification event names and the `molecule.itsm.notifications.v1`
  topic as direction; the fan-out/inbox question (whether group
  references expand to individual members, whether an in-app inbox or
  delivery channel consumes the events) remains OPEN.
- **OPEN-7-2** (Step 7 upgrade grant seeding): the Step 7 decision
  note records that new grants do not auto-seed on upgrade. This
  record directs that the seeding be fixed (and auditable); the fix
  itself is NOT implemented by this record.
- **OPEN-18** (ECA rule soft-delete permission) is NOT decided by
  this record; the interim position (`events:manage`) stands until
  `events:replay` / `events:admin` boundaries are settled.
- **OPEN-20 / OPEN-21** (payload-inspection gating, re-gating of
  Step 2 outbox methods) are NOT decided by this record.
- **OPEN-14 / OPEN-15 / OPEN-16** (alternative Kafka clients) are
  NOT decided by this record; they remain re-evaluation triggers
  behind the rdkafka conditional approval.
- **OPEN-4** (deletion permission shape) is NOT decided by this
  record; the proposed single `itsm.record:delete` remains a
  recommendation. The user-deletion lifecycle event above is
  conditional on deletion support existing, which it does not for
  users today.

## Part C — Step 15 open items (Relay, 2026-12-02)

**Source:** the Step 15 design brief + the six Step 15 design
docs (`MOLECULE_ITSM_STEP15_RELAY_DESIGN.md`,
`MOLECULE_ITSM_RELAY_THREAT_MODEL.md`,
`MOLECULE_ITSM_DEVICE_MODEL.md`,
`MOLECULE_ITSM_STEP15_EVIDENCE_DESIGN.md`,
`MOLECULE_ITSM_PYTHON_DEPENDENCY_REVIEW.md`,
`MOLECULE_ITSM_STEP15_PACKAGING.md`).

**Status discipline — read first.** Every item below carries
status **OPEN**. None is decided by the Step 15 docs: the docs
record the question, the options where known, and what would
resolve it. Decisions already made and NOT re-opened here: P1
(Python required for automation features only), A2 (renderers
in Python, Core whitelist validation), W2 (delegated execution
authorization), W1 (workflows from the outbox; Kafka mirrors
outward only). An approved direction is not an implementation
authorization (same discipline as the 2026-12-01 resolution).

### W3 — Workflow scheduler

- **Question:** how are scheduled / recurring workflows run?
  (A workflow that must fire on a timetable, not on an event.)
- **Status:** OPEN.
- **What would resolve it:** a decision on the trigger
  mechanism (an outbox-adjacent timer sweep in Core vs. a
  workflow-owned timer table — `workflow_timers` already
  exists from migration v16, but only for `wait.timer` /
  `wait.window` inside a running instance, not for
  schedule-driven starts) and on who may create a schedule
  (permission + audit). The Step 14 seed
  `wf-scheduled-config-backup` fires on `itsm.change.scheduled`
  today; a true "every night at 02:00" trigger does not exist.
- **Design doc:** Step 15 Relay Design §14 (OPEN-15 items
  do not cover W3 — it is carried forward here).

### W4 — Notification topic (workflow notifications)

- **Question:** which Kafka topic (and which fan-out) do
  workflow-emitted notifications use?
- **Status:** OPEN.
- **What would resolve it:** reconciling the workflow
  notification path with the 2026-12-01 approved topic
  `molecule.itsm.notifications.v1` (OPEN-10's fan-out/inbox
  question is the same question from the notification side:
  whether group references expand to individual members, and
  whether an in-app inbox or a delivery channel consumes the
  events). Until resolved, workflow `notification.send` steps
  enqueue `itsm.notification.sent` through the existing
  emitter (Step 14 §1) and the Kafka mapping stays
  unreconciled (the same gate as the Kafka producer).
- **Design doc:** Step 14 Workflow §12 (OPEN-14-1).

### W5 — `sla_breached` alias

- **Question:** is `itsm.incident.sla_breached` (marked
  superseded in Step 6) aliased to the current SLA breach
  event, or left superseded?
- **Status:** OPEN.
- **What would resolve it:** a decision on whether any
  consumer still listens for the old name (Step 6 marked it
  superseded; the Step 14 seed `wf-sla-breach-followup`
  fires on `itsm.sla.breached`). If an alias is wanted, it is
  a registry entry + a test, not a second event type.
- **Design doc:** Step 6 (search foundation); carried
  forward here so it is not lost.

### A1 — First platform / first intent

- **Question:** which vendor platform is the first Relay
  platform, and which intent (which change type) is the
  first end-to-end Relay execution?
- **Status:** PARTIALLY DECIDED — platform: **IOS-XE**
  (user decision, 2026-12-02). Intent still OPEN.
- **What would resolve it:** the user's pick of the first
  intent (which change type is the first end-to-end Relay
  execution). Platform is decided: IOS-XE. Candidates are
  the seven Molecule AAA vendors (IOS, IOS-XE, NX-OS, EOS,
  Junos, Fortinet, Palo Alto). The pick should weigh: driver
  maturity (Netmiko 4.8.0's regularly-tested tier is 8
  platforms — the first platform must be one of them);
  whether the platform's NAPALM driver is a core driver
  (`eos`, `ios`, `iosxr`, `iosxr_netconf`, `junos`, `nxos`,
  `nxos_ssh` ship with NAPALM 5.2.0) or a community driver
  (out of scope until separately reviewed); and lab-device
  availability for verification.
- **Design doc:** Device Model §4; Dependency Review §2.2/§2.4.

### A4 — Drift baseline

- **Question:** what is "the device's baseline config", who
  records it, and how is drift detected against it?
- **Status:** OPEN.
- **What would resolve it:** a decision on the baseline
  record (a designated evidence record / config hash per CI,
  in the evidence store) and the rule for when a collected
  config becomes the new baseline vs. a drift alert (human
  promotion vs. automatic after a verified change). The
  evidence store holds configs (Evidence Design doc); the
  baseline rule is not the store's to invent.
- **Design doc:** Device Model §11; Evidence Design §2–§3.

### R1 — Gateway shape

- **Question:** what is the `molecule-gateway` binary's
  shape (single binary vs. split; what it forwards vs. what
  it decides)?
- **Status:** OPEN.
- **What would resolve it:** a design decision in the Step 16
  / Step 17 brief: the gateway forwards and never decides
  (Relay Design §1.2, Threat Model T10); the open details
  are whether its forwarding log must be mirrored into
  Core's hash-chained audit (OPEN-15-T10) and how it
  reports Relay health.
- **Design doc:** Relay Design §1.2; Threat Model §T10.

### R2 — Where Core runs

- **Question:** where does Core run relative to the gateway
  (same host as the gateway, or a separate host reached over
  local stdio)?
- **Status:** OPEN.
- **What would resolve it:** a deployment decision. The
  design constraint is fixed: Core never gains a network
  listener — the gateway speaks to Core over local stdio
  NDJSON JSON-RPC, so Core and the gateway must share a host
  (or a host-local channel). If Core and the gateway are ever
  on different hosts, that constraint must be re-decided
  explicitly; it is not assumed here.
- **Design doc:** Relay Design §1.2.

### R3 — Async stance for the gateway

- **Question:** does the gateway use an async runtime (tokio)
  or std threads / thread-per-connection?
- **Status:** OPEN.
- **What would resolve it:** a decision in the Step 17 brief.
  The gateway will need concurrent connections (many Relays),
  which is the one place an async runtime must be decided.
  `tokio` was evaluated and NOT adopted for the engine in
  Phase C; re-adoption (even for the gateway only) needs
  explicit approval and a fresh crate review. The engine's
  no-async stance is unchanged by this item.
- **Design doc:** Threat Model §T10; Kafka Evaluation §3.1
  (the same "tokio needs its own approval" rule).

### R4 — Credential delivery (remote)

- **Question:** how is a per-job credential delivered to a
  remote Relay such that the gateway cannot read it?
- **Status:** OPEN.
- **What would resolve it:** a construction decision: the
  credential travels inside a blob encrypted to the Relay
  (Relay Design §3.5), but the exact construction (which key,
  established at enrolment — ties to R6 — and which envelope
  the blob uses) is undecided. Local mode is designed
  (pipe-only from Core's secret store); remote mode needs
  this decision before any remote job carries a credential.
- **Design doc:** Relay Design §1.2, §3.5; Threat Model T1.

### R6 — PKI / rotation / revocation

- **Question:** how are Relay identities issued (internal CA
  vs. operator-supplied CA), rotated, and revoked — and how
  fast does revocation take effect?
- **Status:** OPEN.
- **What would resolve it:** a PKI decision (CA choice,
  certificate lifetime, rotation procedure, revocation list
  distribution + refresh interval, and the rule that
  revocation takes effect without a Core restart and is
  auditable). Enrolment is human-approved (Step 14 seed
  `wf-relay-enrollment-approval`); the certificate mechanics
  behind it are this item.
- **Design doc:** Relay Design §1.2; Threat Model T1, T9.

### R7 — Windows / gNMI / Redfish scope

- **Question:** are Windows hosts, gNMI, and Redfish in
  Relay scope, and if so, when?
- **Status:** OPEN.
- **What would resolve it:** a scope decision. The Step 15
  design covers CLI (Netmiko), candidate-config (NAPALM),
  and NETCONF (ncclient) only. Windows (WinRM), gNMI, and
  Redfish are separate transports with separate libraries
  and separate capability tables; adding any of them is a
  new dependency review + a new capability declaration, not
  an extension of the CLI path.
- **Design doc:** (scope note — no transport design exists
  for these in Step 15).

### P2 — Python distribution

- **Question:** how is the Python runtime + Relay venv
  distributed — venv created on first run (system Python)
  vs. bundled interpreter (`python-build-standalone`) vs.
  system Python with distro packages?
- **Status:** DECIDED — **Docker-first** (user decision 5,
  2026-12-02): the Docker web container is the first
  execution environment — pinned Python runtime + locked
  dependencies baked into `Dockerfile.web`, no duplicate
  execution environments initially. Option B's mechanism
  (bundled interpreter + pre-built venv) applies to the
  Docker image first, the Electron package second (deferred,
  not dropped).
- **Recommendation (not a decision):** bundled interpreter
  (Option B) — pinned `python-build-standalone` release as
  an `extraResources` artifact, venv pre-built at package
  time from the pinned lockfile. Reasons: determinism (the
  Relay's library versions are part of its safety case),
  offline-first on first run, composes with the
  electron-builder + `extraResources` decision (D-22), one
  runtime for the Electron app and the Docker image. Cost:
  ~150–250 MB added (PROPOSED estimate, to measure in Step 16).
- **What would resolve it:** resolved 2026-12-02 (Docker-
  first). The exact interpreter pin remains OPEN-15-P2-2 —
  a Step 16 build-time choice for the Docker image.
- **Design doc:** `MOLECULE_ITSM_STEP15_PACKAGING.md`.

### P3 — Per-package approvals (Relay shortlist)

- **Question:** which Python packages is the Relay worker
  allowed to use, at which exact pins?
- **Status:** CONDITIONALLY APPROVED — 4 packages
  (user decision, 2026-12-02): `nornir==3.6.1`
  (Apache-2.0), `nornir-netmiko==1.1.0` (Apache-2.0,
  verified 2026-12-02 via PyPI; released 2026-11-29,
  requires netmiko>=4.8.0 + nornir>=3.5.0, py ≥3.11),
  `netmiko==4.8.0` (MIT), `paramiko==5.1.0` (LGPL-2.1 —
  needs the written LGPL record). The 1.1.0 pin AMENDS the
  originally approved `nornir-netmiko==1.0.1` pin (user
  decision 2026-12-02); the 1.0.1 staleness flag (no release
  since Dec 2023) is resolved by the 1.1.0 release.
  Approval is conditional on: the dependency security +
  licence review at build time, the resolved lockfile +
  hashes, and the advisory check on the exact resolved
  tree. Jinja2, NAPALM, `nornir-napalm`, `ncclient`, and
  `nornir-utils` remain unapproved (Step 17 / deferred).
- **What would resolve it:** the conditions above. The pin
  decision is DONE (1.1.0, 2026-12-02); what remains is the
  hash-pinned lockfile + the full-tree advisory check on the
  exact resolved tree. The remaining packages
  (`napalm==5.2.0`, `nornir-napalm==0.6.0`,
  `Jinja2==3.1.6`, `ncclient==0.7.1`,
  `nornir-utils==0.3.0`) keep their Step 15 review status
  (licences for `nornir-napalm` / `nornir-utils` still NOT
  VERIFIED) and need their own approvals when their steps
  come.
- **Design doc:** `MOLECULE_ITSM_PYTHON_DEPENDENCY_REVIEW.md`.

### P4 — Scrapli (deferred)

- **Question:** is Scrapli (`scrapli` / `scrapli2` /
  `nornir-scrapli`) adopted for the Relay?
- **Status:** OPEN — recommendation is DEFER.
- **What would resolve it:** a re-evaluation after the 2.0
  transition stabilises: which `nornir-scrapli` release pairs
  with which `scrapli2` version (NOT VERIFIED in this pass —
  2025.1.30 failed on import with `scrapli` 2026.10.3), the
  licences (NOT VERIFIED), and whether the speed/structured
  output gain justifies a second driver family. The Netmiko
  path covers the first platform; Scrapli is an optimisation,
  not a blocker.
- **Design doc:** Dependency Review §2.8.

### Summary table — Part C (Step 15)

| Item | Question | Status | Resolves when |
|---|---|---|---|
| W3 | Workflow scheduler mechanism | OPEN | Scheduler design + permission decided |
| W4 | Workflow notification topic / fan-out | OPEN | Reconciled with `molecule.itsm.notifications.v1` + OPEN-10 |
| W5 | `sla_breached` alias | OPEN | Alias-or-leave-superseded decided |
| A1 | First platform / first intent | PARTIALLY DECIDED (platform IOS-XE; intent open) | Intent pick |
| A4 | Drift baseline rule | OPEN | Baseline record + promotion rule decided |
| R1 | Gateway shape | OPEN | Step 17 brief decides |
| R2 | Where Core runs | OPEN | Deployment decision (Core stays listener-free) |
| R3 | Async stance for the gateway | OPEN | tokio-or-threads decided + crate review if tokio |
| R4 | Credential delivery (remote) | OPEN | Encrypted-to-Relay construction decided |
| R6 | PKI / rotation / revocation | OPEN | CA + rotation + revocation mechanics decided |
| R7 | Windows / gNMI / Redfish scope | OPEN | Scope decision (separate review per transport) |
| P2 | Python distribution | DECIDED (Docker-first, 2026-12-02) | Interpreter pin (OPEN-15-P2-2) |
| P3 | Per-package approvals (9 packages) | CONDITIONALLY APPROVED (4 packages; pin 1.1.0 decided 2026-12-02) | Lockfile + full-tree advisory check |
| P4 | Scrapli adoption | OPEN (defer recommended) | Re-evaluation after the 2.0 transition stabilises |

## Part D — Kafka event catalogue expansion (2026-12-02)

**Source:** the Kafka expansion proposal (2026-12-02, Tables 2–24)
and the coordinator's `kafka-expansion-audit.md` (the authority for
this expansion). **Status discipline — read first.** Items marked
DECIDED below are decided and implemented in migration v17; items
marked OPEN are not decided by this expansion and must not be
treated as approved by it. An approved direction is not an
implementation authorization (same discipline as the 2026-12-01
resolution).

### Decided and implemented (migration v17)

- **D-EXP-1 — Registry expansion.** 181 new §4 types registered
  (registry 168 → 349), all at v1 with `schema_id "<type>/v1"`.
  4 proposal names dropped per the audit (canonical names kept):
  `itsm.cmdb.ci.discovered` → `itsm.cmdb.ci_discovered`;
  `itsm.cmdb.ci.reconciliation_conflict` →
  `itsm.cmdb.ci_conflict_detected`; `itsm.sync.record_quarantined`
  → `itsm.sync.quarantined`;
  `itsm.customfield.definition_deprecated` →
  `itsm.customfield.deprecated`. No existing event type renamed.
- **D-EXP-2 — Topic map 11 → 17.** Six new topics for registered
  families only (`molecule.itsm.sync.v1`,
  `molecule.itsm.catalog.v1`, `molecule.itsm.knowledge.v1`,
  `molecule.itsm.customfields.v1`,
  `molecule.itsm.notifications.v1`, `molecule.itsm.webhooks.v1`).
  Existing topic names unchanged. The sync/catalog splits move 6
  already-registered events to new topics — safe because no
  producer/broker exists. Every registered event maps to exactly
  one topic; `local_only` is empty.
- **D-EXP-3 — Envelope.** Only 3 additive nullable columns on
  `itsm_outbox`: `trace_id`, `idempotency_key`,
  `data_classification` (NULL = absent/unclassified, no backfill).
  All other proposed envelope fields already have current
  equivalents (mapping in the catalogue doc §18.3); no field
  renamed.
- **D-EXP-4 — Wiring.** 9 new emissions wired to real backing
  operations (SLA pause/resume; knowledge submit/archive/expire/
  feedback; session_created; approval.delegated;
  integration.instance_updated). 172 new registrations are
  registered, not yet emitted — honest, no fake emission.
  `molecule.workflow.step_skipped` is registered but NEVER wired
  (OPEN-14-5).
- **D-EXP-5 — §5 catalogue-only.** The 153 §5 proposed entries
  live in `rust/event_catalogue.json` with `emission_status:
  proposed` and gate "awaiting domain state-machine approval".
  They are NOT in `event_schemas` and their topics are NOT in
  `topic_for()`. Canonical-name decisions vs the Step 15/16 plan
  are recorded per entry (`canonical_event` where a name was
  renamed or not adopted; plan-only names are not separate
  entries, so the §5 count stays 153).
- **D-EXP-6 — Machine-checkable catalogue.** `rust/event_catalogue.json`
  (502 entries) is the source; `kafka::tests::catalogue_matches_registry_and_topics`
  fails on any registry/catalogue divergence. Generated by
  `scripts/generate-event-catalogue.py`; verify with
  `scripts/kafka-expansion-verify.mjs`.

### Still open

| Item | Question | Status | What would resolve it |
|---|---|---|---|
| OPEN-EXP-1 | §5 domain gate: are the 153 proposed events' state machines approved, domain by domain? | OPEN | Per-domain approval of the §5 state machines; only then register + wire that domain |
| OPEN-EXP-2 | Retention classes as approved policy (catalogue values are recommendations, 30-day standard / 90-day approval-security) | OPEN | User confirms retention as a compliance decision |
| OPEN-EXP-3 | Kafka producer (OPEN-13 unchanged) | OPEN | Producer scope + rdkafka approval (separate step; Steps 8–9 of the proposal were OUT of this expansion) |
| OPEN-EXP-4 | Migration version for Relay Step 16 | DECIDED (noted) | v17 is taken by this expansion; Relay Step 16's migration becomes v18 |
| OPEN-EXP-5 | Drift baseline rule (A4) gating `drift.detected/accepted` | OPEN | Same as A4 (Part C): baseline record + promotion rule decided |
