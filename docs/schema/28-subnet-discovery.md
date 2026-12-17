# Subnet bulk discovery (#105)

For 100+ devices: scan, select all, import once — no per-device Relay adding.

## GUI
Discovery tab (`/app/discovery`, `discovery:read` view, `discovery:write` scan/import):
1. CIDRs one per line, up to **/22 (1024 hosts)** per range; GUI queues multiple /24s one by one with progress.
2. Confirm dialog (authorized range). Public ranges need explicit public confirm.
3. Results table, select-all checkbox, bulk import.
4. Shared credential profile: pick a vault secret + username once, applied to every imported device (vault reference only, value never shown).
5. Optional SoT site: draft devices created there.
6. CSV import: header `ip,hostname,vendor`, up to 1024 rows, same bulk path.

## Backend RPCs
- `discovery.subnet.scan {cidrs[], ports?, confirm:true, confirmPublic?}` — TCP connect only (700 ms timeout, 64-way concurrency), preset ports 22,23,80,443,830,8728,8729,5985,5986. **No login/credential attempts.** Link-local/metadata (169.254.0.0/16), multicast/reserved refused always. Cap 1024 hosts/call. Run + results persisted (schema v63), audit + `discovery.subnet.scanned` event. Hostname is blank from scan (no reverse-DNS claim); vendor is a labelled guess from open ports.
- `discovery.subnet.list` — recent runs with total/scanned/found progress.
- `discovery.subnet.import {devices[], siteId?, credentialSecretRef?, credentialUsername?, transport?, confirm:true}` — bulk CI + Relay endpoint (+ credential profile + SoT draft). **Dedupe by management IP**: existing CI/endpoint/credential/SoT device reused, counts returned (created vs reused), per-device errors collected, audit + event.
- `discovery.csv.import {csv, ...same options}` — backend CSV parse, invalid IP row refused with row number.

## NetBox/netsot auto-endpoints
Adapter option `autoCreateEndpoints` (Adapters form checkbox, netbox/netsot only, default off): after a successful sync, every SoT device with a management IP gets CI + Relay endpoint bulk-created (dedupe by IP, counts in sync result `counts.autoEndpoints`). No credential profile is applied by sync — apply the shared profile via Discovery bulk import/CSV if wanted.

## Honest limits
- IPv4 only. Scan is TCP-connect presence, not device identity/facts — signed-scope discovery (#83 T8) remains the facts path.
- Imported CIs are `proposed`/`unverified`, SoT devices `draft` — review before activating.
- Endpoint transport ssh/tcp-cli/eapi, port 22 if open else 443 else 22 (or CSV `port` column).
