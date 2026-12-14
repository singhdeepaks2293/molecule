# Discovery — signed scope, facts-only drafts (#83 T8)

Migration **v49**, permissions `discovery:read|write|admin`
(91 → 94; only `discovery:read` token-grantable), events
`discovery.scope.created|signed`, `discovery.run.started|finished`,
`discovery.draft.created|promoted|rejected`. GUI: Config →
Discovery tab. REST read-only: `GET /api/v1/discovery/{scopes,runs,drafts,status}`.

## Invariants (3/3 agree v2)

- **Signed frozen scope**: `discovery.scope.create` freezes a
  canonical scope document under `scopeHash`; `discovery.scope.sign`
  (admin, signer ≠ creator, `confirm:true`, exact hash) signs it.
  Signed scopes are immutable — change means a new scope. Runs
  re-verify document hash + signature before probing.
- **≤256 literal RFC1918/ULA addresses**: targets are literal
  IPs/CIDRs only; DNS names and public addresses are refused.
  Expansion is capped before/at 256, sorted, deduped.
- **Typed collectors only**: SSH port 22 with an OOB
  `SHA256:` host-key pin for **every** target (never TOFU);
  SNMPv3 port 161, `securityLevel=authPriv` only
  (sha1|sha256|sha512 + aes128|aes256, username required).
  SNMPv1/v2c, other ports/collectors refused.
- **Vault refs, auth cap**: `credentialRefs` are 1–2 existing
  vault secret ids; plaintext is refused. Auth attempts per
  target never exceed 2.
- **Facts only**: hostname/vendor/model/serial/osVersion and
  typed interfaces (name/mac/mtu/enabled/description, ≤128).
  No running-config, pcap, neighbor crawl, schedule,
  auto-promotion.
- **Caps + breaker + unknown**: sequential bounded probes;
  after 5 consecutive failures the circuit breaker opens and
  remaining targets are `unknown` (not attempted). Timeout /
  unreachable / unavailable collector = `unknown`, never
  healthy, never fake facts. Run status `completed|partial`.
- **Draft facts 7d, SoD promotion**: discovered facts land as
  drafts expiring in 7 days. `discovery.draft.promote`
  (`confirm:true`, promoter ≠ run creator) creates a SoT
  **draft** device (+ draft interfaces) — never active.
  Expired/rejected/promoted drafts refuse promotion.

## Honest transport story

Transport mode is frozen into the signed scope (#86 phase 1,
`20-transports.md`): `simulated` (default) is the T8 lab
behaviour — seeded lab targets are **`lab-simulated`**
(`simulated:true`, faults `timeout|auth-failed|hostkey-mismatch`),
non-lab targets get a bounded TCP banner probe and report
`unknown`. `shadow`/`real` use the real SSH client behind the
transport enable flag + kill switch (pinned host key, vault-ref
auth, fixed `show version`); shadow drafts never promote.
SNMPv3 authPriv real collection runs in shadow/real mode behind the `snmpv3Discovery` flag + kill switch; gated/simulated scopes report `unknown`.
