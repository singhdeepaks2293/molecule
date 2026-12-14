# Transports — #86 phase 1 (real transports, governance first)

Phase 1 adds transport governance plus ONE real read-only client
(SSH discovery). **No NetBox write and no EOS/config apply happen
in phase 1**; those transports exist as flags only and cannot be
enabled yet.

## Mode: simulated / shadow / real, frozen

- Mode is chosen at discovery scope creation (`transportMode`,
  default: the global `defaultMode` at that moment) and **frozen
  into the signed scope document + scope hash**. The run and any
  draft rows record the frozen mode (`transport_mode`, migration
  v51). Changing global settings never alters a signed scope/run.
- `simulated` — T8 behaviour unchanged: seeded lab targets
  (`simulated:true`), non-lab targets banner-probed, facts unknown.
- `shadow` — real read-only collection; drafts are marked shadow
  and **can never be promoted** (`discovery.draft.promote` refuses).
- `real` — real read-only collection; drafts promote through the
  existing SoD path into SoT draft.

## Enable flags (default off) + kill switch

`transport_settings` (single row): `default_mode`, `kill_switch`,
and per-transport flags `ssh_discovery`, `snmpv3_discovery`,
`relay_config_apply`, `netbox_writeback` — **all default off**.
A shadow/real collection for a disabled transport, or while the
kill switch is engaged, makes **no connection** and reports
`unknown` with the reason. Simulated lab runs are unaffected
(they touch no network). Settings changes require
`transport:admin` + `confirm:true`, are audited, evented
(`transport.settings.changed`, `transport.killswitch.changed`)
and ledgered in `transport_setting_changes` with before/after.

Capability registry (honest availability):

| Transport | Available | Note |
|---|---|---|
| `sshDiscovery` | yes | real SSH client (russh, ring crypto) |
| `snmpv3Discovery` | **no** | no audited SNMPv3 authPriv client in tree; hand-rolled USM crypto refused — enabling is refused, collection reports unknown |
| `relayConfigApply` | **no** | Relay is read-only (`config.apply` refused there, worker not in repo); no EOS mutation in phase 1 |
| `netboxWriteback` | **no** | no NetBox mutation in phase 1; T7 lab-simulated path unchanged |

Enabling an unavailable transport is refused — never a fake enable.

## SSH discovery client (real)

- russh `=0.66.1` (Apache-2.0), `default-features = false`,
  features `ring` + `rsa` (no aws-lc-rs, no flate2). tokio
  `=1.54.1` current-thread runtime inside the synchronous engine,
  one bounded collection at a time. Dependency tree re-audited
  2026-12-13: 290 packages, all permissive license options
  (MIT/Apache-2.0/BSD/ISC/Zlib/Unicode-3.0/CDLA-Permissive-2.0;
  one `MIT OR Apache-2.0 OR LGPL-2.1-or-later` elects MIT/Apache).
  Note: russh 0.54.5 was unusable — its `base64ct ~1.6` conflicts
  with argon2's `base64ct ^1.7`; 0.66.1 resolves cleanly.
- Host key: SHA256 fingerprint must match the scope's OOB pin
  exactly, verified **before auth**, never TOFU. Certificates are
  refused against a plain-key pin. Mismatch = `failed`,
  authAttempts 0.
- Auth: password only, username from the frozen collector,
  passwords vault-resolved under consumer `discovery:<scopeId>`
  (bind each secret with `vault.bindings.bind`,
  consumerType `discovery`, consumerId = scope id). At most 2
  attempts (one fresh connection per vault ref, pin re-verified).
  Unresolvable refs are never guessed; plaintext stays in memory.
- Commands: fixed catalogue only — `show version`. No shell, no
  user-supplied command, no config, no mutation. Output cap
  128 KiB, per-attempt timeout 20 s, inactivity timeout 5 s.
- Facts: typed parse of that output only (hostname/vendor/model/
  serial/osVersion; EOS/IOS/generic key:value). Unparseable output
  is `unknown`, never invented facts.
- Verified by unit test against a real russh server fixture
  (pin match → facts, pin mismatch → refused before auth,
  auth cap 2 with 3 refs, server asserts only `show version`
  is ever sent). Live-device verification is still owed before
  relying on real mode against production kit; packet capture
  per standing rule when that happens.

## RPC / REST / GUI

- RPC (3): `transport.status`, `transport.settings.set`,
  `transport.changes.list`. Permissions `transport:read`
  (Admin/Operator/Read-Only/Approver, token-grantable) and
  `transport:admin` (Admin only, never token-grantable).
  Permissions 97 → 99 (migration v51).
- REST read-only: `GET /api/v1/transport/status`,
  `GET /api/v1/transport/changes` (`transport:read`).
- GUI: Config → **Transports** tab (status, default mode,
  kill switch, per-transport flags, changes ledger); Discovery
  tab shows frozen mode on scopes/runs/drafts and a mode select
  at scope creation.
- Discovery scope create gains optional `transportMode`; SSH
  collector gains optional `username` (required for shadow/real).

## Out of phase 1

SNMPv3 authPriv client, Relay `config.apply`, NetBox real
writeback, EOS mutation, key-based SSH auth, scheduled runs,
running-config collection. Each needs its own phase + review;
the flags above stay off/unavailable until then.

## Phase 2 — Relay config.apply + collect (#86)

- Relay worker capability `config.apply` (eos/ios-xe; fortios refused):
  typed ops only — `set_hostname`, `set_interface_description`,
  `set_ntp_server`. No arbitrary CLI, no chaining/metacharacters;
  unknown op/field refused in engine AND worker before device contact.
- Gates: `relayConfigApply` flag **default off** + transport kill
  switch; `planRef` required; single target; `mode:shadow` fetches
  running-config, records backup hash + diff, mutates nothing
  (`applied:false`); `mode:real` requires `canary:true`, then
  backup-hash → apply → re-fetch post-check; mismatch/transport
  error after dispatch = outcome unknown, reconcile, never blind
  retry/rollback.
- Device transports (endpoint.transport, no fallback, honored by
  EVERY Relay job — collect/fetch/backup/diff/checks/verify/apply):
  canonical `ssh|tcp-cli|eapi` validated at endpoint create/update,
  dispatch resolve, worker envelope, and driver selection;
  missing/unknown transport fails closed, never defaults to SSH.
  Non-SSH socket/HTTP failures report `TRANSPORT_FAILED`
  (connectivity, detail names the transport), never
  `NETMIKO_SSH_FAILED`. `ssh`
  Netmiko pinned host key; `tcp-cli` lab console (Drones :2200,
  lab-only groups, vault credential used if device prompts);
  `eapi` EOS HTTPS JSON-RPC Basic auth from vault credential,
  TLS verify on unless endpoint explicitly opts out for lab.
- Collect: `inventory.collect` via same Relay path; first collect
  may pass `platformHint` (eos|ios-xe|fortios) when no platform
  facts exist yet — collected facts overwrite the hint. Non-SSH
  transports need no SSH host-key pin.
- Credential: engine resolves device credential secret_ref via
  vault lease per job; plaintext only in worker memory for the job.

### Packet capture (standing rule)
Before enabling real mode on a lab device, capture and log in
`docs/schema/21-relay-apply-capture-log.md`: symptom/goal, capture
evidence (decoded summary + saved pcap path), root-cause reasoning,
fix, verification capture. Shadow first, then one canary device.

## Phase 3 — SNMPv3, NetBox ETag writeback, eAPI wiring (#86)

- **SNMPv3 authPriv** (`rust/src/snmp.rs`): real USM client
  (RFC 3414/7860 SHA-256 HMAC-192 / SHA-512 HMAC-384 auth,
  RFC 3826 AES-128/256-CFB privacy; `sha2` + promoted `aes`
  0.8.4, both already in the tree). Engine discovery (Report),
  then one authPriv GetRequest for the fixed OID catalogue
  sysDescr/sysObjectID/sysUpTime/sysName — no walk, no SET,
  no user OID. Response HMAC verified before decryption;
  Report/auth failure = failed, timeout/parse = unknown.
  Vault secret: plain passphrase (auth=priv) or JSON
  `{"authPassword","privPassword"}`, >=8 chars, <=2 attempts.
  Discovery: SSH tried first when both collectors present,
  SNMPv3 fallback; shadow drafts never promotable; **real
  mode is a canary cohort of at most 8 targets per scope**
  (shadow may cover the full signed scope). Flag
  `snmpv3Discovery` default off.
- **NetBox writeback**: capability available, flag
  `netboxWriteback` default off + kill switch gate at execute
  (proposal/dry-run is shadow and sends no write). ETag
  **proof-or-cut** at probe/proposal: conditional GET must
  304 AND a stale `If-Match` PATCH (empty custom_fields)
  must 412 on the exact object path; anything else =
  unproven, write blocked, no unconditional PATCH /
  `If-Match:*` workaround. Approved single-object
  `custom_fields` PATCH + independent read-back unchanged.
- **EOS eAPI**: Relay driver (HTTPS JSON-RPC runCmds, Basic
  auth from vault, 1 MiB cap, result-count enforced,
  401/403 = auth-refused) with endpoint `tlsVerify`
  (migration v53, default **on**; `false` is an explicit
  eapi-only lab opt-out recorded on the endpoint and sent
  in the job envelope). Shadow apply = fetch+diff, real =
  canary single-device, same gates as tcp-cli/ssh.
- Live qualification still owed per transport before real
  mode on production kit: packet capture + log entry in
  `docs/schema/22-transport-capture-log.md` (shadow first,
  then one canary), per standing rule.
