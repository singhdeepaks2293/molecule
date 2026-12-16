# #99 M0 contract — netsot normalize into Molecule SoT (3/3 agree)

Status: M0 + Relay transport slice. Schema v58.

## Authority
Molecule SoT is the governed desired-state authority. netsot/vendor
data is external observed input: new entities import as `draft`,
drift vs governed fields becomes an explicit conflict
(accept external / keep desired), desired is never silently
overwritten, and there is no writeback in M0.

## Binding (identity)
Every imported object binds `(adapter, entity_type, external_id)`
-> Molecule entity (`adapter_bindings`), with external hash +
last-seen. Re-sync is idempotent via binding, then natural key.
Missing in a complete sync marks the binding `missing` (no delete).

## Source-scoped custom fields
Vendor/netsot `custom_fields` are stored ONLY in the
observed/provenance sidecar as `custom.<key>` with
`source_system=adapter:<slug>`. They never create or overwrite
Molecule desired `customFields` definitions/values. Promotion to
desired CF is a later governed slice.

## Completeness
All entity kinds are fetched before any write. Any kind with
`completeness != complete` (partial/unknown/failed) aborts the
whole run: status `failed`, nothing imported, no missing-marking.

## Relay placement / transport (v58)
Adapter `transport`: `direct` (engine -> netsot API, lab) or
`relay` (netsot only). Relay = typed op `sot.fetch` over the
signed worker channel (HMAC, nonce replay set, expiry): fixed
GET /health or /entities/<kind>?limit=1000 only, SSRF policy in
worker, redirects refused, 5MiB cap, credential per-job injected
from vault, never logged/persisted/returned. Fail-closed: worker
down/latched/refused => sync failed, NO direct fallback.
Live Relay E2E + packet capture still owed before claiming
production Relay transport.

## GUI
SoT page: external sources card (source, vendor, transport,
counts, Sync). Conflicts tab: open sync conflicts with
Accept external / Keep desired, external CF registry
(source-scoped, read-only, inferred type, values, last seen),
observed sidecar incl. `custom.*`. Adapters page: netsot
transport select direct|relay, health, Sync now,
bindings/conflicts/runs. RPC `adapter.customFieldRegistry.list`.
