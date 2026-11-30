# Molecule — ITSM Field Dictionary

> **Status: ARCHITECTURE ONLY — NOT IMPLEMENTED.**
> Nothing in this document describes code that exists today. Labels
> **Verified / Assumption / Recommendation / Unresolved decision**
> are used as defined in `MOLECULE_ITSM_ARCHITECTURE.md` §0.
> This document defines **every canonical field** of the native ITSM
> model: its type, validation, ownership (who may write it), and
> provenance (where its value comes from). It is the contract the
> implementation phase's schema and validation must satisfy. It
> contains no code, no schemas-as-code, and no migrations — tables
> are the specification, and the implementation renders them into
> storage.
>
> **Conventions used in every table below:**
>
> - **Type** uses logical types: `uuid`, `string`, `text`
>   (long string), `integer`, `decimal`, `boolean`, `instant`
>   (UTC timestamp, ISO 8601), `date`, `duration-minutes`,
>   `enum(...)`, `string[]`, `uuid[]`, `object` (JSON object with a
>   named shape), `secret-ref` (a reference to a secret, never the
>   value — see the custom-fields document).
> - **Required** means the engine refuses to create the record
>   without it, or refuses the transition that needs it (noted
>   where transition-scoped).
> - **Ownership** names the writer: `engine` (system-generated or
>   derived — no user writes it directly), `operator` (a user with
>   the named write permission), `requester`, `system` (an
>   automated engine process, e.g. SLA evaluation), `adapter`
>   (an external ITSM adapter via JSON-RPC, subject to the same
>   permissions), or `policy` (set by a policy/configuration
>   record, not per-record input).
> - **Provenance** names the source of the value: `input`
>   (supplied at creation/edit), `derived` (computed by the
>   engine), `inherited` (copied from a linked record/policy at
>   creation, then independent), `sync` (received from an external
>   system), `audit` (reconstructable from the audit chain).
> - **Validation** is engine-enforced. Renderer validation is UX
>   only and is never listed as the enforcement point.
> - Times are **UTC instants** in storage; display converts to the
>   viewer's timezone. Dates without a time component are
>   calendar dates in a named timezone (see the SLA calendar).
> - **No plaintext secrets in any field.** A field that needs a
>   secret holds a `secret-ref`. A field that must never hold a
>   secret (title, description, comments) is validated to reject
>   known secret patterns only as a defence in depth — the real
>   protection is that secret values are never entered there by
>   any supported flow.

## 1. Fields common to all ITSM records

Every record type in the domain model (§4.1–§4.9) carries these
fields. A type-specific section lists only its additional fields.

| Field | Type | Required | Validation | Ownership | Provenance |
|---|---|---|---|---|---|
| `id` | `uuid` | Yes | Engine-generated UUID v4; immutable; unique across all ITSM records | engine | derived |
| `number` | `string` | Yes | Per-type prefix + zero-padded sequence (`INC-000123`); assigned once by the engine; never reused; immutable | engine | derived |
| `version` | `integer` | Yes | Starts at 1; +1 on every mutation; update calls must pass the version read or receive `CONFLICT` | engine | derived |
| `recordType` | `enum(incident, problem, request, change, knowledge, catalog-item, ci)` | Yes | Fixed per table/record family; immutable | engine | derived |
| `createdAt` | `instant` | Yes | Engine clock (UTC) at creation; immutable | engine | derived |
| `createdBy` | `string` (user id / `system` / `adapter:<name>`) | Yes | Must be the authenticated session's user, `system`, or a registered adapter identity; immutable | engine | derived |
| `updatedAt` | `instant` | Yes | Engine clock at last mutation; monotonic non-decreasing | engine | derived |
| `updatedBy` | `string` | Yes | As `createdBy`, for the last mutation | engine | derived |
| `source` | `enum(ui, api, sdk, adapter, import)` | Yes | Immutable after creation; `adapter` requires `externalId` | engine | derived |
| `externalId` | `string` | No | External system's id for this record; max 200 chars; unique per (`source`, external system) | adapter / engine | sync |
| `lifecycleState` | `enum` (per-type — see §§2–7) | Yes | Must be a legal state for the record type; transitions only along the type's state machine; illegal transitions refused with `VALIDATION_FAILED` | operator / system | input + derived |
| `approvalState` | `enum(not-required, pending, approved, rejected, expired, revoked, revalidation-required)` | Yes | Mirrors the linked approval instance; never set directly by a user — set only by the approval service; default `not-required` | engine (approval service) | derived |
| `executionState` | `enum(not-started, dry-run-passed, dry-run-failed, executing, executed, failed, rolled-back, not-applicable)` | Yes | Set only by the execution path; default `not-started` (or `not-applicable` where the type has no execution); a user may never write `executed` directly | engine (execution path) | derived |
| `verificationState` | `enum(not-verified, verified, verification-failed, not-applicable)` | Yes | Set only by a verification step; verifier must differ from executor (engine-enforced); default `not-verified` | operator (verifier role) via engine | input + derived |
| `syncState` | `object` (per-target map: target → `enum(not-configured, pending, synced, failed, conflict)` + `lastSyncAt` + `lastError`) | Yes | One entry per configured adapter target; absent target = `not-configured`; sync failure never changes `lifecycleState` | engine (sync path) | derived |
| `deletedAt` | `instant \| null` | No | Set only by soft-delete; `null` = not deleted; soft-deleted records excluded from lists/search | operator (delete permission) | input |
| `deletedBy` | `string \| null` | No | Required when `deletedAt` is set | operator | input |
| `title` | `string` | Yes | 1–200 chars; no leading/trailing whitespace (trimmed); no control characters | operator / requester | input |
| `description` | `text` | Yes for incident/problem/request/change; No for others (see type sections) | Max 64 KiB; plain text or Markdown per type; no executable content | operator / requester | input |

## 2. Incident fields (§4.1)

In addition to §1.

| Field | Type | Required | Validation | Ownership | Provenance |
|---|---|---|---|---|---|
| `category` | `string` | Yes | Must be a member of the managed category list (domain model §1.3); unknown values refused | operator | input |
| `subcategory` | `string` | No | Max 100 chars; free text | operator | input |
| `service` | `string` | No | Max 100 chars; affected service name; if a catalog/service entry exists, must match it | operator | input |
| `configurationItemId` | `uuid \| null` | No at creation; **Recommendation:** required before `resolved` when a CI is known | Must reference an existing, non-deleted CI; dangling references refused | operator | input |
| `impact` | `integer` | Yes | 1–4 (1 = enterprise-wide … 4 = single user/device; definitions in domain model §1.4) | operator | input |
| `urgency` | `integer` | Yes | 1–4 (1 = critical … 4 = low) | operator | input |
| `priority` | `enum(P1, P2, P3, P4, P5)` | Yes | **Derived** from the impact × urgency matrix; never supplied by the caller on create; override only via `priorityOverride*` | engine | derived |
| `priorityOverride` | `enum(P1, P2, P3, P4, P5) \| null` | No | If set, requires `priorityOverrideReason` and `priorityOverrideBy`; recorded in audit | operator | input |
| `priorityOverrideBy` | `string \| null` | Conditional | Required when `priorityOverride` is set; must be the session user | engine | derived |
| `priorityOverrideReason` | `text \| null` | Conditional | Required when `priorityOverride` is set; 1–500 chars | operator | input |
| `reporterId` | `string` | Yes | User id of the reporter (or the operator reporting on behalf of another — then `reportedForId` is also set) | engine (session) | derived |
| `reportedForId` | `string \| null` | No | The person the incident was reported for, when different from `reporterId` | operator | input |
| `assigneeId` | `string \| null` | Required before `triaged` | Must be an existing, non-suspended user with incident-write permission | operator | input |
| `assignmentGroup` | `string \| null` | No | Must be a member of the managed group list | operator | input |
| `watchers` | `string[]` | No | User ids; duplicates removed; max 50 | operator | input |
| `resolutionCode` | `enum(fixed, fixed-by-change, workaround-applied, duplicate, not-an-incident, resolved-by-requester, vendor-fix, no-fault-found, known-error) \| null` | Required at `resolved` | `known-error` requires `linkedProblemId`; `duplicate` requires `duplicateOfId`; `fixed-by-change` requires a linked change | operator | input |
| `resolutionNotes` | `text \| null` | Required at `resolved` (except `duplicate`) | 1–16 KiB | operator | input |
| `duplicateOfId` | `uuid \| null` | Conditional | Required when `resolutionCode = duplicate`; must reference an existing incident; cannot be self | operator | input |
| `workStartedAt` | `instant \| null` | No | Set by the engine on `triaged → in-progress`; immutable thereafter | engine | derived |
| `firstResponseAt` | `instant \| null` | No | Set by the engine on the first operator action after creation (assignment, comment, or transition); used for response SLA | engine | derived |
| `resolvedAt` | `instant \| null` | No | Set by the engine on entering `resolved`; cleared on reopen | engine | derived |
| `closedAt` | `instant \| null` | No | Set by the engine on entering `closed` | engine | derived |
| `cancelledReason` | `text \| null` | Required at `cancelled` | 1–500 chars | operator | input |
| `reopenCount` | `integer` | Yes | Starts 0; +1 per reopen from `resolved`; never decremented | engine | derived |
| `majorIncident` | `boolean` | Yes | Default `false`; setting `true` requires incident-write permission and is audited | operator | input |
| `majorIncidentManagerId` | `string \| null` | Required when `majorIncident = true` | Must be an existing user | operator | input |
| `parentIncidentId` | `uuid \| null` | No | For major-incident children; must reference an existing incident with `majorIncident = true`; cycles refused | operator | input |
| `linkedProblemId` | `uuid \| null` | No | Must reference an existing, non-deleted problem | operator | input |
| `linkedChangeIds` | `uuid[]` | No | Each must reference an existing change | operator | input |
| `linkedIncidentIds` | `uuid[]` | No | Related/duplicate incidents; cannot contain self | operator | input |
| `linkedKnowledgeIds` | `uuid[]` | No | Each must reference an existing, published (or any-version) knowledge article | operator | input |
| `slaPolicyId` | `uuid \| null` | No | Must reference an existing SLA policy; `null` = "no SLA applies" (displayed honestly); assigned by the engine at creation from the matching policy, overridable by an operator with `itsm.sla:manage` | engine / operator | inherited + input |
| `responseDueAt` | `instant \| null` | No | Computed by the SLA engine from policy + calendar at creation/priority change; never supplied by the caller | engine (SLA) | derived |
| `resolutionDueAt` | `instant \| null` | No | As `responseDueAt` | engine (SLA) | derived |
| `responseBreached` | `boolean` | Yes | Default `false`; set by the SLA engine when a response breach event is recorded; never written by a user | engine (SLA) | derived |
| `resolutionBreached` | `boolean` | Yes | As `responseBreached`, for resolution | engine (SLA) | derived |
| `slaPaused` | `boolean` | Yes | Default `false`; reflects whether the SLA clock is currently paused (see domain model §5.1) | engine (SLA) | derived |
| `totalPausedMinutes` | `integer` | Yes | Default 0; accumulated paused time, auditable from pause/resume events | engine (SLA) | derived |

## 3. Problem fields (§4.3)

In addition to §1. (`approvalState` / `executionState` /
`verificationState` follow the common rules; a problem's
execution is the fix change's execution, tracked on the change.)

| Field | Type | Required | Validation | Ownership | Provenance |
|---|---|---|---|---|---|
| `ownerId` | `string` | Required before `investigating` | Existing user with problem-write permission | operator | input |
| `assignmentGroup` | `string \| null` | No | Member of the managed group list | operator | input |
| `linkedIncidentIds` | `uuid[]` | Required (≥1) before `investigating`, or a `proactiveTrigger` | Each must reference an existing incident | operator | input |
| `proactiveTrigger` | `text \| null` | Conditional | Required when no incident is linked; 1–1,000 chars describing the trend/capacity signal | operator | input |
| `rootCause` | `text \| null` | Required at `root-cause-identified` | 1–16 KiB | operator | input |
| `causeCategory` | `enum(hardware, software-bug, configuration, capacity, process, vendor, environmental, unknown) \| null` | Required at `root-cause-identified` | `unknown` requires an explanation inside `rootCause` (engine checks non-empty, not semantic truth — honesty rule, not mind-reading) | operator | input |
| `knownError` | `boolean` | Yes | Default `false`; `true` requires `workaround` | operator | input |
| `workaround` | `text \| null` | Required when `knownError = true` | 1–16 KiB; the procedure to follow when the incident recurs | operator | input |
| `fixChangeId` | `uuid \| null` | Required before `fix-in-progress` | Must reference an existing change | operator | input |
| `impactAssessment` | `text \| null` | No | 1–16 KiB; who is affected if this recurs | operator | input |
| `trendNotes` | `text \| null` | No | 1–16 KiB | operator | input |
| `reviewDueAt` | `instant \| null` | No | Set by policy (review cadence, default 30 days while open — domain model §2.3); recomputed on each review | engine (policy) | derived |
| `resolvedAt` / `closedAt` / `cancelledReason` | as incident §2 | As incident | As incident | engine / operator | derived / input |

## 4. Service-request fields (§4.4)

In addition to §1.

| Field | Type | Required | Validation | Ownership | Provenance |
|---|---|---|---|---|---|
| `catalogItemId` | `uuid \| null` | Yes, unless `uncatalogued = true` | Must reference an existing, active catalog item version (see §5) | requester / operator | input |
| `catalogItemVersion` | `integer \| null` | Yes when `catalogItemId` is set | Pinned at creation; later catalog edits do not change in-flight requests | engine | derived |
| `uncatalogued` | `boolean` | Yes | Default `false`; `true` requires a description of what was asked for and is reported for catalog growth | requester | input |
| `requesterId` | `string` | Yes | The user the request is for; defaults to the session user | engine (session) | derived |
| `requestedForId` | `string \| null` | No | When an operator requests on someone else's behalf | operator | input |
| `assigneeId` / `assignmentGroup` | as incident §2 | Required before `in-fulfilment` (assignee or group) | As incident | operator | input |
| `requestedFields` | `object` | Yes when the catalog item defines form fields | Keys must match the catalog item version's field definitions; values validated per the custom-field type system; unknown keys refused at creation but preserved per the unknown-field rule on sync/import (see custom-fields doc) | requester | input |
| `fulfilmentTasks` | `object[]` | Yes | Template copied from the catalog item at creation, then independent; each task: `id`, `title` (1–200 chars), `ownerId`, `state` (`pending, in-progress, done, blocked, skipped-with-reason`), `evidence` (text, required at `done`), `updatedAt`; a request is not `fulfilled` until every non-skipped task is `done` | engine (template) / operator | inherited + input |
| `fulfilmentEvidence` | `text \| null` | Required at `fulfilled` | 1–16 KiB; what was done and how it was verified | operator | input |
| `linkedChangeId` | `uuid \| null` | No | The change spawned when a non-standard change is needed | operator | input |
| `linkedIncidentId` | `uuid \| null` | No | Set when reclassified from/to an incident (the link is kept; the record itself is not silently converted) | operator | input |
| `configurationItemIds` | `uuid[]` | No | CIs the request concerns (e.g. the switch for a port activation) | operator / requester | input |
| `dueDate` | `instant \| null` | No | Requester-asked date; informational — distinct from SLA `fulfilmentDueAt`; must be in the future at creation if set | requester | input |
| `fulfilmentDueAt` | `instant \| null` | No | Computed by the SLA engine from the catalog item's SLA policy | engine (SLA) | derived |
| `fulfilmentBreached` | `boolean` | Yes | Default `false`; SLA-engine set | engine (SLA) | derived |
| `cost` / `costCurrency` | `decimal \| null` / `string \| null` | No | Copied from the catalog item at creation (informational); `costCurrency` is an ISO 4217 code when present; `cost` ≥ 0 | engine | inherited |
| `cancelledReason` / `reopenCount` | as incident §2 | As incident | As incident | operator / engine | input / derived |

## 5. Catalog-item fields (§4.6)

| Field | Type | Required | Validation | Ownership | Provenance |
|---|---|---|---|---|---|
| `id` / `number` / `version` / audit fields | §1 | Yes | As §1; catalog numbers use prefix `CAT-` | engine | derived |
| `name` | `string` | Yes | 1–100 chars; unique among active items (case-insensitive) | operator (`catalog:manage`) | input |
| `description` | `text` | Yes | 1–16 KiB | operator | input |
| `category` | `string` | Yes | Member of the managed catalog-category list (`network, access, software, hardware, information, …`) | operator | input |
| `subcategory` | `string` | No | Max 100 chars | operator | input |
| `active` | `boolean` | Yes | Default `true`; inactive items cannot be requested; old requests keep their link | operator | input |
| `ownerGroup` / `supportGroup` | `string` | Yes | Members of the managed group list | operator | input |
| `visibleToRoles` | `string[]` | Yes | Role names; empty = visible to all authenticated roles (**Recommendation** — unresolved: whether empty means "all" or "none"; default proposed "all"); invisible items are refused by id-guessing (engine) | operator | input |
| `formFields` | `object[]` | Yes | Ordered field definitions in the custom-field definition schema (see custom-fields doc); each: `key`, `label`, `type`, `required`, `validation`, `helpText`, `default`; keys unique within the item | operator | input |
| `approvalRequired` | `boolean` | Yes | Default `false` | operator | input |
| `approvalPolicyId` | `uuid \| null` | Required when `approvalRequired = true` | Must reference an existing approval policy | operator | input |
| `autoApproveWhen` | `object \| null` | No | Engine-evaluated conditions (e.g. requester group, zero cost); stored as data, evaluated by the engine only | operator | input |
| `fulfilmentType` | `enum(manual, automated, mixed)` | Yes | Default `manual` | operator | input |
| `fulfilmentTasksTemplate` | `object[]` | No | Checklist template copied to each request at creation | operator | input |
| `expectedDurationMinutes` | `integer \| null` | No | Informational only (not an SLA); ≥ 0 | operator | input |
| `cost` / `costCurrency` | as §4 | No | As §4 | operator | input |
| `slaPolicyId` | `uuid \| null` | No | Must reference an existing SLA policy | operator | input |

## 6. SLA-policy and calendar fields (§4.7)

| Field | Type | Required | Validation | Ownership | Provenance |
|---|---|---|---|---|---|
| `id` / `number` (`SLA-…`) / `version` | §1 | Yes | As §1 | engine | derived |
| `name` | `string` | Yes | 1–100 chars; unique among active policies | operator (`sla:manage`) | input |
| `scope` | `object` | Yes | `{ recordType, priorities[], categories[], services[], catalogItemIds[] }` — empty arrays mean "all" within that dimension; at least `recordType` must be set; overlapping policies are refused unless a `precedence` (integer) disambiguates — highest precedence wins, and the choice is recorded on the record | operator | input |
| `precedence` | `integer` | Yes | Default 0; higher wins on scope overlap | operator | input |
| `responseMinutes` | `object` (priority → minutes) | Yes for incident policies | Each value integer ≥ 1; every priority the scope covers must have a value | operator | input |
| `resolutionMinutes` | `object` (priority → minutes) | Yes for incident policies | As above | operator | input |
| `fulfilmentMinutes` | `object` (priority → minutes) | Yes for request policies | As above | operator | input |
| `calendarId` | `uuid` | Yes | Must reference an existing calendar | operator | input |
| `warningThresholdPercent` | `integer` | Yes | 1–99; default 75 | operator | input |
| `pauseOnPendingReasons` | `enum(awaiting-requester, awaiting-vendor, awaiting-change, awaiting-maintenance)[]` | Yes | Default `["awaiting-requester"]` only (domain model §5.1) | operator | input |
| `escalation` | `object` | No | `{ onWarning: { notifyGroups[], reassignTo? }, onBreach: { notifyGroups[], reassignTo? } }`; notification targets are groups, not individuals, so absence is survivable | operator | input |
| `active` | `boolean` | Yes | Default `true` | operator | input |

**Calendar:**

| Field | Type | Required | Validation | Ownership | Provenance |
|---|---|---|---|---|---|
| `id` / `name` | §1 / string | Yes | Name 1–100 chars, unique | operator | input |
| `timezone` | `string` | Yes | Valid IANA timezone name; validated by the engine at save (unknown zone refused) | operator | input |
| `workingHours` | `object` (weekday → `{ start, end }` in local time, or `closed`) | Yes | `start < end`; times `HH:MM` 24 h; at least one working day unless the calendar is `24x7` | operator | input |
| `is24x7` | `boolean` | Yes | Default `false`; when `true`, `workingHours` is ignored and every minute counts | operator | input |
| `holidays` | `object[]` | No | Each: `{ date (YYYY-MM-DD), name (1–100 chars) }`; dates unique within the calendar version; past holidays retained for history | operator | input |

**Breach event (a record, not a flag):**

| Field | Type | Required | Validation | Ownership | Provenance |
|---|---|---|---|---|---|
| `id` / `recordId` / `recordType` / `target` (`response \| resolution \| fulfilment`) / `dueAt` / `breachedAt` / `overdueMinutes` / `slaPolicyId` | mixed | Yes | All engine-generated at breach detection; immutable; also written to audit | engine (SLA) | derived |

## 7. Knowledge-article fields (§4.8)

| Field | Type | Required | Validation | Ownership | Provenance |
|---|---|---|---|---|---|
| `id` / `number` (`KB-…`) / `version` | §1 | Yes | As §1; `version` increments per published revision; links pin the version used | engine | derived |
| `title` / `summary` / `body` | `string` / `text` / `text` | Yes | Title 1–200 chars; summary 1–500 chars; body max 256 KiB, Markdown, rendered safely (no script execution) | operator (author) | input |
| `category` | `string` | Yes | Member of the managed knowledge-category list | operator | input |
| `tags` | `string[]` | No | Each 1–50 chars, lowercase-normalised; max 20 | operator | input |
| `visibility` | `enum(internal, requester-visible)` | Yes | Default `internal`; requester-visible articles are the self-service base | operator | input |
| `authorId` / `reviewerId` | `string` | Author yes; reviewer required before `published` | Reviewer must differ from author (engine-enforced separation of duties) | engine / operator | derived / input |
| `appliesTo` | `string[]` | No | Service/CI names this article applies to; free text, max 20 entries | operator | input |
| `relatedCiIds` / `relatedIncidentIds` / `relatedProblemIds` | `uuid[]` | No | Must reference existing records | operator | input |
| `helpfulVotes` / `notHelpfulVotes` | `integer` | Yes | Default 0; incremented only via the feedback operation (one vote per user per version — **Recommendation**); never written directly | engine | derived |
| `feedbackNotes` | `object[]` | No | `{ userId, note (1–1,000 chars), createdAt }`; append-only | operator | input |
| `lastReviewedAt` / `reviewDueAt` | `instant \| null` | No | `reviewDueAt` set by policy at publication; past-due articles are flagged `review-overdue`, never silently unpublished | engine | derived |

## 8. Approval fields (§4.9)

Full behaviour is in the change document §5; this section defines
the fields.

| Field | Type | Required | Validation | Ownership | Provenance |
|---|---|---|---|---|---|
| **Policy:** `id` / `name` (1–100 chars, unique) / `type` (`single, sequential, parallel, quorum`) / `steps` (`object[]`: `{ order, deciderType (role \| group \| users), deciderRef, }`) / `quorumThreshold` (integer, required when `type = quorum`; 1 ≤ k ≤ n) / `expiryMinutes` (integer ≥ 1) / `allowDelegation` (boolean, default `true`) / `materialFields` (`string[]` — fields whose change triggers revalidation) / `active` (boolean) | mixed | As noted | Steps must be non-empty; `quorumThreshold` ≤ number of eligible deciders; decider refs must resolve to existing roles/groups/users at save time | operator (`policy:admin` or approval-admin — unresolved: exact permission) | input |
| **Instance:** `id` / `recordType` / `recordId` / `policyId` / `policyVersion` (pinned) / `state` (`pending, approved, rejected, expired, revoked, revalidation-required`) / `currentStep` (integer) / `decisions` (`object[]`: `{ step, deciderId, decision (approve \| reject), reason (1–500 chars, mandatory), decidedAt }`) / `requestedBy` / `requestedAt` / `expiresAt` / `decidedAt` / `delegations` (`object[]`: `{ step, fromUserId, toUserId, delegatedAt }`) | mixed | As noted | Decisions immutable once recorded; one pending instance per (record, gating point); expiry is engine-evaluated, never assumed | engine (approval service) | derived |
| **On the gated record:** `approvalState` (§1) + `approvalInstanceId` (`uuid \| null` — the current instance; `null` when `not-required`) | mixed | Yes | `approvalInstanceId` must reference an existing instance when set | engine | derived |

## 9. Comment / work-note, link, and attachment fields

| Field | Type | Required | Validation | Ownership | Provenance |
|---|---|---|---|---|---|
| Comment: `id` / `recordType` / `recordId` / `authorId` / `body` (text, 1–16 KiB) / `visibility` (`internal \| requester-visible`) / `createdAt` | mixed | Yes | Append-only; never edited in place; a correction is a new comment; requester-visible comments are the only ones a requester may see | operator / requester | input |
| Link: `id` / `fromType` / `fromId` / `toType` / `toId` / `linkType` (`caused-by, fixes, fulfils, duplicates, related-to, child-of, blocks, blocked-by, solves, applies-to`) / `createdBy` / `createdAt` | mixed | Yes | Both ends must exist; `fromId ≠ toId` for same-type links unless the type allows self-links (none does); cycles refused for `child-of` / `blocks` | operator | input |
| Attachment metadata: `id` / `recordType` / `recordId` / `fileName` (1–255 chars, no path separators) / `sizeBytes` (integer ≥ 0, max per policy — **Recommendation:** 25 MiB per file, 100 MiB per record; unresolved) / `contentHash` (SHA-256 hex) / `contentPath` (engine-managed path under the data dir; never user-supplied) / `uploadedBy` / `uploadedAt` | mixed | Yes | Content stored as a file, never in SQLite; content never indexed; deletion of the record soft-deletes the metadata and (per retention decision) the file | operator | input |

## 10. Change and CMDB fields

Change fields are defined in `MOLECULE_ITSM_CHANGE_MANAGEMENT.md`
§4 (field table) and CMDB fields in `MOLECULE_ITSM_CMDB_MODEL.md`
§3 (field table). They are canonical there and are not repeated
here, so that each field has exactly one defining document. The
common fields in §1 of this document apply to change records and
CIs as well.

## 11. Ownership and provenance — summary rules

1. **Engine-owned fields are never accepted from a caller.**
   If a create/update call supplies `id`, `number`, `version`,
   `createdAt`, `priority`, `responseDueAt`, `approvalState`,
   `executionState`, breach flags, or any other derived field,
   the engine ignores the supplied value (and, for `version`,
   uses it only as the optimistic-concurrency precondition) —
   it never stores a caller-supplied derived value. Silently
   ignoring is preferred over refusing the whole call, except
   where the supplied value would be misleading; the choice is
   recorded in audit only when material.
   **Unresolved decision:** ignore-vs-refuse for caller-supplied
   derived fields. **Recommendation:** ignore with a debug log,
   refuse only for `approvalState`/`executionState`/
   `verificationState` (refusing those protects the five-state
   separation).
2. **Provenance is immutable.** `createdBy`/`createdAt`/`source`
   never change. An adapter update changes `updatedBy`/`updatedAt`
   and the per-target sync entry, not the creation provenance.
3. **Sync provenance is explicit.** Any value that arrived from
   an external system carries its origin in the record's sync
   metadata (`syncState` per target + `externalId`); a field
   overwritten by sync keeps a note of the previous local value
   in audit. Silent sync overwrites are forbidden.
4. **Custom fields** have their own ownership/provenance rules in
   `MOLECULE_ITSM_CUSTOM_FIELDS_AND_EXTENSIONS.md` §4; the
   dictionary's rules apply to canonical fields only.

## 12. Validation summary (engine rules that apply everywhere)

- Unknown enum values are refused (`VALIDATION_FAILED`), never
  coerced to a default.
- Strings are trimmed; empty-after-trim fails a required string.
- Integers outside their stated range are refused; no clamping.
- UUIDs that do not reference an existing record are refused
  (no dangling references).
- `null` is allowed only where the table says `| null`.
- A transition that the record's state machine does not allow is
  refused, with the current state and the legal next states named
  in the error (so the UI can show them, and so a caller is never
  left guessing).
- Every refusal names the field and the rule; error messages
  contain no secret values.

## 13. Unresolved decisions (consolidated for this document)

1. Priority scale P1–P5 vs P1–P4 (with domain model §1.4).
2. Attachment size limits (§9).
3. Ignore-vs-refuse for caller-supplied derived fields (§11.1).
4. `visibleToRoles: []` semantics — "all" vs "none" (§5).
5. One-vote-per-user-per-version for knowledge feedback (§7).
6. Exact permission for approval-policy administration (§8).
7. Whether `configurationItemId` becomes required before
   `resolved` for network incidents (§2).
8. Holiday-change recompute default (with domain model §5.2).
