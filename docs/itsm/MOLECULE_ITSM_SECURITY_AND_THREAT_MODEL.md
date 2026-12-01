# Molecule ITSM — Security & Threat Model

**Track G · Research and documentation only · 2026-12-01**

> Status legend used throughout this document: **VERIFIED** = checked
> against the repo (`~/workspace/molecule/`) on 2026-12-01.
> **ASSUMPTION** = taken from the Track G brief (master spec §§18, 22)
> — no spec text file exists in the repo, so wording here is a
> reconstruction, not a quote. **RECOMMENDATION** = this track's
> proposal, not a decision. **UNRESOLVED** = needs a user decision
> (see `MOLECULE_ITSM_OPEN_DECISIONS.md`).
> Nothing in this document claims any ITSM feature is implemented.
> **No event outbox, no search, no ML/Laya, no external adapter exists
> yet.** All ITSM security controls below are design requirements for
> future steps, to be enforced by the Rust engine, not the renderer.

## 1. Verified baseline (what already exists)

| Fact | Evidence (VERIFIED) |
|---|---|
| Electron ^37 + React ^18.3 + Vite ^6 + TS ^5.7; Node ≥ 20 | `package.json` |
| Real Rust AAA engine, stdio NDJSON JSON-RPC 2.0, `apiVersion: "1"`, 64 methods | `src/shared/ipc.ts`, `src/main/bridge.ts`, `rust/` |
| Argon2id (m=19 MiB, t=2, p=1), TOTP + single-use recovery codes, opaque revocable sessions (8 h absolute / 30 min idle), lockout after 5 failures / 15 min | `docs/phase-c-contract.md`, `docs/CRATE_REVIEW.md` |
| 13 engine-enforced permissions; roles Admin (13), Operator (4), Read-Only (3), Approver (4); no self-approval | `docs/phase-c-contract.md`, README Phase D |
| Hash-chained append-only audit (SHA-256 `prev_hash \|\| canonical_row`), `audit.verifyChain` | `docs/phase-c-contract.md` |
| AES-256-GCM secrets; DEK in OS credential store (`keyring` 4.2.0) where available, else honestly-reported `0600` key-file fallback with health `degraded` | `docs/CRATE_REVIEW.md`, README |
| Single-file SQLite WAL, `molecule.db` `0600`, data dir `0700`; prepared statements only | `docs/phase-c-contract.md` |
| Renderer never touches DB/secrets; sessions held in memory only; localStorage holds only theme + nav-collapsed state | README Phase D leak audit (32/32 checks pass) |
| Engine stderr drained to `<userData>/logs/engine.log`; no `console.*` in `src/` | `src/main/bridge.ts`, README |
| TACACS+/RADIUS: config + client registry only; protocol servers NOT implemented, shown disabled | README, `docs/phase-c-contract.md` |
| Python SDK skeleton, stdlib only, stdio JSON-RPC; PyO3 deferred pending user approval | `python-sdk/` |
| Phase D verified 2026-12-01 ~03:11 IST; 12 defects fixed incl. severe A-D1 (sole-admin self-suspend) | README |

**Design consequence (RECOMMENDATION):** every ITSM control below
reuses this baseline. The Rust engine is the sole authorization
authority for ITSM too. No second auth engine in TypeScript or Python.
No ITSM code may weaken any baseline property (e.g. no plaintext
secrets in SQLite, no session/token in renderer storage, no log line
carrying a secret).

## 2. Governing principles (§18)

1. **Reuse Molecule IAM/AAA.** ITSM, adapters, search and ML all
   authenticate/authorize through the existing engine permissions
   model. New ITSM permissions (e.g. `itsm.incident:write`,
   `itsm.change:approve`, `itsm.cmdb:write`, `integration:admin`,
   `search:admin`, `ml:configure`) are engine-enforced additions to
   the 13 existing permissions — never renderer-only gating.
   (RECOMMENDATION; exact permission names UNRESOLVED — Open
   Decisions D-01.)
2. **Least privilege everywhere.** Integration scopes are per-provider,
   per-instance, minimal, and revocable. An adapter credential can do
   only what its mapped ITSM operation needs.
3. **No credentials in renderer state.** Renderer holds the session id
   in memory only (existing rule, unchanged). Adapter tokens, API keys,
   OAuth refresh tokens and webhook signing secrets live only in the
   engine / OS credential store, referenced by metadata.
4. **SQLite stores secret references/metadata, never plaintext.**
   Same rule as existing `aaa.secrets`: values AES-256-GCM encrypted,
   returned exactly once at creation/rotation, never in lists, never
   in logs, never in audit records.
5. **Fail closed.** Unknown permission, expired/revoked credential,
   unverified provider, unparseable ML output, or failed authorization
   revalidation all deny — never degrade to an open default.
6. **Honesty over availability.** A provider whose health cannot be
   verified is shown as unverified/unknown, never as connected or
   healthy. (See UI/UX spec.)

## 3. Assets & trust boundaries

### 3.1 Assets

| Asset | Value / sensitivity |
|---|---|
| Local user credentials, TOTP secrets, recovery codes | Highest — full instance compromise if leaked |
| Session tokens (opaque, hashed at rest) | Highest while live |
| Data-encryption key (DEK) | Highest — decrypts all stored secrets |
| Adapter credentials (ServiceNow/BMC/Jira SM/etc. tokens, OAuth) | High — lateral access into external ITSM |
| ITSM records (incidents, changes, problems, CMDB, knowledge) | Medium–High — operational truth; may contain device IPs, hostnames, configs, customer data |
| Audit log + hash chain | High — accountability evidence |
| Webhook endpoints & signing secrets | High — inbound trust anchor |
| Search index (FTS5 / Elasticsearch) | Medium–High — derived copy of record content; must not become a secrets store |
| ML/Laya model outputs, prompts, training/eval data | Medium–High — may embed sensitive record content |
| Attachments | Medium–High — malware vector; may contain configs/credentials pasted by users |
| Outbox / event stream | Medium — ordering + replay can re-apply effects |

### 3.2 Trust boundaries

| # | Boundary | Crossing |
|---|---|---|
| B1 | Renderer ↔ Electron main ↔ engine (stdio) | Already VERIFIED secure-by-locality; ITSM adds no new channel here. Engine remains the only process that reads the DB. |
| B2 | Engine ↔ local SQLite / key file / OS keyring | VERIFIED. ITSM tables join this store; same file perms (`0600`/`0700`), same DEK discipline. |
| B3 | Engine/main ↔ external ITSM APIs (HTTPS) | **New.** Outbound only, per-instance credentials, TLS-validated. |
| B4 | External ITSM / internet ↔ local webhook receiver | **New, highest-risk inbound boundary.** Only if a local listener is ever added; default is polling/outbound-only (see §7). |
| B5 | Engine ↔ Kafka (optional) | **New, optional.** Local-first default is SQLite outbox with no broker. |
| B6 | Engine ↔ Elasticsearch (optional) | **New, optional.** FTS5 is the default; ES is opt-in. |
| B7 | Engine ↔ ML provider / Laya model (local or remote) | **New.** Provider outputs are untrusted input (§9). |
| B8 | Engine ↔ search index | **New.** Index is a derived, permission-filtered copy — never authoritative. |
| B9 | User ↔ attachments | **New.** Upload/download path; treat all attachments as untrusted. |
| B10 | Instance ↔ instance (sync / multi-instance) | **New only if sync is ever approved.** Per-instance credential isolation applies. |

## 4. STRIDE-style threat model

Threats are per boundary. Ratings are qualitative (Likelihood ×
Impact, before mitigation). **Residual risk** is what remains after
the stated mitigation — it is not zero anywhere.

### B3 — Outbound to external ITSM

| Threat | Scenario | Mitigation (RECOMMENDATION) | Residual |
|---|---|---|---|
| Spoofing (malicious/compromised external ITSM) | Compromised ServiceNow instance returns crafted records / redirects sync to attacker host | TLS validation mandatory (no `rejectUnauthorized:false` anywhere); per-instance base-URL allowlist; certificate pinning NOT required (RECOMMENDATION — pinning breaks legitimate rotation; document as decision D-14); response schema validation; never follow redirects to off-allowlist hosts | Medium — a fully compromised provider with valid TLS can still feed malicious *content*; content is validated but not trusted for execution |
| Tampering | MITM / poisoned payload alters incident/change fields in transit | TLS + response schema validation + field-level allowlisting on import; unknown fields dropped, never stored blindly | Low |
| Repudiation | External side disputes a sync or approval | Local audit records every import/export/sync decision with provider id, record version, actor, timestamp (hash-chained, §10) | Low |
| Information disclosure | Adapter credential or record content leaks in logs/errors | Structured redacted logs (§11); secrets never in logs, errors, audit, index, or outbox payloads; least-privilege scopes | Low–Medium (log-redaction bugs are a known class; needs tests) |
| Denial of service | Provider rate-limits / hangs; sync loop wedges engine | Request-size/time/depth limits; per-provider timeouts + backoff; rate-limit respect (`Retry-After`); sync runs in bounded worker, never on the JSON-RPC request path | Low |
| Elevation of privilege | Adapter credential with excess scope used to approve/execute | Least-privilege scopes; approval decisions always re-checked against local RBAC; external approval never substitutes for local approval | Medium — depends on correct scope mapping per provider |

### B4 — Inbound webhooks (only if a listener is ever built)

| Threat | Scenario | Mitigation (RECOMMENDATION) | Residual |
|---|---|---|---|
| Spoofing / event injection | Attacker POSTs fake incident-update webhook | HMAC signature verification per provider (constant-time compare); per-provider signing secret; replay protection (timestamp window + nonce/id dedup); unknown-signature payloads dropped before parsing | Medium — depends on provider supporting signing; providers without it must use polling only (D-15) |
| SSRF | Webhook payload contains URL that the engine is tricked into fetching | **No URL fetching from webhook payloads.** Any outbound fetch goes through the allowlist (§7); webhook handlers never dereference payload URLs | Low |
| Tampering / duplicate delivery | Duplicate webhook re-applies a change | Idempotency keys on every inbound event; duplicate delivery is a no-op (tested, see Test Strategy) | Low |
| DoS | Webhook flood | Request-size limits, per-source rate limits, bounded queue, dead-letter on overload; listener (if any) is opt-in and off by default | Low–Medium |

### B3/B7 — SSRF & outbound allowlist (§7)

- **Outbound host allowlist (RECOMMENDATION):** the engine maintains
  an explicit allowlist of hosts it will contact: the configured
  external-ITSM base URLs, the configured ML provider endpoint (if
  remote), and nothing else. DNS resolution is not a bypass: the
  allowlist is matched on the configured hostname, and redirects are
  restricted to the same allowlist.
- **Redirect restrictions:** max 3 redirects, same-allowlist only,
  never redirect from HTTPS to HTTP.
- **Request limits:** max response size (RECOMMENDATION: 10 MiB
  default, configurable), max timeout (RECOMMENDATION: 30 s default),
  max JSON depth / array length on parse, max pagination pages per
  sync run.
- **No credentials in URLs.** Tokens go in `Authorization` headers
  only; URLs (which land in logs) must never carry them.

### B7 — ML / Laya (§9, detailed there)

Key threats: **model-output injection** (crafted output that smuggles
an instruction, a fake approval, or a command), **prompt injection
via record content** (an incident body containing instructions to the
model), **data exfiltration** (sensitive record content sent to a
cloud provider), **stale-version decisions** (recommendation made
against a record version that has since changed). Mitigations in §9.

### B8 — Search / index poisoning

| Threat | Scenario | Mitigation |
|---|---|---|
| Index poisoning | Malicious record content crafted to surface in search / mislead ranking or ML retrieval | Index only validated, stored record fields; never index secrets; ranking is deterministic (FTS5 BM25), no untrusted boost signals; revalidation against source record before acting on a hit |
| Information disclosure | Search returns records the caller may not see; secrets indexed | Permission-aware queries (filter at query time, not display time); sensitive-field exclusion list; authorization revalidation on open; deletion/retention propagation to the index |
| Stale results | Deleted/changed record still returned | Deletion propagation + reconciliation job + rebuild controls (see Test Strategy) |

### Sync / conflict abuse

| Threat | Scenario | Mitigation |
|---|---|---|
| Sync loop | Two systems echo each other's updates forever | Loop prevention: origin marking on every synced change; a change whose origin is the peer is never echoed back; max-hop / cycle detection; per-run change caps |
| Conflict abuse | Attacker (or bug) forces conflicting versions to overwrite local approvals | Conflict resolution never auto-overwrites an approval decision or a locally-approved change; conflicts surface for human resolution with both versions shown; last-write-wins only for explicitly declared low-risk fields (D-16) |
| Replay | Old outbox event replayed to re-apply a revoked change | Event carries record version + monotonic sequence; consumers reject stale versions; replay is an explicit, audited, permission-gated operation |

### B9 — Attachments

- Treat every attachment as untrusted. Store outside the DB (content
  hash as filename, no user-supplied path), enforce type allowlist +
  size cap (RECOMMENDATION: 25 MiB default), scan hooks are
  out-of-scope until a scanner is approved — until then, label
  attachments honestly ("not scanned") and never auto-execute,
  auto-render, or auto-open them; downloads require an explicit user
  action and a permission check; attachments are included in
  retention/deletion propagation.

### B1/B2 — Local threats (existing baseline, ITSM additions)

- **Credential theft (local):** DEK key-file fallback is the known
  weak point (VERIFIED degraded state in this sandbox). ITSM must not
  add new key material outside the existing DEK/keyring path.
  RECOMMENDATION: document the fallback in the ITSM onboarding copy;
  never silently upgrade `degraded` to `running`.
- **Audit tampering:** SQLite is **not physically immutable**.
  The hash chain gives *tamper evidence*, not tamper prevention
  (VERIFIED design; do not claim otherwise). ITSM audit entries join
  the same chain. RECOMMENDATION: periodic chain verification +
  optional export of chain checkpoints; deletion/retention of audit
  rows is itself an audited, permission-gated operation.
- **Renderer compromise (XSS-style):** renderer is local-first with no
  remote content today. ITSM must not render external-ITSM HTML
  unsanitized, and must not render ML output as HTML. Plain-text
  rendering + escaping by default (RECOMMENDATION).

## 5. Per-instance credential isolation

- Every external credential is scoped to **one Molecule instance**
  (one `molecule.db` / data dir). Credentials are never shared across
  instances, never synced, never exported in plaintext.
- Export/import of ITSM configuration excludes credential values
  (references only); re-entry is required on import.
- Rotation: every stored credential supports rotation (new value,
  old value revoked at the provider where the provider supports it);
  rotation is audited. Revocation: deleting a provider connection
  revokes/Deletes the local credential and stops scheduled sync.
- **Rotation/revocation of the DEK itself** is UNRESOLVED (D-17);
  the current engine has no DEK-rotation path — do not claim one.

## 6. TLS & transport

- All external calls: HTTPS only, full certificate validation,
  modern TLS (1.2+); no plaintext HTTP to external ITSM/ML/ES/Kafka
  except an explicitly-configured local loopback endpoint (and then
  only with a documented, permission-gated setting — D-18).
- No TLS is needed for the existing local stdio channel (VERIFIED:
  `ring`/`rustls` evaluated and NOT adopted for that reason). If a
  future step adds a local network listener (webhooks, Kafka, ES on
  localhost), TLS/auth for that listener is a separate design
  decision, not an assumption.

## 7. SSRF / outbound controls (summary)

Allowlist + redirect + size/time/depth limits as in §4 (B3/B7).
Outbound calls happen only from the engine (or a bounded engine
worker), never from the renderer. The renderer never fetches
provider URLs directly.

## 8. Audit requirements (§18 — what must be audited)

All entries join the existing hash-chained audit table; none may
contain secrets, tokens, or full record bodies beyond a field-level
summary. Required event classes (RECOMMENDATION):

| Class | Examples |
|---|---|
| Record create / update (ITSM) | incident/change/problem/request/CMDB create, status transition, field change (field name + old/new for non-sensitive fields) |
| Import / export | provider import run, record export, config export (values excluded) |
| Sync decisions | sync start/complete/failure, per-record sync outcome, conflict detected/resolved, loop-prevention trip |
| Approval decisions | request, approve, reject, revoke, revalidation after change |
| Execution attempts | any change-execution attempt, dry-run, verification evidence attached |
| Provider / model changes | provider connect/disconnect, credential rotate/revoke, model or provider switch, model rollback |
| Decision recommendations + human corrections | ML/Laya recommendation issued, accepted/rejected/corrected by a human, with record version |
| Search / index admin | index rebuild, reconciliation run, deletion propagation, schema migration |
| Retention / deletion | retention-policy run, record deletion, audit-row deletion (itself audited) |
| Access | permission-denied attempts on ITSM operations (already the pattern for AAA denials) |

**Do NOT claim SQLite is physically immutable.** The chain is
tamper-*evident*: verification detects modification after the fact.
State this in user-facing copy wherever audit integrity is described.

## 9. ML / Laya security

Binding rules (from §18; all RECOMMENDATION until approved):

1. **Provider outputs are untrusted input.** They are validated
   against a strict output schema; malformed output is rejected, the
   rejection is logged/audited, and the feature abstains (no partial
   application).
2. **No permission grants.** ML output can never grant a permission,
   create a user/role, or change policy.
3. **No approval bypass.** A recommendation is never an approval.
   Approvals remain human, engine-enforced, with separation of duties.
4. **No execution authority.** ML cannot trigger execution, apply a
   change, or call a tool/command. It produces *text recommendations
   attached to a record version*, nothing else.
5. **No direct record mutation.** Any change the user accepts from a
   recommendation goes through the normal, audited, permission-checked
   update path.
6. **No arbitrary commands/tools.** The model has no tool surface.
7. **Record-version revalidation.** Before a recommendation is shown
   or applied, the record version it was computed against is
   re-checked; a stale version forces recompute or abstention.
8. **Human review for high-impact recommendations.** Anything touching
   change approval, production devices, or customer data requires
   explicit human review; low-confidence output routes to human
   review or abstains.
9. **Provenance.** Every recommendation stores model id + version,
   provider, prompt/schema version, input record version, timestamp,
   and confidence where the provider supplies one.
10. **Sensitive input/output protection.** Sensitive fields are
    excluded from model input by an explicit field list; outputs are
    screened for secret patterns before display/storage.
11. **No cloud transmission without explicit config + approval.**
    Default is local-only inference. Sending record content to any
    cloud provider requires an explicit, per-provider opt-in by an
    Admin plus a visible indicator whenever cloud inference is active.
    (UNRESOLVED — D-08.)

## 10. Search security

- Permission-aware queries: the query is filtered by the caller's
  permissions *in the query*, so a record the caller cannot read
  never appears in results (not merely hidden in the UI).
- Sensitive-field redaction: an explicit exclusion list of fields
  never indexed (secrets, tokens, credentials, TOTP material) and
  never returned in snippets.
- No secrets in indexes (FTS5 or Elasticsearch).
- Authorization revalidation: opening a search hit re-checks the
  caller's permission against the live record.
- Deletion/retention propagation: deleting or expiring a record
  removes it from the index; reconciliation detects drift.
- Elasticsearch (if ever adopted): credentials via the engine secret
  store, TLS transport, index-level access control; ES is never
  exposed without authentication. Tenant/workspace isolation: a
  single-instance product — isolation means per-instance index
  separation, not multi-tenancy (see D-19).
- Rebuild/reconciliation controls: rebuild is permission-gated,
  audited, and reports progress; it never deletes the live index
  before the new one verifies.

## 11. Logging & redaction

- Structured, redacted logs (existing `tracing` to stderr; engine
  log at `<userData>/logs/engine.log` — VERIFIED). ITSM logs carry
  method/provider/record-id, never secret values, tokens, passwords,
  TOTP/recovery codes, full request/response bodies containing
  credentials, or attachment content.
- Redaction is enforced at the log call site *and* by a central
  allowlist of loggable fields for provider payloads
  (RECOMMENDATION). Log-redaction failures are a test category
  (see Test Strategy).
- Log retention: engine log rotation is UNRESOLVED (D-20); do not
  assume unbounded growth is acceptable.

## 12. Residual risks (honest summary)

| # | Risk | Why it remains |
|---|---|---|
| R1 | Compromised external ITSM feeds malicious *content* over valid TLS | Content validation bounds it but cannot prove provider-side truth |
| R2 | DEK key-file fallback on hosts without a secret service | VERIFIED sandbox condition; OS-dependent, not fixable in-app alone |
| R3 | SQLite audit is tamper-evident, not tamper-proof | Physical file access defeats the chain; detection is the control |
| R4 | Log-redaction miss leaks a credential into `engine.log` | Human error class; mitigated by tests + field allowlists, not eliminated |
| R5 | ML prompt/output injection via record content | Schema validation + no-execution-authority bounds blast radius; injection into *displayed text* remains possible |
| R6 | Sync-loop / conflict edge cases in a new adapter | Only live-provider testing finds these; sandbox verification cannot cover them |
| R7 | Attachment malware | No scanner approved; "not scanned" labelling is the honest interim control |
| R8 | Single observation of an engine wedge (Phase D open item A-D5) | **Step 13 (2026-12-01): CLOSED as a detection gap** — a heartbeat/watchdog now pings the engine every 30 s (5 s timeout), kills a wedged child before the one automatic restart, then reports engine-down honestly. The original trigger is still unknown (one unreproduced observation), but a wedge can no longer leave the UI showing stale "ready" for longer than one interval plus timeout. Verified by the wedge test in `scripts/step13-verify.mjs` (Part B2). |
| R9 | No DEK rotation or escrow (D-17) | **Step 13 (2026-12-01):** rotation stays deferred by user decision. The adjacent catastrophic failure is fixed — a corrupt key no longer silently mints a replacement (startup now refuses) — but DEKs are long-lived and a corrupt key is recovered only from backup, or secrets are lost. |
| R10 | Audit-chain tail truncation is undetectable | **Step 13 (2026-12-01):** `verifyChain` detects modification, not deletion of rows from the end of the audit table. Deletion requires direct DB access and no method exists for it; file-level backups are the only control. |
| R11 | Audit calls outside transactions are best-effort | **Step 13 (2026-12-01):** reviewed; low risk (a DB failure fails the operation too) and all new Step 13 methods emit inside the transaction, but the pattern persists in older code. |

## 13. What this document does not decide

All items marked UNRESOLVED above are listed with recommended
defaults in `MOLECULE_ITSM_OPEN_DECISIONS.md`. No control in this
document is implemented; implementation order is in
`MOLECULE_ITSM_IMPLEMENTATION_ROADMAP.md`.
