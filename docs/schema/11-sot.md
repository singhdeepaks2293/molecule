# 11 — Source of Truth core (#83 T1, schema v42)

Canonical lightweight SoT: the desired-state model that adapters
(NetBox/Nautobot/Git/Jira/ServiceNow/AWX, later #83 slices),
discovery, bulk Jinja rendering and drift detection map onto.
External systems are never the canonical store; observed/external
values land in a sidecar and **never overwrite desired state**.

## Entities (desired state)

| Entity | Table | Natural key (duplicate → CONFLICT / HTTP 409) |
|---|---|---|
| site | `sot_sites` | `slug` |
| device | `sot_devices` | `(site_id, name)`, `serial` |
| interface | `sot_interfaces` | `(device_id, name)` |
| prefix | `sot_prefixes` | `(cidr, vrf)` — VRF namespace |
| ip | `sot_ip_addresses` | `(address, vrf)` — VRF namespace; inherits prefix VRF |
| vlan | `sot_vlans` | `(site_id, vid)` 1–4094 |
| vrf | `sot_vrfs` | `name` |
| tag | `sot_tags` + `sot_tag_links` | `slug` |
| custom field def | `sot_custom_field_defs` | `(applies_to, key)` |

Every row: uuid `id`, `version` (optimistic concurrency),
`status` ∈ `draft|active|maintenance|deprecated|retired` (**draft**
= unreviewed, e.g. discovery/migration), created/updated at/by.
CIDRs are normalized (host bits masked); IPs must lie inside their
prefix when one is set; interface VLAN and prefix VLAN must match
the device/prefix site; an IP's explicit `vrfId` must agree with
its prefix's VRF.

Custom fields (#32): typed `text|number|boolean|select|date|ip`,
`appliesTo` one entity type, `required`, `choices` (select only),
`validation` (`min/max`, `minLength/maxLength`, `pattern`),
`defaultValue`. Values in `sot_custom_values`; required fields are
enforced on create; changing `fieldType`/`appliesTo` under existing
values is refused; deleting a definition with values is refused.

## Provenance + observed sidecar

`sot_field_provenance(entity_type, entity_id, field, source,
source_system, external_id, authority, last_seen_hash)` — who said
what, and which source is **authoritative** per field
(`desired|observed|external`, default `desired`). Authority is
config: only `sot:admin` changes it (`sot.provenance.setAuthority`).
`sot_observed_values` is append-only observed/external history
(`sot.observed.record`, source `observed|external` only); recording
observed state touches neither the desired row nor authority.

## Permissions / token scopes

`sot:read`, `sot:write`, `sot:admin` (permissions 69 → 72).
Admin: all. Operator: read+write. Read-Only: read. Approver: read.
Custom-field definitions and field authority are `sot:admin`;
entity/tag/observed/snapshot writes are `sot:write`.
API tokens may be granted `sot:read`/`sot:write` (allowlist 21 → 23);
**`sot:admin` is never token-grantable**.

## RPC (`sot.*`, 55 methods)

`sot.<entity>.list|get|create|update|delete` for the 7 entities
(list: cursor pagination `limit` 1–200 + field filters; update:
`expectedVersion` required, stale → `VERSION_CONFLICT`),
`sot.customField.list|get|create|update|delete|setValue|listValues`,
`sot.tag.list|create|delete|assign|unassign`,
`sot.provenance.list|setAuthority`, `sot.observed.record|list`,
`sot.snapshot.create|list|get`, `sot.export`.
Unknown fields are refused; secret-scan runs on writes; every write
audits and emits a `sot.*` event (ids/kind/field/source/hash only,
never values). Search indexes names only (`sot_site` … `sot_vrf`,
`sot:read`-gated; never custom/observed values, serials, MACs).

## Export + canonical snapshots

`sot.export {format:"json"}` → `{hash, export}` where export is
`molecule-sot/1` (all entities + tags/links + custom defs/values +
provenance + `policy`). `sot.export {format:"csv", entity:"device"}`
→ RFC-4180 CSV for one entity table (tags/customFields as JSON
cells) — CSV export is P0.

**Canonical snapshot policy:** hash = SHA-256 over canonical JSON —
object keys sorted recursively, volatile fields stripped
(`exportedAt`, `createdAt/updatedAt`, `createdBy/updatedBy`,
`version`), arrays in deterministic query order, desired state only
(observed excluded). Same desired state ⇒ same hash at any time;
any semantic change ⇒ different hash. Snapshots are immutable:
`sot.snapshot.get` re-verifies the stored export against its hash
and refuses corrupt rows.

## Public REST (`/api/v1/sot/*`, scopes above)

`GET|POST /sot/{sites,devices,interfaces,prefixes,ips,vlans,vrfs}`,
`GET|PUT|DELETE /sot/{plural}/{id}`, `GET /sot/custom-fields`,
`GET /sot/tags`, `GET /sot/export` (`?format=csv&entity=device`
returns `text/csv`), `GET|POST /sot/snapshots`,
`GET /sot/snapshots/{id}`. ETag = integer `version` on detail and
write responses; PUT requires `If-Match` (missing **428**, weak/
wildcard 422, stale **412**); natural-key duplicate **409**;
Idempotency-Key honored on writes (24h retained replay). No REST
route exists for custom-field definitions or field authority
(`sot:admin` is not token-grantable). See `openapi.yaml`.

## Migration from inventory (v42 gates)

Existing `inventory_items` are **copied** (source untouched) into
`sot_devices` under a draft `migrated-inventory` site, status
`draft` for operator review, deterministic ids (`inv-<id>`,
idempotent), duplicate names suffixed, duplicate serials nulled —
a dirty inventory can never fail the migration. Provenance rows
mark `source=external, source_system=inventory, external_id=<item>`.
Rollback below v42 drops nothing; SoT tables are ignored and data
survives for re-upgrade.

## GUI

Inventory workspace → SoT Sites/Devices/Interfaces/IPAM/VLANs/VRFs/
Custom Fields/Tags/Snapshots/Conflicts (`/app/sot/*`, `sot:read`
nav-gated). Entity tabs: list + create/edit (version-checked) +
delete (referenced records refused) + CSV export; Conflicts shows
the observed sidecar + field provenance.

## Not in T1

Adapters, discovery, rendering/drift, config push, Ansible/AWX,
writeback, Queen (later #83 slices); racks/cables/circuits/tenancy/
plugins/deep IPAM (out of scope by design).
