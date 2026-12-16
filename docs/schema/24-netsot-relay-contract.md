# #99 M0 contract — netsot normalize into Molecule SoT (3/3 agree)

Status: M0 contract + first slice. Honest transport note below.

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

## Relay placement (target) vs M0 transport (actual)
Target: netsot runs on the Relay side (near vendor systems,
vendor credentials stay there); Molecule talks canonical netsot
API only. M0 slice as built: Molecule engine calls the netsot API
directly over the adapter SSRF/auth policy (auth none|bearer|
api-key via vaultRef) — this is the dev/lab transport, NOT yet
Relay-mediated. Relay transport for netsot sync is the next
gated slice; do not claim it until a Relay capability exists
and is E2E-tested with packet capture.

## GUI
SoT page: external sources card (source, vendor from /health,
last sync + status, seen/new/conflicts/missing counts, Sync
button). Conflicts tab shows observed incl. source-scoped
`custom.*`. Adapters page: netsot type, health, Sync now,
bindings/conflicts/runs.
