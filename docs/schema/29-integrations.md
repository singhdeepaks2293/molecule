# Integrated netsot + itsm-bridge (#106)

## Sidecars (compose, internal only)
```bash
docker compose -f docker-compose.web.yml --profile integrations up -d --build
```
`netsot` + `itsm-bridge` build from their public GitHub repos, run on
`molecule-internal` with **no published ports**. Molecule reaches
`http://netsot:8080` / `http://itsm-bridge:8080`. itsm-bridge also
gets egress (ServiceNow PDI is cloud); netsot is internal-only —
for a cloud SoT, add egress deliberately in your override.

Vendor instance provisioning is compose env (`.env` on server, 0600,
never committed) because neither service has a create-instance API:
- NetBox happy path: `NETSOT_ADAPTER=netbox`, `NETSOT_BASE_URL=https://<netbox>`, `NETSOT_TOKEN=<token>`
- ServiceNow happy path: `ITSM_BRIDGE_API_KEY=<key>` + itsm-bridge instances config with instance `pdi-servicenow` (vendor servicenow, base URL, basic/oauth credentials) per itsm-bridge README.

## GUI: Vendor Integrations tab
Dropdowns list **all 28 netsot SoT adapters** and **all 57
itsm-bridge ITSM adapters** (catalogue extracted from their
registries into `src/renderer/lib/vendorCatalog.json`) with honest
tier labels: `live-verified` (ServiceNow ITSM only today),
`docs-synthetic` (built from vendor docs, not live-tested),
`registry-only` (no adapter yet — sync will not work).
Auth fields change per vendor auth type: basic user/pass, token/
API-key, OAuth client id/secret, or none.

Submit does, in order: vault secret create (value never on the
adapter) → Molecule adapter (`netsot`/`itsm` type, sidecar URL,
auto-create-endpoints on for SoT) → cron sync task → first sync.
Failures are shown with the engine/sidecar error, never hidden.

## Honest limits
- GUI cannot provision the sidecar vendor instance (no API in
  netsot/itsm-bridge); compose env/config does that half.
- Only ServiceNow ITSM is live-verified; every other vendor is
  docs-synthetic or registry-only until tested against a real
  instance. NetBox sync into Molecule is live-proven via the
  local netsot service (#99); upstream netsot package service
  verification is still owed.
- Catalogue is a snapshot; regenerate from the two registries
  when vendors are added upstream.
