# Molecule — ITSM Custom Fields and Extensions

> **Status: ARCHITECTURE ONLY — NOT IMPLEMENTED.**
> Nothing in this document describes code that exists today. Labels
> **Verified / Assumption / Recommendation / Unresolved decision**
> are used as defined in `MOLECULE_ITSM_ARCHITECTURE.md` §0.
> This document covers master-spec §5: custom fields — every field
> type, the definition schema (described, not code), and
> unknown-field preservation with provenance. Canonical fields are
> defined in `MOLECULE_ITSM_FIELD_DICTIONARY.md`; this document
> defines only the extension mechanism that sits beside them.
> It contains no code, no schemas-as-code, and no migrations;
> definition shapes are shown as illustrative JSON, clearly
> labelled as such.

## 1. Why custom fields exist

The canonical model cannot foresee every network team's data:
a VLAN id on a request, a circuit id on an incident, a firewall
policy name on a change, a maintenance window preference on a
catalog item. Custom fields let an administrator add structured,
validated, searchable, reportable data to a record type (or to a
single catalog item's form) **without a code change and without
touching the canonical schema**. The design goals are:

1. **Structured, not free text.** A custom IP field validates as
   an IP; a custom choice field validates against its list. A
   custom field that cannot validate is not a field, it is a note.
2. **Typed and bounded.** Every type has a validation rule, a
   storage shape, and a display rule. There is no "any" type.
3. **Safe by default.** Custom fields can never hold a secret
   value (there is a dedicated `secret-ref` type for references),
   can never override a canonical field, and can never change a
   lifecycle, approval, execution, verification, or sync state.
4. **Preserving, not destructive.** Data the system does not
   recognise — from an adapter, an import, or an older version —
   is kept with its provenance, never silently dropped and never
   silently coerced.
5. **Versioned.** A field definition can evolve; records keep the
   values they were created with, under the definition version
   they used.

## 2. Field types

Every custom field has exactly one type. The engine validates the
value against the type on every write; the renderer renders the
matching input. There is no untyped fallback.

| Type | Value shape | Validation (engine) | Display / notes |
|---|---|---|---|
| `text` | `string` | 1–500 chars by default; configurable `maxLength` (≤ 4,000); no control characters | Single-line input |
| `textarea` | `string` | 1–16 KiB; configurable `maxLength` (≤ 64 KiB) | Multi-line input |
| `integer` | `integer` | Within optional `min`/`max` (inclusive); no floats, no strings-that-look-like-numbers | Numeric input; range shown |
| `decimal` | `decimal` | Within optional `min`/`max`; configurable `scale` (decimal places, ≤ 4); stored exactly, never as a float | Numeric input |
| `boolean` | `boolean` | Must be a real boolean (`true`/`false`); the strings `"true"`/`"false"` are refused, not coerced | Checkbox / toggle |
| `choice` | `string` | Must be exactly one member of the definition's `options[]`; options are non-empty strings ≤ 100 chars; empty option list refused at definition time | Dropdown / radio |
| `multi-choice` | `string[]` | Every element must be a member of `options[]`; duplicates removed; max 20 selections (configurable, ≤ 50) | Multi-select |
| `date` | `string` (`YYYY-MM-DD`) | Valid calendar date; optional `min`/`max` dates; no time component — a date that needs a time is a `datetime` | Date picker; displayed in the record's context timezone where relevant |
| `datetime` | `instant` | Valid UTC instant; optional `min`/`max`; stored as UTC, displayed in the viewer's timezone | Date-time picker |
| `duration` | `integer` (minutes) | ≥ 0; optional `max`; displayed humanised (e.g. "2 h 30 m") | Duration input |
| `url` | `string` | Valid absolute `https://` URL (configurable: allow `http://` only for explicitly listed internal hosts — **Recommendation:** default https-only); max 2,000 chars; rendered as a link, never fetched by the engine | Link; the engine never follows it |
| `email` | `string` | RFC-5322-addr-spec-shaped (engine uses a conservative regex + length ≤ 254); no display-name form | Text input; never used as an auth identity |
| `ip-address` | `string` | Valid IPv4 or IPv6 address (configurable: v4-only / v6-only / either); normalised to canonical form on storage (e.g. IPv6 compression, IPv4 leading-zero rejection) | Text input with format hint |
| `subnet` | `string` | Valid CIDR notation (`address/prefix`); prefix within the valid range for the family; network address normalised (host bits cleared — the stored value is the network, and the normalisation is visible to the user, not silent: the response returns the normalised value) | CIDR input |
| `mac-address` | `string` | Valid MAC (6 octets); normalised to lowercase colon-separated form on storage; EUI-64 accepted only if the definition says so (default: no) | Text input |
| `hostname` | `string` | Valid DNS hostname (labels 1–63 chars, total ≤ 253, LDH rule, no trailing-dot ambiguity — trailing dot stripped and noted); not an IP (an IP belongs in `ip-address`) | Text input |
| `ci-reference` | `uuid` | Must reference an existing, non-deleted CI in the CMDB; the referenced CI's class may be constrained by the definition (`allowedCiClasses[]`) | CI picker (search by name/class) |
| `user-reference` | `string` (user id) | Must reference an existing, non-suspended user | User picker |
| `record-reference` | `object` (`{ recordType, recordId }`) | `recordType` must be one of the ITSM types; `recordId` must reference an existing record of that type; cannot reference the record itself | Record picker |
| `secret-reference` | `object` (`{ secretId }`) | Must reference an existing secret **metadata** record (see below); the value is never stored here, never returned here, never logged, never indexed | Secret picker (names only) |
| `computed` | (derived — see §3.4) | Not writable by any caller; recomputed by the engine on read (or on dependency change — see §3.4); the formula is part of the definition and is versioned with it | Read-only display, labelled "computed" |
| `attachment` | (metadata, as field-dictionary §9) | Per the attachment rules; content never in the DB; one field = one file unless `multiple: true` (max 10) | File input |

**Types deliberately absent:** there is no `password` type, no
`secret-value` type, no `any`/`json` type, and no `script`/
`formula-that-executes-arbitrary-code` type. A caller that needs
to store a secret stores a `secret-reference`; a caller that
needs unstructured data uses `textarea` and accepts that it is
not queryable as structure. **Unresolved decision:** whether a
constrained `json` type (validated against a small JSON schema
subset) is ever added; **Recommendation:** no in phase 1 — it
reintroduces the untyped hole this design closes.

### 2.1 Network types — detail

The network types exist because Molecule is a network
orchestrator and its operators type addresses all day; getting
them wrong silently (a VLAN id in an IP field, a host address
where a network was meant) is a real operational hazard.

- **`ip-address`:** validation uses a real parser, not a regex.
  IPv4 leading zeros (`010.0.0.1`) are refused (ambiguous
  octal). IPv6 zone ids (`%eth0`) are refused by default
  (unresolved: whether a definition may allow them for
  link-local work). The stored value is the canonical form;
  the response echoes the canonical form so the caller sees
  the normalisation.
- **`subnet`:** the stored value is the network address with
  host bits cleared. If the caller supplies `10.0.0.5/24`, the
  stored value is `10.0.0.0/24` and the response says so. This
  is a *visible* normalisation, not a silent rewrite: the API
  response returns the stored value, and the UI shows it.
- **`mac-address`:** accepts colon, hyphen, or dot-separated
  input, stores lowercase colon-separated. Multicast/broadcast
  addresses are accepted as values (they are legitimate data)
  but a definition may set `unicastOnly: true`.
- **`hostname`:** validated per RFC 1034/1035 LDH; a trailing
  dot is stripped and the stripped form is stored and returned.
  Internationalised names are refused in phase 1
  (**Recommendation** — IDNA is a later decision, not a silent
  gap).

### 2.2 Secret references — detail

A `secret-reference` field holds `{ secretId }` and nothing else.
The rules are the same as the existing AAA secret store
(**Verified** — AES-256-GCM, OS keyring or `0600` key-file
fallback, values returned exactly once at creation/rotation,
never in lists):

- Reading a record that carries a secret reference returns the
  secret's **name and id only**, never its value.
- Using the secret (e.g. a device-onboarding fulfilment step
  that needs a credential) is a privileged engine operation
  with its own permission and audit entry; the value is passed
  to the consumer in memory and never written into the ITSM
  record, the outbox, the search index, or a log.
- Deleting or rotating the underlying secret does not delete
  the reference: the field then resolves to "secret unavailable"
  (honest state, with the reason), and any operation that needs
  the value fails as `UNSUPPORTED_CAPABILITY`-adjacent
  (`NOT_CONFIGURED` / a named secret error — exact code is an
  implementation-contract decision), never as a fake success.
- A secret reference to a secret the caller has no permission
  to read (`secret:reference:read`) is refused at write time
  with `PERMISSION_DENIED`, not stored and hidden later.

## 3. Definition schema (described, not code)

A custom-field **definition** is a managed record (stored in
SQLite, administered through the engine, audited). It defines
one field. Definitions are scoped: a definition applies to a
record type (e.g. "all incidents"), to a record type + category
(e.g. "incidents in `network.firewall`"), or to a single catalog
item's form. The illustrative JSON below is **documentation
only** — it shows the shape a definition has, not code that
exists.

```json
{
  "key": "circuit_id",
  "label": "Circuit ID",
  "type": "text",
  "scope": { "recordType": "incident", "category": "network.link-down" },
  "required": false,
  "requiredWhen": null,
  "validation": { "maxLength": 100, "pattern": null },
  "helpText": "Carrier circuit ID, e.g. from the carrier order.",
  "defaultValue": null,
  "options": null,
  "version": 3,
  "active": true
}
```

### 3.1 Definition fields

| Definition field | Meaning | Rules |
|---|---|---|
| `key` | Machine name of the field | Lowercase letters/digits/underscore, 1–64 chars, must start with a letter; unique within its scope; **immutable** once created (rename = new field + migration of values, never a silent rename); must not collide with any canonical field name (engine refuses `title`, `priority`, `lifecycleState`, … — the canonical namespace is reserved) |
| `label` | Human name | 1–100 chars; shown in forms and tables |
| `type` | One of §2 | Immutable once the definition has values (changing a type would reinterpret stored data; a type change requires a new field — **Recommendation**, enforced by the engine) |
| `scope` | Where the field appears | `{ recordType }`, `{ recordType, category }`, or `{ catalogItemId }`; a field applies to exactly one scope; overlapping scopes for the same key are refused |
| `required` | Whether the field must have a value | Boolean; enforced at creation and at the transitions the definition names (see `requiredWhen`) |
| `requiredWhen` | Conditional requirement | Optional object, e.g. `{ "lifecycleState": "resolved" }` or `{ "category": "network.firewall" }`; the condition language is a fixed, small set (equality on named fields) — not a scripting language |
| `validation` | Type-specific constraints | Per §2 (min/max, maxLength, pattern, options, allowed CI classes, unicast-only, …); a `pattern`, where allowed, is a regular expression evaluated by the engine with a bounded execution limit (ReDoS defence — **Recommendation:** reject patterns the engine cannot bound) |
| `helpText` | Guidance shown beside the input | 0–500 chars |
| `defaultValue` | Value used when the caller supplies none | Must itself pass the type's validation; a default is a *supplied* value recorded as such in provenance (`defaulted: true` on the value), never presented as user-entered |
| `options` | For `choice` / `multi-choice` | Non-empty list; option values immutable once used (removing an option leaves existing values intact but prevents new uses — see §3.3) |
| `formula` | For `computed` only | See §3.4 |
| `version` | Definition version | Starts at 1; +1 on every definition change; values store the definition version they were validated against |
| `active` | Whether the field is offered on new records | Default `true`; deactivating a definition hides it from new records but preserves existing values (see §3.3) |
| `createdBy` / `createdAt` / `updatedBy` / `updatedAt` | Provenance | As the field dictionary §1; definition changes are audited |

### 3.2 Who may manage definitions

**Recommendation:** custom-field definitions are managed by a
dedicated permission, `itsm.custom-fields:manage`, held by Admin
by default. Definition changes are high-leverage (they change
what every operator is asked) and are therefore audited with the
old and new definition attached. **Unresolved decision:** the
exact permission name and whether a service-owner role also
holds it.

### 3.3 Definition lifecycle

- **Create:** a new definition starts at version 1, `active:
  true`. Existing records are unaffected (they simply have no
  value for the new field until edited).
- **Edit:** editing `label`, `helpText`, `required`,
  `requiredWhen`, `validation` (tightening or loosening within
  the same type), or `options` (adding options) creates a new
  version. Existing values are re-validated lazily: a value
  that fails the new validation is flagged on the record
  (`customFieldValidation: { key, issue }`) and blocks the next
  transition that requires the field — it is never silently
  deleted or coerced. **Unresolved decision:** whether a
  definition edit re-validates all existing values eagerly (a
  job) or lazily on next touch; **Recommendation:** lazy, with
  an on-demand validation job available.
- **Deactivate:** the field disappears from new-record forms and
  from required-checks; existing values are preserved and
  remain visible on old records (labelled with the definition
  version). Reactivation restores it.
- **Delete:** definitions are never hard-deleted while values
  exist. Deleting a definition with no values is allowed (with
  audit); deleting one with values is refused — deactivate it
  instead. This mirrors the ITSM soft-delete caution (field
  dictionary §1, rule 7).
- **Options removal:** removing a `choice` option that existing
  records use does not rewrite those records; the value remains,
  displayed with a marker ("option retired"), and new records
  cannot select it.

### 3.4 Computed fields

A `computed` field's value is derived by the engine from other
fields on the same record (and, where the formula allows it, from
linked records — e.g. "days open", "incident count for this CI",
"cost total for this request").

- The formula language is a **fixed, small, declarative set**:
  arithmetic over numeric fields, date differences, counts of
  linked records, and string concatenation of named fields.
  It is not a scripting language, it cannot call out to the
  network, and it cannot read secrets.
- A computed value is **never stored as a fact**: it is computed
  on read (or cached with the record's `version` and recomputed
  when the version changes — **Recommendation:** compute on
  read for correctness; cache only with invalidation by
  `version`). If a dependency is missing, the value is `null`
  with a reason (`computed-unavailable`), never a guessed
  number and never zero-as-default.
- Computed fields cannot be required (a requirement on a value
  nobody supplies is meaningless) and cannot be used as an
  approval or execution input.
- **Unresolved decision:** the exact formula language. The
  architecture requires only that it be declarative, bounded,
  and incapable of side effects; the implementation contract
  freezes the operators.

### 3.5 Where custom values live (storage shape, described)

Custom-field **values** live in a dedicated store beside the
canonical tables (one row per record + field + version, or an
equivalent shape the implementation chooses), keyed by
`(recordType, recordId, key, definitionVersion)`. The canonical
record carries no custom values inline, so a canonical query
never has to parse extension data, and a custom-field query
never has to parse canonical data. Values are validated on
write against the definition version in force at that moment,
and the stored row records that version. Search (FTS5) indexes
custom text values alongside canonical text, subject to the
same permission filtering.

## 4. Ownership and provenance of custom values

| Aspect | Rule |
|---|---|
| Who writes | The same permission that writes the record writes its custom values (e.g. `itsm.incident:write` for an incident's custom fields). There is no separate per-field write permission in phase 1 (**Unresolved decision** — per-field permissions are a later consideration, not a phase-1 requirement). |
| Who defines | `itsm.custom-fields:manage` (see §3.2). |
| Provenance per value | Each stored value records: `definitionVersion`, `setBy`, `setAt`, and `origin` (`input` \| `defaulted` \| `sync` \| `import` \| `computed`). A defaulted value is labelled as defaulted wherever it is displayed. |
| Sync provenance | A value that arrived from an external system records the source system and the external field name; a later local edit overwrites it and the sync metadata notes the overwrite (audit). |
| Deletion | Deleting a record soft-deletes its custom values with it; restoring the record restores them. |

## 5. Unknown-field preservation (with provenance)

This is the rule that protects data during sync, import, and
version skew. It applies whenever Molecule receives a record
(or a record update) containing a field it does not recognise:
from an external ITSM adapter, from a file import, from an
older/newer SDK, or from a catalog item whose definition has
changed.

### 5.1 The rule

1. **Never silently drop.** An unrecognised field is preserved,
   exactly as received, in an `unknownFields` store attached to
   the record (one entry per field: `name`, `value` as received,
   `receivedAt`, `source`, `sourceField` where applicable).
2. **Never silently coerce.** An unrecognised value is not
   guessed into a canonical or custom field. `"P1"` does not
   become `priority: P1` unless a mapping says so (see §5.2);
   `"10.0.0.1"` does not become an IP field. Coercion is a
   mapping decision, not a parsing accident.
3. **Never treat as authoritative.** Unknown fields are not
   validated, not indexed for search, not used in SLA, approval,
   or execution decisions, and not shown as record facts. They
   are shown in a dedicated "unrecognised data" section of the
   record (operator-visible, with provenance), so a human can
   decide what to do with them.
4. **Round-trip.** When the record is synced back to the system
   it came from, its unknown fields are sent back unchanged
   (unless a mapping now covers them — see §5.2). A round-trip
   must not lose data the other system cares about.
5. **Bounded.** Unknown-field storage is bounded per record
   (**Recommendation:** max 50 unknown fields per record, max
   64 KiB total, values over the bound refused with a named
   error and an audit entry). An unbounded unknown-field store
   is a storage-exhaustion hole.
6. **Secrets defence.** An unknown field whose *name* matches a
   known secret pattern (`*password*`, `*secret*`, `*token*`,
   `*private*key*` — the list is the implementation's, and it
   must be explicit) is **not stored**: the value is refused,
   the refusal is audited (field name only, never the value),
   and the sender is told the field was refused. Storing an
   unknown field that turns out to be a credential is the
   failure this rule exists to prevent.

### 5.2 Mappings (the legitimate path from unknown to known)

A **field mapping** is a managed, audited record that says:
"external system X's field `u_custom_severity`, when received,
maps to Molecule custom field `severity_note` (type `text`)".
Mappings are created by an administrator (permission
`itsm.sync:manage` — **Recommendation**), versioned, and applied
at sync/import time — never silently, never by the renderer.
When a mapping exists, the value is validated as the target
field's type; a value that fails validation is preserved as
unknown (per §5.1) with a note that the mapping failed, not
coerced and not dropped. When a mapping is created *after* data
arrived, an on-demand job may apply it to preserved unknown
fields — with audit, and only for fields whose provenance
matches the mapping's source.

### 5.3 Version skew

- A record created under definition version N, read under
  version N+1, shows its values with the version they were
  validated against (§3.3). Values for a definition that no
  longer exists are preserved as unknown fields with provenance
  `definition-retired`, not deleted.
- A payload from a newer SDK/client carrying a field this
  engine does not know is preserved per §5.1; the engine never
  refuses a whole record because of one unknown field (unless
  the secret-name rule in §5.1.6 applies).

## 6. Extensions beyond fields

Custom fields are the phase-1 extension mechanism. Two further
mechanisms are **reserved, not designed here**, so that a future
phase does not have to retrofit them:

- **Custom record types:** not in phase 1. If a future phase
  adds them, they must reuse the common fields (field dictionary
  §1), the five-state separation, and the approval service —
  a custom type is a new lifecycle over the same spine, never a
  parallel system.
- **Custom state machines / workflows:** not in phase 1. The
  lifecycles in the domain model and change document are fixed
  for phase 1; configurability of transitions is a later design
  decision, and any future workflow engine must be validated
  against the same rule set (no transition may collapse the
  five states, no transition may bypass approval).

## 7. Unresolved decisions (consolidated for this document)

1. Whether a constrained `json` custom-field type is ever added
   (§2).
2. Link-local IPv6 zone ids in `ip-address` (§2.1).
3. IDNA hostnames (§2.1).
4. Exact permission for custom-field definition management
   (§3.2) and for field mappings (§5.2).
5. Lazy vs eager re-validation on definition edit (§3.3).
6. The computed-field formula language (§3.4).
7. Per-field write permissions — deferred, not phase 1 (§4).
8. Unknown-field per-record bounds — values proposed in §5.1.5
   (50 fields / 64 KiB) to be confirmed.
9. The secret-name refusal list for unknown fields (§5.1.6).

## 8. Traceability

| Master-spec area | Section above |
|---|---|
| §5 custom fields — field types | §2 |
| §5 — definition schema | §3 (illustrative JSON, labelled) |
| §5 — unknown-field preservation + provenance | §5 |
| §4.4 network request fields (VLAN, firewall, VPN, DNS/DHCP, port, IP, wireless, circuit, onboarding) | §2 (network types) + domain model §3.3 |
| Secret references | §2.2 |
| Computed fields | §3.4 |
