# Molecule JSON-RPC API — Method Inventory

> Issue #14 (schema documentation). Repo: `~/workspace/molecule`, HEAD `6c2953c` (schema v28; W11 refresh 2026-12-07).
> Scope of this file: the JSON-RPC **method surface only** — names, routing, permissions, envelopes, and request/response shapes for the methods listed in §Detailed shapes. Event types, Kafka topics, migrations, and other schemas are documented in the companion files of this series, not here.
>
> **Read-only note.** The repo tree was treated as read-only for this inventory. All line numbers are against the **committed** state at HEAD (`git show HEAD:<path>`), not the working tree.

## Working-tree state (at time of writing)

At the W11 refresh HEAD `6c2953c` the tree is clean except untracked
`.codegraph/`, `.impeccable/`, `rust/fixtures/`. The inventory below was
re-counted at this HEAD: 430 methods (417 at first draft, +4 workflow
reconciliation methods in Phase 2 W7, +9 `update.*` in #35).

## Method count — verified: **430**

The claimed total of **430 methods is correct**.

> W7 amendment (2026-12-06, Automation Studio Phase 2 W7): re-counted at the W7 HEAD — **421** distinct names in `is_known_method` (`workflow.` 17 → 21: `workflow.reconcile`, `workflow.resume_compensation`, `workflow.releaseRelaySlot`, `workflow.abandon_compensation`). Line citations refreshed in W11 (2026-12-07).

> #35 amendment (2026-12-06, self-update): re-counted at the #35 HEAD — **430** distinct names in `is_known_method` (new `update.` namespace, 9 methods: `update.check`, `update.prepare`, `update.status`, `update.set_stage`, `update.begin_maintenance`, `update.handover`, `update.health`, `update.rollback_decision`, `update.record_outcome`). `app.updateRun` is NOT an engine method — it is a main-process-only supervisor entry point (`src/main/bridge.ts` → `src/main/update-supervisor.ts`) and is not counted here. Line citations refreshed in W11 (2026-12-07).

How it was counted (re-counted at HEAD `6c2953c`, W11):

1. **`is_known_method`** (`rust/src/handlers.rs:196-649`): a `matches!` list of string literals. Extracting every `"x.y"` literal in that function gives **430 distinct names**, no duplicates.
2. **`dispatch`** (`rust/src/handlers.rs:651-1402`): counting distinct method-name literals in `match` arms gives **430** — but only if the grouped arm is counted correctly: single-method arms **plus one grouped arm** at `handlers.rs:1042-1065` that routes **19 methods** through a single arm to `crate::checks::dispatch` (10 `checks.*` + 9 `textfsm.*`). A naive per-line count of `"name" =>` arms undercounts by exactly the 18 continuation-line names in that grouped arm.
3. Cross-check: every name in `is_known_method` has a `dispatch` arm and vice versa — the two sets are identical. (One extra dotted string appears inside `dispatch`, `molecule.security.settings_changed` at `handlers.rs:877`, but it is an **event name** passed to `emit_aaa`, not a method, and is excluded from the count. Three method names — `auth.logout`, `users.revokeSessions`, `settings.set` — also appear a second time inside their own arm bodies as audit-action strings; those are not extra arms.)

Counts by namespace prefix (first segment; sums to 430):

| Prefix | Count | Prefix | Count |
|---|---|---|---|
| `itsm.` | 173 | `checks.` | 10 |
| `intel.` | 45 | `textfsm.` | 9 |
| `relay.` | 38 | `users.` | 7 |
| `aaa.` | 35 | `roles.` | 4 |
| `integration.` | 30 | `sessions.` | 3 |
| `workflow.` | 21 | `app.` | 2 |
| `events.` | 14 | `audit.` | 2 |
| `search.` | 12 | `policies.` | 2 |
| `auth.` | 11 | `settings.` | 2 |
| `update.` | 9 | `health.` | 1 |

Namespaces that do **not** exist as top-level prefixes: there is no `kafka.*` namespace (Kafka is `events.kafka.status` / `events.kafka.configure`), no `admin.*`, and no `molecule.*` method namespace. `itsm.outbox.*` (6 methods) is counted under `itsm.`; `search.elasticsearch.*` (6) under `search.`; `events.kafka.*` (2) under `events.`.

## Transport and envelope

Transport: **stdio NDJSON** — one JSON-RPC 2.0 request per line on stdin, one JSON object per line on stdout; logs go to stderr only (`rust/src/main.rs:1-10`).

Request (from `main.rs:handle_line`, lines 76-104):

```json
{"jsonrpc": "2.0", "id": 1, "method": "auth.login", "params": {"username": "alice", "password": "…"}}
```

- `params` is **always an object**. If `params` is absent it defaults to `{}`; if present and not an object the call fails with JSON-RPC error `-32602` (`Invalid params: params must be an object`). There is no positional-params form.
- `id` is echoed back verbatim; a missing `id` is treated as `null`.

Success — every handler result is wrapped in the v1 `ApiResult` envelope (`main.rs:68-70`, `api_ok`):

```json
{"jsonrpc": "2.0", "id": 1, "result": {"apiVersion": "1", "ok": true, "data": {…}}}
```

`data` is the handler's return value (an object, an array, or `null` — e.g. `auth.logout` returns `data: null`). `apiVersion` is always `"1"` (`engine::API_VERSION`); `app.ping` additionally returns its own `{"status": "ok", "apiVersion": "1"}` as `data`.

Handler failure — an `ApiError` is **not** a JSON-RPC error. It is returned as a JSON-RPC `result` carrying a failure envelope (`main.rs:96-103`, `api_fail`):

```json
{"jsonrpc": "2.0", "id": 1, "result": {"apiVersion": "1", "ok": false, "error": {"code": "PERMISSION_DENIED", "message": "Missing permission: relay:submit"}}}
```

The `code` is the serialised `ErrorCode` (see below); `message` is user-safe and never contains a secret, token, password, TOTP/recovery code, or stack trace (`rust/src/error.rs:1-7`).

True JSON-RPC errors (a JSON-RPC `error` member, no `result`) occur only before dispatch (`main.rs:76-94`):

| Code | Condition |
|---|---|
| `-32700` | Parse error — the line is not JSON. `id` is `null`. |
| `-32600` | Invalid Request — `method` missing or not a string. |
| `-32601` | Method not found — `!is_known_method(method)`. This check happens **before** `dispatch`, so the `dispatch` default arm (`_ => Err(Unknown, "Unknown method: {method}")`, `handlers.rs:1340`) is unreachable over stdio for unknown names. |
| `-32602` | Invalid params — `params` present but not an object. |

Note the asymmetry: an **unknown method** is a JSON-RPC error (`-32601`), while a **known method that fails** (bad session, missing permission, validation) is a JSON-RPC success carrying `ok: false`.

### Error codes (`rust/src/error.rs:13-48`)

`ErrorCode` mirrors the `ErrorCode` union in `src/shared/ipc.ts` (v1 contract). Serialised names:

`AUTH_SERVICE_UNAVAILABLE`, `INVALID_CREDENTIALS`, `ACCOUNT_LOCKED`, `ACCOUNT_DISABLED`, `MFA_REQUIRED`, `MFA_INVALID`, `SESSION_EXPIRED`, `PASSWORD_CHANGE_REQUIRED`, `FIRST_ADMIN_REQUIRED`, `NOT_CONFIGURED`, `PERMISSION_DENIED`, `VALIDATION_FAILED`, `CONFLICT`, `UNSUPPORTED_CAPABILITY`, `MAINTENANCE_MODE` (#35: the engine is in maintenance mode during a self-update and refuses NEW workflow executions), `UNKNOWN`.

Conversions that matter for callers (`error.rs:99-140`): any database, serialisation, I/O, crypto, or migration error inside the engine is collapsed to `UNKNOWN` / `"Internal engine error"` — the underlying detail is never surfaced. `ApiError::validation` → `VALIDATION_FAILED`; `ApiError::denied` → `PERMISSION_DENIED`; `ApiError::unsupported` → `UNSUPPORTED_CAPABILITY`; `ApiError::maintenance_mode` → `MAINTENANCE_MODE` (#35).

### Parameter helpers (conventions used by handlers)

- `p_str(params, key)` (`handlers.rs:23-30`): required non-empty string; missing/empty → `VALIDATION_FAILED` (`"Missing or empty parameter: <key>"`). The relay module's `p_req` and the ITSM modules' `p_str` behave the same way. Several `get` methods accept an alias: `relay.job.get` / `relay.job.cancel` accept `jobId` **or** `id`; `relay.evidence.get` / `getChunk` / `delete` accept `evidenceId` **or** `id`; `itsm.incident.get` accepts `id` **or** `number`.
- `p_opt_str` / `p_opt`: optional string, `None` when absent (or non-string).
- `p_bool(params, key, default)`: optional boolean with a default.
- `p_opt_i64` / `p_i64`: optional/required integer.
- Missing `sessionId` is **not** a validation error: `require_session` treats an empty/missing token as `SESSION_EXPIRED` / `"No session supplied"` (see §Auth model).

### Pagination / filter conventions

There is **no single pagination helper**; each module inlines its own `limit`/`offset` handling, with different defaults and caps. All list methods take `limit` (integer) and `offset` (integer, ≥ 0) as optional params, and list results are generally `{<items>, "total": <n>}` where `total` counts all matches ignoring limit/offset — except bare-array lists (see below).

| Module / methods | Default limit | Cap | Notes |
|---|---|---|---|
| ITSM incident/change lists (`itsm.rs`, e.g. `list_incidents` line 1330) | 50 (incidents), 100 (changes, line 6877) | 200 / 500 | Result includes `limit` and `offset` echoed back. |
| `events.list`, `events.dlq.list`, `itsm.outbox.list` (`events.rs:999, 1240, 1812`) | 50 | 200 | `events.list` result is `{events, total, limit, offset}`. `itsm.outbox.dispatch` uses `limit` default 100, cap 1000 (`events.rs:1446`). |
| Relay lists (`relay.rs:3799-3813`, `p_limit`/`p_offset`) | 100 | 500 | `relay.job.list` is `{jobs, total}`; `relay.evidence.list` is `{evidence, total}`. |
| Integration lists (`itsm_step7.rs:316-330`) | 50 | 200 | Out-of-range `limit` falls back to the default (filter, not clamp). |
| `search.query` (`search.rs:2650`) | 20 | 100 | `limit`/`offset` via `p_opt_i64`. |
| `workflow.listInstances` (`workflow.rs:3172`) | 50 | 200 | |
| `workflow.definition.list`, `search.mappings.list`, `relay.device.listCredentials` | — (no limit/offset) | — | Bare JSON arrays, no `total`. |

Filter conventions are per-method (exact-match string filters such as `status`/`state`, `recordType`, `groupId`/`ciId`); there is no shared filter language. `state` and `status` are aliases in `relay.job.list` (`state` preferred, `status` accepted).

## Auth / permission enforcement model

Enforcement is **per-handler, not in `dispatch`** — with two exceptions noted below. `dispatch` itself (`handlers.rs:628`) does no authentication: it routes by method name only. Each handler (or a helper it calls) obtains a session context first.

The single enforcement primitive is `Engine::require_session(params, method, required)` (`rust/src/engine.rs:761-886`):

1. It reads `params["sessionId"]` — the session token is a **param, not a header**. Empty/missing token → `SESSION_EXPIRED` (`"No session supplied"`).
2. It looks the token up by hash in `sessions` (`token_hash`, state `active`, `pending = 0`). Unknown, revoked, or **pending** (MFA / password-change) sessions → `SESSION_EXPIRED` (`"Session expired or revoked"`). Pending sessions can therefore call nothing except the flows that explicitly accept a pending token (`auth.mfaChallenge`, and the pending branch of `auth.changePassword` — see §auth).
3. Expired sessions (past `expires_at`, or idle longer than `policy.session_idle_minutes`) are revoked and return `SESSION_EXPIRED`.
4. The owning user must have `status = "active"`, else `ACCOUNT_DISABLED`.
5. **Password-change gate:** if the user is flagged `must_change_password`, every method except `auth.changePassword` and `auth.logout` fails with `PASSWORD_CHANGE_REQUIRED` — including calls made with a session created before the flag was set (engine.rs, Step 13 comment). A fresh login with the flag set never creates a usable session at all (see `auth.login`).
6. If `required` is `Some(perm)`, the caller's role-derived permissions must contain it, else `PERMISSION_DENIED` (`"Missing permission: <perm>"`) **and the denial is recorded** (`record_denial` — an access-decision row plus audit). `required = None` means "any valid session".
7. On success it refreshes `last_activity_at` and returns a `SessionCtx` (`id`, `username`, `roles`, `permissions`, `mfa_verified`).

Variants:

- `Engine::require_any(params, method, &[perms…])` (`engine.rs:888`): session first, then the caller needs **at least one** listed permission; otherwise a denial is recorded the same way. Used by the `aaa.*` read methods, `service_*` helpers, and `itsm.outbox.dispatch`.
- Module-local wrappers that resolve to a single permission: `require_admin` in `itsm_step9.rs:2159`, `itsm_step10.rs:148`, `itsm_step12.rs:124` all mean `intel:admin`; `require_integration_read` (`itsm_step7.rs:338-351`) means session + (`integration:admin` **or** `itsm.sync:manage`); `require_perm(actor, PERM_CHECKS_*)` in `checks.rs` enforces `checks:read` / `checks:manage` / `checks:publish` per method; `set_rule_enabled` enforces `events:manage`; `set_definition_enabled` enforces `workflow:manage`; the ITSM `load_for_write` family enforces the write permission of its record class (see the table notes).
- The two dispatch-level exceptions: the grouped `checks.*` / `textfsm.*` arm (`handlers.rs:1021-1043`) calls `require_session(params, method, None)` in the arm itself so every checks method has an actor, and the fine-grained `checks:*` permission is then enforced inside `checks.rs`. Inline arms in `dispatch` (list methods, `auth.logout`, `settings.set`, …) likewise call `require_session` / `require_any` in the arm body before delegating to a `list_*` helper that performs no auth of its own — the permission in the table for those rows is the arm's check, not the helper's.

### What happens for each failure class

| Call | Outcome |
|---|---|
| Unknown method name | JSON-RPC error `-32601` `Method not found: <method>` (from `main.rs`, before dispatch). |
| Known method, no/invalid/expired/revoked/pending `sessionId` (and the method is not a public entry point) | JSON-RPC `result` with `ok: false`, `error.code` `SESSION_EXPIRED`. |
| Valid session, missing required permission | `ok: false`, `error.code` `PERMISSION_DENIED`, denial recorded as an access decision + audit row. |
| Valid session, user flagged `must_change_password` (except `auth.changePassword` / `auth.logout`) | `ok: false`, `error.code` `PASSWORD_CHANGE_REQUIRED`. |
| Valid session, bad params | `ok: false`, `error.code` `VALIDATION_FAILED`. |
| Public entry points (`app.ping`, `app.getStatus`, `health.list`, `auth.setupFirstAdmin`, `auth.login`, `auth.mfaChallenge`) | No session required at all. `auth.setupFirstAdmin` additionally fails with `VALIDATION_FAILED` (`"First admin already exists"`) once any user exists. |

### Permission catalogue

`ALL_PERMISSIONS` (`rust/src/engine.rs:31-85`) contains **52** permissions. Admin holds all 52. The built-in roles (`BUILTIN_ROLES`, `engine.rs:88-…`):

- **Admin** — all 52.
- **Network Engineer-Operator** — 27, incl. `aaa.intent:read/write`, `aaa.apply:request`, `device:backup:read`, `itsm.incident:read/write`, `itsm.change:read/write/execute/verify`, `itsm.problem:read/write`, `itsm.request:read/write`, `itsm.cmdb:read/write`, `itsm.catalog:read`, `itsm.sla:read`, `itsm.knowledge:read/write`, `itsm.sync:manage`, `events:read`, `workflow:read`, `workflow:signal`, `relay:read`, `checks:read`, `checks:manage`. No user/role admin, no approvals, no `integration:admin`, no `checks:publish`.
- **Read-Only** — 15, incl. `aaa.intent:read`, `audit:read`, `device:backup:read`, the `:read` permission of each ITSM class, `events:read`, `workflow:read`, `relay:read`, `checks:read`.
- **Approver** — 10: `change:approve`, `aaa.intent:read`, `audit:read`, `device:backup:read`, `itsm.change:approve`, `itsm.change:read`, `itsm.approval:decide`, `itsm.request:read`, `itsm.knowledge:read`, `events:read`. Notably **no** `itsm.incident:read` (matrix OPEN-8, still open).

Permissions that exist in `ALL_PERMISSIONS` but are **not required by any method in this inventory** (dead / reserved): `device:backup:read` (no `device.*` method exists) and `secret:reference:read` / `secret:reference:manage` are required only by the `aaa.secrets.*` arm checks in `handlers.rs` (see the `aaa` table) — `device:backup:read` is held by roles but enforced nowhere in the RPC surface. `change:approve` (AAA) is required only by `aaa.approvals.approve/reject` (via `approvals_decide`, `handlers.rs:3387`).

## Complete method inventory

Handler locations are the handler function definition (`file:line`); for inline `dispatch` arms the line is the arm in `handlers.rs`. "session-only" means `require_session(…, None)` — any valid session, no specific permission. "any of A, B" means `require_any` with that list. Permissions in parentheses after a permission name name the helper that enforces it (e.g. `via load_for_write`).

### `app.*` — 2 methods

| Method | Handler | Permission |
|---|---|---|
| `app.getStatus` | inline in `dispatch` — `rust/src/handlers.rs:632` | — (public, no session) |
| `app.ping` | inline in `dispatch` — `rust/src/handlers.rs:631` | — (public, no session) |

### `health.*` — 1 methods

| Method | Handler | Permission |
|---|---|---|
| `health.list` | inline in `dispatch` — `rust/src/handlers.rs:643` | — (public, no session) |

### `auth.*` — 11 methods

| Method | Handler | Permission |
|---|---|---|
| `auth.adminResetMfa` | `admin_reset_mfa` — `rust/src/handlers.rs:2257` | `user:admin` |
| `auth.adminResetPassword` | `admin_reset_password` — `rust/src/handlers.rs:2190` | `user:admin` |
| `auth.changePassword` | `change_password` — `rust/src/handlers.rs:1819` | session-only |
| `auth.login` | `login` — `rust/src/handlers.rs:1415` | — (public, no session) |
| `auth.logout` | inline in `dispatch` — `rust/src/handlers.rs:674` | session-only |
| `auth.me` | `auth_me` — `rust/src/handlers.rs:2156` | session-only |
| `auth.mfaChallenge` | `mfa_challenge` — `rust/src/handlers.rs:1653` | — (public, no session) |
| `auth.regenerateRecoveryCodes` | `regenerate_recovery_codes` — `rust/src/handlers.rs:2101` | session-only |
| `auth.setupFirstAdmin` | `setup_first_admin` — `rust/src/handlers.rs:1349` | — (public, no session) |
| `auth.setupMfa` | `setup_mfa` — `rust/src/handlers.rs:2029` | session-only |
| `auth.verifyMfaSetup` | `verify_mfa_setup` — `rust/src/handlers.rs:2056` | session-only |

### `users.*` — 7 methods

| Method | Handler | Permission |
|---|---|---|
| `users.create` | `users_create` — `rust/src/handlers.rs:2306` | `user:admin` |
| `users.delete` | `users_delete` — `rust/src/handlers.rs:2598` | `user:admin` |
| `users.list` | inline in `dispatch` — `rust/src/handlers.rs:706` | any of `user:admin`, `aaa.intent:read` |
| `users.reactivate` | `users_set_status` — `rust/src/handlers.rs:2532` | `user:admin` |
| `users.revokeSessions` | inline in `dispatch` — `rust/src/handlers.rs:717` | `user:admin` |
| `users.suspend` | `users_set_status` — `rust/src/handlers.rs:2532` | `user:admin` |
| `users.update` | `users_update` — `rust/src/handlers.rs:2372` | `user:admin` |

### `roles.*` — 4 methods

| Method | Handler | Permission |
|---|---|---|
| `roles.create` | `roles_create` — `rust/src/handlers.rs:2680` | `role:admin` |
| `roles.delete` | `roles_delete` — `rust/src/handlers.rs:2824` | `role:admin` |
| `roles.list` | `list_roles` — `rust/src/handlers.rs:2641` | any of `role:admin`, `aaa.intent:read` |
| `roles.update` | `roles_update` — `rust/src/handlers.rs:2736` | `role:admin` |

### `sessions.*` — 3 methods

| Method | Handler | Permission |
|---|---|---|
| `sessions.list` | `list_sessions` — `rust/src/handlers.rs:2891` | any of `session:revoke`, `user:admin` |
| `sessions.revoke` | `sessions_revoke` — `rust/src/handlers.rs:2944` | session-only |
| `sessions.revokeAll` | `sessions_revoke_all` — `rust/src/handlers.rs:2986` | `session:revoke` |

### `audit.*` — 2 methods

| Method | Handler | Permission |
|---|---|---|
| `audit.list` | `list_audit` — `rust/src/handlers.rs:3040` | `audit:read` |
| `audit.verifyChain` | inline in `dispatch` — `rust/src/handlers.rs:762` | `audit:read` |

### `policies.*` — 2 methods

| Method | Handler | Permission |
|---|---|---|
| `policies.getAuth` | inline in `dispatch` — `rust/src/handlers.rs:773` | any of `policy:admin`, `aaa.intent:read` |
| `policies.setAuth` | `policies_set_auth` — `rust/src/handlers.rs:3094` | `policy:admin` |

### `settings.*` — 2 methods

| Method | Handler | Permission |
|---|---|---|
| `settings.get` | `settings_get` — `rust/src/handlers.rs:4416` | session-only |
| `settings.set` | inline in `dispatch` — `rust/src/handlers.rs:853` | `policy:admin` |

### `aaa.*` — 35 methods

| Method | Handler | Permission |
|---|---|---|
| `aaa.accessDecisions.list` | `list_access_decisions` — `rust/src/handlers.rs:4139` | any of `audit:read`, `aaa.intent:read` |
| `aaa.accounting.list` | `list_accounting` — `rust/src/handlers.rs:4131` | any of `audit:read`, `aaa.intent:read` |
| `aaa.approvals.approve` | `approvals_decide` — `rust/src/handlers.rs:3381` | `change:approve` |
| `aaa.approvals.list` | `list_approvals` — `rust/src/handlers.rs:3313` | `aaa.intent:read` |
| `aaa.approvals.reject` | `approvals_decide` — `rust/src/handlers.rs:3381` | `change:approve` |
| `aaa.approvals.request` | `approvals_request` — `rust/src/handlers.rs:3355` | `aaa.apply:request` |
| `aaa.groups.create` | `groups_create` — `rust/src/handlers.rs:3991` | `service:admin` |
| `aaa.groups.delete` | `groups_delete` — `rust/src/handlers.rs:4102` | `service:admin` |
| `aaa.groups.list` | `list_groups` — `rust/src/handlers.rs:3950` | any of `service:admin`, `aaa.intent:read` |
| `aaa.groups.update` | `groups_update` — `rust/src/handlers.rs:4022` | `service:admin` |
| `aaa.policies.create` | `aaa_policy_create` — `rust/src/handlers.rs:3198` | `aaa.intent:write` |
| `aaa.policies.list` | `list_aaa_policies` — `rust/src/handlers.rs:3167` | `aaa.intent:read` |
| `aaa.policies.update` | `aaa_policy_update` — `rust/src/handlers.rs:3231` | `aaa.intent:write` |
| `aaa.radius.addClient` | `service_add_client` — `rust/src/handlers.rs:3593` | `service:admin` |
| `aaa.radius.disableClient` | `service_disable_client` — `rust/src/handlers.rs:3780` | `service:admin` |
| `aaa.radius.getConfig` | `service_get_config` — `rust/src/handlers.rs:3450` | any of `service:admin`, `aaa.intent:read` |
| `aaa.radius.listAccounting` | `service_list_accounting` — `rust/src/handlers.rs:3931` | any of `service:admin`, `audit:read`, `aaa.intent:read` |
| `aaa.radius.listClients` | `service_list_clients` — `rust/src/handlers.rs:3527` | any of `service:admin`, `aaa.intent:read` |
| `aaa.radius.rotateClientSecret` | `service_rotate_client_secret` — `rust/src/handlers.rs:3824` | `service:admin` |
| `aaa.radius.setConfig` | `service_set_config` — `rust/src/handlers.rs:3471` | `service:admin` |
| `aaa.radius.updateClient` | `service_update_client` — `rust/src/handlers.rs:3652` | `service:admin` |
| `aaa.secrets.create` | `secrets_create` — `rust/src/handlers.rs:4288` | `secret:reference:manage` |
| `aaa.secrets.delete` | `secrets_delete` — `rust/src/handlers.rs:4376` | `secret:reference:manage` |
| `aaa.secrets.list` | `list_secrets` — `rust/src/handlers.rs:4258` | `secret:reference:read` |
| `aaa.secrets.rotate` | `secrets_rotate` — `rust/src/handlers.rs:4329` | `secret:reference:manage` |
| `aaa.securityEvents.acknowledge` | `acknowledge_security_event` — `rust/src/handlers.rs:4208` | any of `audit:read`, `aaa.intent:read` |
| `aaa.securityEvents.list` | `list_security_events` — `rust/src/handlers.rs:4167` | any of `audit:read`, `aaa.intent:read` |
| `aaa.tacacs.addClient` | `service_add_client` — `rust/src/handlers.rs:3593` | `service:admin` |
| `aaa.tacacs.disableClient` | `service_disable_client` — `rust/src/handlers.rs:3780` | `service:admin` |
| `aaa.tacacs.getConfig` | `service_get_config` — `rust/src/handlers.rs:3450` | any of `service:admin`, `aaa.intent:read` |
| `aaa.tacacs.listAccounting` | `service_list_accounting` — `rust/src/handlers.rs:3931` | any of `service:admin`, `audit:read`, `aaa.intent:read` |
| `aaa.tacacs.listClients` | `service_list_clients` — `rust/src/handlers.rs:3527` | any of `service:admin`, `aaa.intent:read` |
| `aaa.tacacs.rotateClientSecret` | `service_rotate_client_secret` — `rust/src/handlers.rs:3824` | `service:admin` |
| `aaa.tacacs.setConfig` | `service_set_config` — `rust/src/handlers.rs:3471` | `service:admin` |
| `aaa.tacacs.updateClient` | `service_update_client` — `rust/src/handlers.rs:3652` | `service:admin` |

### `itsm.*` — 173 methods

| Method | Handler | Permission |
|---|---|---|
| `itsm.approval.decide` | `itsm_step4::decide_approval` — `rust/src/itsm_step4.rs:1257` | session-only |
| `itsm.approval.get` | `itsm_step4::get_approval` — `rust/src/itsm_step4.rs:1251` | `itsm.approval:decide` |
| `itsm.approval.list` | `itsm_step4::list_approvals` — `rust/src/itsm_step4.rs:1221` | `itsm.approval:decide` |
| `itsm.approval.revoke` | `itsm_step4::revoke_approval` — `rust/src/itsm_step4.rs:1262` | `itsm.approval:decide` |
| `itsm.catalog.activate` | `itsm_step4::activate_catalog_item` — `rust/src/itsm_step4.rs:3859` | `itsm.catalog:write` |
| `itsm.catalog.create` | `itsm_step4::create_catalog_item` — `rust/src/itsm_step4.rs:3591` | `itsm.catalog:write` |
| `itsm.catalog.deactivate` | `itsm_step4::deactivate_catalog_item` — `rust/src/itsm_step4.rs:3821` | `itsm.catalog:write` |
| `itsm.catalog.get` | `itsm_step4::get_catalog_item` — `rust/src/itsm_step4.rs:3555` | `itsm.catalog:read` |
| `itsm.catalog.list` | `itsm_step4::list_catalog` — `rust/src/itsm_step4.rs:3521` | `itsm.catalog:read` |
| `itsm.catalog.listCategories` | `itsm_step4::list_catalog_categories` — `rust/src/itsm_step4.rs:3570` | `itsm.catalog:read` |
| `itsm.catalog.order` | `itsm_step4::order_catalog_item` — `rust/src/itsm_step4.rs:4104` | `itsm.request:write` |
| `itsm.catalog.update` | `itsm_step4::update_catalog_item` — `rust/src/itsm_step4.rs:3742` | `itsm.catalog:write` |
| `itsm.change.addAttachment` | `itsm::add_change_attachment` — `rust/src/itsm.rs:10228` | `itsm.change:write` |
| `itsm.change.addCalendarEntry` | `itsm::add_calendar_entry` — `rust/src/itsm.rs:10430` | `itsm.change:write` |
| `itsm.change.addComment` | `itsm::add_change_comment` — `rust/src/itsm.rs:9911` | `itsm.change:write` |
| `itsm.change.addLink` | `itsm::add_change_link` — `rust/src/itsm.rs:10022` | `itsm.change:write` |
| `itsm.change.addWorkNote` | `itsm::add_change_comment` — `rust/src/itsm.rs:9911` | `itsm.change:write` |
| `itsm.change.cancel` | `itsm::cancel_change` — `rust/src/itsm.rs:9887` | `itsm.change:write` |
| `itsm.change.checkConflicts` | `itsm::check_conflicts` — `rust/src/itsm.rs:8620` | `itsm.change:read` |
| `itsm.change.close` | `itsm::close_change` — `rust/src/itsm.rs:9867` | `itsm.change:write` |
| `itsm.change.completePrecheck` | `itsm::complete_precheck` — `rust/src/itsm.rs:9077` | `itsm.change:execute` |
| `itsm.change.create` | `itsm::create_change` — `rust/src/itsm.rs:6807` | `itsm.change:write` |
| `itsm.change.createFromIncident` | `itsm::create_change_from_incident` — `rust/src/itsm.rs:6827` | `itsm.change:write` |
| `itsm.change.createTemplate` | `itsm::create_change_template` — `rust/src/itsm.rs:10587` | `itsm.change:write` |
| `itsm.change.deactivateTemplate` | `itsm::deactivate_change_template` — `rust/src/itsm.rs:10704` | `itsm.change:write` |
| `itsm.change.decideApproval` | `itsm::decide_approval` — `rust/src/itsm.rs:8105` | `itsm.change:approve` |
| `itsm.change.delete` | `itsm::delete_change` — `rust/src/itsm.rs:10381` | `itsm.record:delete` |
| `itsm.change.dryRun` | `itsm::dry_run_change` — `rust/src/itsm.rs:9243` | `itsm.change:execute` |
| `itsm.change.execute` | `itsm::execute_change` — `rust/src/itsm.rs:9311` | `itsm.change:execute` |
| `itsm.change.get` | `itsm::get_change` — `rust/src/itsm.rs:6850` | `itsm.change:read` |
| `itsm.change.getTemplate` | `itsm::get_change_template` — `rust/src/itsm.rs:10696` | `itsm.change:read` |
| `itsm.change.list` | `itsm::list_changes` — `rust/src/itsm.rs:6860` | `itsm.change:read` |
| `itsm.change.listActivities` | `itsm::list_change_activities` — `rust/src/itsm.rs:9985` | `itsm.change:read` |
| `itsm.change.listAttachments` | `itsm::list_change_attachments` — `rust/src/itsm.rs:10287` | `itsm.change:read` |
| `itsm.change.listCalendar` | `itsm::list_change_calendar` — `rust/src/itsm.rs:10494` | `itsm.change:read` |
| `itsm.change.listTemplates` | `itsm::list_change_templates` — `rust/src/itsm.rs:10676` | `itsm.change:read` |
| `itsm.change.recordBackup` | `itsm::record_backup` — `rust/src/itsm.rs:9195` | `itsm.change:execute` |
| `itsm.change.recordExecution` | `itsm::record_execution` — `rust/src/itsm.rs:9493` | `itsm.change:execute` |
| `itsm.change.removeLink` | `itsm::remove_change_link` — `rust/src/itsm.rs:10139` | `itsm.change:write` |
| `itsm.change.requestApproval` | `itsm::request_approval` — `rust/src/itsm.rs:7917` | `itsm.change:write` |
| `itsm.change.revokeApproval` | `itsm::revoke_approval` — `rust/src/itsm.rs:8459` | `itsm.change:approve` |
| `itsm.change.rollback` | `itsm::rollback_change` — `rust/src/itsm.rs:9651` | `itsm.change:execute` |
| `itsm.change.schedule` | `itsm::schedule_change` — `rust/src/itsm.rs:8561` | `itsm.change:write` |
| `itsm.change.setCustomFieldValue` | `itsm::set_change_custom_field_value` — `rust/src/itsm.rs:10330` | `itsm.change:write` |
| `itsm.change.startPrecheck` | `itsm::start_precheck` — `rust/src/itsm.rs:8994` | `itsm.change:execute` |
| `itsm.change.transition` | `itsm::transition_change` — `rust/src/itsm.rs:7762` | `itsm.change:write` |
| `itsm.change.update` | `itsm::update_change` — `rust/src/itsm.rs:7011` | `itsm.change:write` |
| `itsm.change.verify` | `itsm::verify_change` — `rust/src/itsm.rs:9728` | `itsm.change:verify` |
| `itsm.cmdb.addRelationship` | `itsm_step4::add_relationship` — `rust/src/itsm_step4.rs:6217` | `itsm.cmdb:write` |
| `itsm.cmdb.blastRadius` | `itsm_step4::cmdb_blast_radius` — `rust/src/itsm_step4.rs:6563` | `itsm.cmdb:read` |
| `itsm.cmdb.createCi` | `itsm_step4::create_ci` — `rust/src/itsm_step4.rs:5554` | `itsm.cmdb:write` |
| `itsm.cmdb.createClass` | `itsm_step4::create_cmdb_class` — `rust/src/itsm_step4.rs:5173` | `itsm.cmdb:write` |
| `itsm.cmdb.deleteCi` | `itsm_step4::delete_ci` — `rust/src/itsm_step4.rs:6123` | `itsm.record:delete` |
| `itsm.cmdb.findDuplicates` | `itsm_step4::find_cmdb_duplicates` — `rust/src/itsm_step4.rs:6641` | `itsm.cmdb:read` |
| `itsm.cmdb.getCi` | `itsm_step4::get_ci` — `rust/src/itsm_step4.rs:5689` | `itsm.cmdb:read` |
| `itsm.cmdb.getClass` | `itsm_step4::get_cmdb_class` — `rust/src/itsm_step4.rs:5167` | `itsm.cmdb:read` |
| `itsm.cmdb.listCis` | `itsm_step4::list_cis` — `rust/src/itsm_step4.rs:5699` | `itsm.cmdb:read` |
| `itsm.cmdb.listClasses` | `itsm_step4::list_cmdb_classes` — `rust/src/itsm_step4.rs:5144` | `itsm.cmdb:read` |
| `itsm.cmdb.listReconConflicts` | `itsm_step4::list_recon_conflicts` — `rust/src/itsm_step4.rs:7125` | `itsm.cmdb:read` |
| `itsm.cmdb.listRelationships` | `itsm_step4::list_relationships` — `rust/src/itsm_step4.rs:6360` | `itsm.cmdb:read` |
| `itsm.cmdb.mergeCis` | `itsm_step4::merge_cis` — `rust/src/itsm_step4.rs:6706` | `itsm.cmdb:write` |
| `itsm.cmdb.reconcileCandidate` | `itsm_step4::reconcile_ci_candidate` — `rust/src/itsm_step4.rs:6869` | `itsm.cmdb:write` |
| `itsm.cmdb.removeRelationship` | `itsm_step4::remove_relationship` — `rust/src/itsm_step4.rs:6316` | `itsm.cmdb:write` |
| `itsm.cmdb.resolveReconConflict` | `itsm_step4::resolve_recon_conflict` — `rust/src/itsm_step4.rs:7173` | `itsm.cmdb:write` |
| `itsm.cmdb.setCustomFieldValue` | `itsm_step4::set_custom_field_value` — `rust/src/itsm_step4.rs:7250` | session-only |
| `itsm.cmdb.topology` | `itsm_step4::cmdb_topology` — `rust/src/itsm_step4.rs:6409` | `itsm.cmdb:read` |
| `itsm.cmdb.transitionCi` | `itsm_step4::transition_ci` — `rust/src/itsm_step4.rs:5988` | `itsm.cmdb:write` (via `load_ci_for_write`) |
| `itsm.cmdb.updateCi` | `itsm_step4::update_ci` — `rust/src/itsm_step4.rs:5765` | `itsm.cmdb:write` (via `load_ci_for_write`) |
| `itsm.customField.createDefinition` | `itsm::create_custom_field_def` — `rust/src/itsm.rs:4028` | `itsm.custom-fields:manage` |
| `itsm.customField.deprecateDefinition` | `itsm::deprecate_custom_field_def` — `rust/src/itsm.rs:4328` | `itsm.custom-fields:manage` |
| `itsm.customField.listDefinitions` | `itsm::list_custom_field_defs` — `rust/src/itsm.rs:4003` | any of `itsm.custom-fields:manage`, `itsm.incident:read`, `itsm.change:read` |
| `itsm.customField.migrateValues` | `itsm::migrate_custom_field_values` — `rust/src/itsm.rs:4381` | `itsm.custom-fields:manage` |
| `itsm.customField.updateDefinition` | `itsm::update_custom_field_def` — `rust/src/itsm.rs:4192` | `itsm.custom-fields:manage` |
| `itsm.incident.addAttachment` | `itsm::add_attachment` — `rust/src/itsm.rs:3095` | `itsm.incident:write` (via `load_for_write`) |
| `itsm.incident.addComment` | `itsm::add_comment` — `rust/src/itsm.rs:2909` | `itsm.incident:write` (via `load_for_write`) |
| `itsm.incident.addLink` | `itsm::add_link` — `rust/src/itsm.rs:3175` | `itsm.incident:write` (via `load_for_write`) |
| `itsm.incident.addWatcher` | `itsm::add_watcher` — `rust/src/itsm.rs:3006` | `itsm.incident:write` (via `load_for_write`) |
| `itsm.incident.addWorkNote` | `itsm::add_comment` — `rust/src/itsm.rs:2909` | `itsm.incident:write` (via `load_for_write`) |
| `itsm.incident.assign` | `itsm::assign_incident` — `rust/src/itsm.rs:2604` | `itsm.incident:write` (via `load_for_write`) |
| `itsm.incident.cancel` | `itsm::cancel_incident` — `rust/src/itsm.rs:2588` | `itsm.incident:write` (via `load_for_write`) |
| `itsm.incident.clearMajor` | `itsm::clear_major_incident` — `rust/src/itsm.rs:2848` | `itsm.incident:write` (via `load_for_write`) |
| `itsm.incident.close` | `itsm::close_incident` — `rust/src/itsm.rs:2552` | `itsm.incident:write` (via `load_for_write`) |
| `itsm.incident.create` | `itsm::create_incident` — `rust/src/itsm.rs:1495` | `itsm.incident:write` |
| `itsm.incident.declareMajor` | `itsm::declare_major_incident` — `rust/src/itsm.rs:2788` | `itsm.incident:write` (via `load_for_write`) |
| `itsm.incident.delete` | `itsm::delete_incident` — `rust/src/itsm.rs:3351` | `itsm.record:delete` |
| `itsm.incident.escalate` | `itsm::escalate_incident` — `rust/src/itsm.rs:2684` | `itsm.incident:write` (via `load_for_write`) |
| `itsm.incident.get` | `itsm::get_incident` — `rust/src/itsm.rs:1303` | `itsm.incident:read` |
| `itsm.incident.list` | `itsm::list_incidents` — `rust/src/itsm.rs:1313` | `itsm.incident:read` |
| `itsm.incident.listActivities` | `itsm::list_activities` — `rust/src/itsm.rs:1408` | `itsm.incident:read` |
| `itsm.incident.listAttachments` | `itsm::list_attachments` — `rust/src/itsm.rs:1448` | `itsm.incident:read` |
| `itsm.incident.removeLink` | `itsm::remove_link` — `rust/src/itsm.rs:3284` | `itsm.incident:write` (via `load_for_write`) |
| `itsm.incident.removeWatcher` | `itsm::remove_watcher` — `rust/src/itsm.rs:3051` | `itsm.incident:write` (via `load_for_write`) |
| `itsm.incident.reopen` | `itsm::reopen_incident` — `rust/src/itsm.rs:2564` | `itsm.incident:write` (via `load_for_write`) |
| `itsm.incident.resolve` | `itsm::resolve_incident` — `rust/src/itsm.rs:2534` | `itsm.incident:write` (via `load_for_write`) |
| `itsm.incident.setCustomFieldValue` | `itsm::set_custom_field_value` — `rust/src/itsm.rs:4462` | `itsm.incident:write` (via `load_for_write`) |
| `itsm.incident.transition` | `itsm::transition_incident` — `rust/src/itsm.rs:2504` | `itsm.incident:write` (via `load_for_write`) |
| `itsm.incident.update` | `itsm::update_incident` — `rust/src/itsm.rs:1676` | `itsm.incident:write` |
| `itsm.knowledge.addFeedback` | `itsm_step4::add_knowledge_feedback` — `rust/src/itsm_step4.rs:9643` | `itsm.knowledge:read` |
| `itsm.knowledge.archive` | `itsm_step4::archive_knowledge` — `rust/src/itsm_step4.rs:9610` | `itsm.knowledge:write` |
| `itsm.knowledge.create` | `itsm_step4::create_knowledge` — `rust/src/itsm_step4.rs:9146` | `itsm.knowledge:write` |
| `itsm.knowledge.delete` | `itsm_step4::delete_knowledge` — `rust/src/itsm_step4.rs:9787` | `itsm.record:delete` |
| `itsm.knowledge.expire` | `itsm_step4::expire_knowledge` — `rust/src/itsm_step4.rs:9625` | `itsm.knowledge:write` |
| `itsm.knowledge.get` | `itsm_step4::get_knowledge` — `rust/src/itsm_step4.rs:9235` | `itsm.knowledge:read` |
| `itsm.knowledge.linkRecord` | `itsm_step4::link_knowledge_record` — `rust/src/itsm_step4.rs:9704` | `itsm.knowledge:write` |
| `itsm.knowledge.list` | `itsm_step4::list_knowledge` — `rust/src/itsm_step4.rs:9246` | `itsm.knowledge:read` |
| `itsm.knowledge.listRevisions` | `itsm_step4::list_knowledge_revisions` — `rust/src/itsm_step4.rs:9762` | `itsm.knowledge:read` |
| `itsm.knowledge.publish` | `itsm_step4::publish_knowledge` — `rust/src/itsm_step4.rs:9461` | `itsm.knowledge:write` |
| `itsm.knowledge.requestApproval` | `itsm_step4::request_knowledge_approval` — `rust/src/itsm_step4.rs:9563` | `itsm.knowledge:write` |
| `itsm.knowledge.submitForReview` | `itsm_step4::submit_knowledge_for_review` — `rust/src/itsm_step4.rs:9436` | `itsm.knowledge:write` |
| `itsm.knowledge.update` | `itsm_step4::update_knowledge` — `rust/src/itsm_step4.rs:9282` | `itsm.knowledge:write` |
| `itsm.outbox.discard` | `events::outbox_discard` — `rust/src/events.rs:1675` | `events:manage` |
| `itsm.outbox.dispatch` | `events::outbox_dispatch` — `rust/src/events.rs:1440` | any of `events:manage`, `itsm.incident:write` |
| `itsm.outbox.list` | `events::outbox_list` — `rust/src/events.rs:1229` | `events:read` |
| `itsm.outbox.replay` | `events::outbox_replay` — `rust/src/events.rs:1722` | `events:manage` |
| `itsm.outbox.retry` | `events::outbox_retry` — `rust/src/events.rs:1636` | `events:manage` |
| `itsm.outbox.status` | `events::outbox_status` — `rust/src/events.rs:1184` | `events:read` |
| `itsm.problem.addActionItem` | `itsm_step4::add_problem_action_item` — `rust/src/itsm_step4.rs:2736` | `itsm.problem:write` (via `load_problem_for_write`) |
| `itsm.problem.addComment` | `itsm_step4::add_problem_comment` — `rust/src/itsm_step4.rs:2937` | `itsm.problem:write` (via `load_problem_for_write`) |
| `itsm.problem.addEvidence` | `itsm_step4::add_problem_evidence` — `rust/src/itsm_step4.rs:2838` | `itsm.problem:write` (via `load_problem_for_write`) |
| `itsm.problem.addWorkaround` | `itsm_step4::add_workaround` — `rust/src/itsm_step4.rs:2560` | `itsm.problem:write` (via `load_problem_for_write`) |
| `itsm.problem.assign` | `itsm_step4::assign_problem` — `rust/src/itsm_step4.rs:2377` | `itsm.problem:write` (via `load_problem_for_write`) |
| `itsm.problem.cancel` | `itsm_step4::cancel_problem` — `rust/src/itsm_step4.rs:2360` | `itsm.problem:write` (via `load_problem_for_write`) |
| `itsm.problem.close` | `itsm_step4::close_problem` — `rust/src/itsm_step4.rs:2326` | `itsm.problem:write` (via `load_problem_for_write`) |
| `itsm.problem.create` | `itsm_step4::create_problem` — `rust/src/itsm_step4.rs:1774` | `itsm.problem:write` |
| `itsm.problem.createFromIncidents` | `itsm_step4::create_problem_from_incidents` — `rust/src/itsm_step4.rs:1863` | `itsm.problem:write` |
| `itsm.problem.createKnowledgeDraft` | `itsm_step4::create_knowledge_draft_from_problem` — `rust/src/itsm_step4.rs:3037` | `itsm.problem:write` (via `load_problem_for_write`) |
| `itsm.problem.delete` | `itsm_step4::delete_problem` — `rust/src/itsm_step4.rs:2992` | `itsm.record:delete` |
| `itsm.problem.get` | `itsm_step4::get_problem` — `rust/src/itsm_step4.rs:1934` | `itsm.problem:read` |
| `itsm.problem.linkChange` | `itsm_step4::link_problem_change` — `rust/src/itsm_step4.rs:2884` | `itsm.problem:write` (via `load_problem_for_write`) |
| `itsm.problem.linkIncident` | `itsm_step4::link_problem_incident` — `rust/src/itsm_step4.rs:2604` | `itsm.problem:write` (via `load_problem_for_write`) |
| `itsm.problem.list` | `itsm_step4::list_problems` — `rust/src/itsm_step4.rs:1947` | `itsm.problem:read` |
| `itsm.problem.listActivities` | `itsm_step4::list_problem_activities` — `rust/src/itsm_step4.rs:2978` | `itsm.problem:read` |
| `itsm.problem.markKnownError` | `itsm_step4::mark_known_error` — `rust/src/itsm_step4.rs:2483` | `itsm.problem:write` (via `load_problem_for_write`) |
| `itsm.problem.recordRootCause` | `itsm_step4::record_root_cause` — `rust/src/itsm_step4.rs:2417` | `itsm.problem:write` (via `load_problem_for_write`) |
| `itsm.problem.recurrence` | `itsm_step4::problem_recurrence` — `rust/src/itsm_step4.rs:2719` | `itsm.problem:read` |
| `itsm.problem.reopen` | `itsm_step4::reopen_problem` — `rust/src/itsm_step4.rs:2343` | `itsm.problem:write` (via `load_problem_for_write`) |
| `itsm.problem.resolve` | `itsm_step4::resolve_problem` — `rust/src/itsm_step4.rs:2307` | `itsm.problem:write` (via `load_problem_for_write`) |
| `itsm.problem.transition` | `itsm_step4::transition_problem` — `rust/src/itsm_step4.rs:2296` | `itsm.problem:write` (via `load_problem_for_write`) |
| `itsm.problem.unlinkIncident` | `itsm_step4::unlink_problem_incident` — `rust/src/itsm_step4.rs:2653` | `itsm.problem:write` (via `load_problem_for_write`) |
| `itsm.problem.update` | `itsm_step4::update_problem` — `rust/src/itsm_step4.rs:1999` | `itsm.problem:write` (via `load_problem_for_write`) |
| `itsm.problem.updateActionItem` | `itsm_step4::update_problem_action_item` — `rust/src/itsm_step4.rs:2789` | `itsm.problem:write` (via `load_problem_for_write`) |
| `itsm.request.addAttachment` | `itsm_step4::add_request_attachment` — `rust/src/itsm_step4.rs:4768` | `itsm.request:write` (via `load_request_for_write`) |
| `itsm.request.addComment` | `itsm_step4::add_request_comment` — `rust/src/itsm_step4.rs:4727` | `itsm.request:write` (via `load_request_for_write`) |
| `itsm.request.cancel` | `itsm_step4::cancel_request` — `rust/src/itsm_step4.rs:4720` | `itsm.request:write` (via `load_request_for_write`) |
| `itsm.request.close` | `itsm_step4::close_request` — `rust/src/itsm_step4.rs:4706` | `itsm.request:write` (via `load_request_for_write`) |
| `itsm.request.create` | `itsm_step4::create_request` — `rust/src/itsm_step4.rs:3951` | `itsm.request:write` |
| `itsm.request.createChange` | `itsm_step4::create_change_from_request` — `rust/src/itsm_step4.rs:4919` | `itsm.request:write` (via `load_request_for_write`) |
| `itsm.request.decideApproval` | `itsm_step4::decide_request_approval` — `rust/src/itsm_step4.rs:4478` | session-only |
| `itsm.request.delete` | `itsm_step4::delete_request` — `rust/src/itsm_step4.rs:4874` | `itsm.record:delete` |
| `itsm.request.fulfil` | `itsm_step4::fulfil_request` — `rust/src/itsm_step4.rs:4700` | `itsm.request:write` (via `load_request_for_write`) |
| `itsm.request.get` | `itsm_step4::get_request` — `rust/src/itsm_step4.rs:4126` | `itsm.request:read` |
| `itsm.request.list` | `itsm_step4::list_requests` — `rust/src/itsm_step4.rs:4136` | `itsm.request:read` |
| `itsm.request.listActivities` | `itsm_step4::list_request_activities` — `rust/src/itsm_step4.rs:4860` | `itsm.request:read` |
| `itsm.request.listAttachments` | `itsm_step4::list_request_attachments` — `rust/src/itsm_step4.rs:4819` | `itsm.request:read` |
| `itsm.request.reopen` | `itsm_step4::reopen_request` — `rust/src/itsm_step4.rs:4713` | `itsm.request:write` (via `load_request_for_write`) |
| `itsm.request.requestApproval` | `itsm_step4::request_approval` — `rust/src/itsm_step4.rs:4392` | `itsm.request:write` (via `load_request_for_write`) |
| `itsm.request.startFulfilment` | `itsm_step4::start_fulfilment` — `rust/src/itsm_step4.rs:4503` | `itsm.request:write` (via `load_request_for_write`) |
| `itsm.request.transition` | `itsm_step4::transition_request` — `rust/src/itsm_step4.rs:4374` | `itsm.request:write` (via `load_request_for_write`) |
| `itsm.request.triage` | `itsm_step4::triage_request` — `rust/src/itsm_step4.rs:4385` | `itsm.request:write` (via `load_request_for_write`) |
| `itsm.request.updateTask` | `itsm_step4::update_request_task` — `rust/src/itsm_step4.rs:4606` | `itsm.request:write` (via `load_request_for_write`) |
| `itsm.sla.createCalendar` | `itsm_step4::create_sla_calendar` — `rust/src/itsm_step4.rs:8073` | `itsm.sla:manage` |
| `itsm.sla.createPolicy` | `itsm_step4::create_sla_policy` — `rust/src/itsm_step4.rs:7727` | `itsm.sla:manage` |
| `itsm.sla.deactivatePolicy` | `itsm_step4::deactivate_sla_policy` — `rust/src/itsm_step4.rs:7892` | `itsm.sla:manage` |
| `itsm.sla.evaluate` | `itsm_step4::evaluate_sla` — `rust/src/itsm_step4.rs:8355` | `itsm.sla:read` |
| `itsm.sla.getCalendar` | `itsm_step4::get_sla_calendar` — `rust/src/itsm_step4.rs:7957` | `itsm.sla:read` |
| `itsm.sla.getPolicy` | `itsm_step4::get_sla_policy` — `rust/src/itsm_step4.rs:7690` | `itsm.sla:read` |
| `itsm.sla.listCalendars` | `itsm_step4::list_sla_calendars` — `rust/src/itsm_step4.rs:7929` | `itsm.sla:read` |
| `itsm.sla.listEvaluations` | `itsm_step4::list_sla_evaluations` — `rust/src/itsm_step4.rs:8671` | `itsm.sla:read` |
| `itsm.sla.listPolicies` | `itsm_step4::list_sla_policies` — `rust/src/itsm_step4.rs:7650` | `itsm.sla:read` |
| `itsm.sla.pause` | `itsm_step4::pause_sla` — `rust/src/itsm_step4.rs:8724` | `itsm.sla:manage` |
| `itsm.sla.resume` | `itsm_step4::resume_sla` — `rust/src/itsm_step4.rs:8780` | `itsm.sla:manage` |
| `itsm.sla.updateCalendar` | `itsm_step4::update_sla_calendar` — `rust/src/itsm_step4.rs:8142` | `itsm.sla:manage` |
| `itsm.sla.updatePolicy` | `itsm_step4::update_sla_policy` — `rust/src/itsm_step4.rs:7811` | `itsm.sla:manage` |

### `events.*` — 14 methods

| Method | Handler | Permission |
|---|---|---|
| `events.dlq.list` | `events::dlq_list` — `rust/src/events.rs:1800` | `events:read` |
| `events.get` | `events::get_event` — `rust/src/events.rs:1029` | `events:read` |
| `events.kafka.configure` | `events::kafka_configure` — `rust/src/events.rs:2728` | `events:manage` |
| `events.kafka.status` | `events::kafka_status` — `rust/src/events.rs:2691` | `events:read` |
| `events.list` | `events::list_events` — `rust/src/events.rs:947` | `events:read` |
| `events.rules.create` | `events::create_rule` — `rust/src/events.rs:2503` | `events:manage` |
| `events.rules.disable` | `events::disable_rule` — `rust/src/events.rs:2618` | `events:manage (via `set_rule_enabled`)` |
| `events.rules.enable` | `events::enable_rule` — `rust/src/events.rs:2614` | `events:manage (via `set_rule_enabled`)` |
| `events.rules.get` | `events::get_rule` — `rust/src/events.rs:2443` | `events:read` |
| `events.rules.list` | `events::list_rules` — `rust/src/events.rs:2425` | `events:read` |
| `events.rules.test` | `events::test_rule` — `rust/src/events.rs:2625` | `events:read` |
| `events.rules.update` | `events::update_rule` — `rust/src/events.rs:2555` | `events:manage` |
| `events.schema.get` | `events::get_schema` — `rust/src/events.rs:1101` | `events:read` |
| `events.schema.list` | `events::list_schemas` — `rust/src/events.rs:1038` | `events:read` |

### `workflow.*` — 21 methods

| Method | Handler | Permission |
|---|---|---|
| `workflow.abandon_compensation` | `workflow::abandon_compensation` — `rust/src/workflow.rs:8631` | `workflow:manage` |
| `workflow.advance` | `workflow::advance` — `rust/src/workflow.rs:3208` | `workflow:manage` |
| `workflow.cancel` | `workflow::WorkflowService::cancel -> cancel_instance` — `rust/src/workflow.rs:3057` | `workflow:manage` |
| `workflow.catalog.get` | `workflow::get_catalog` — `rust/src/workflow.rs:1042` | `workflow:read` |
| `workflow.checkStep` | `workflow::check_step` — `rust/src/workflow.rs:3229` | `workflow:manage` |
| `workflow.definition.create` | `workflow::create_definition` — `rust/src/workflow.rs:2537` | `workflow:manage` |
| `workflow.definition.disable` | `workflow::disable_definition` — `rust/src/workflow.rs:2766` | `workflow:manage (via `set_definition_enabled`)` |
| `workflow.definition.enable` | `workflow::enable_definition` — `rust/src/workflow.rs:2762` | `workflow:manage (via `set_definition_enabled`)` |
| `workflow.definition.get` | `workflow::get_definition` — `rust/src/workflow.rs:2692` | `workflow:read` |
| `workflow.definition.list` | `workflow::list_definitions` — `rust/src/workflow.rs:2667` | `workflow:read` |
| `workflow.definition.update` | `workflow::update_definition` — `rust/src/workflow.rs:2613` | `workflow:manage` |
| `workflow.describe` | `workflow::WorkflowService::describe -> describe_instance` — `rust/src/workflow.rs:3101` | `workflow:read` |
| `workflow.getInstance` | `workflow::get_instance` — `rust/src/workflow.rs:3166` | `workflow:read` |
| `workflow.listInstances` | `workflow::list_instances` — `rust/src/workflow.rs:3172` | `workflow:read` |
| `workflow.processTimers` | `workflow::process_timers` — `rust/src/workflow.rs:2446` | `workflow:manage` |
| `workflow.reconcile` | `workflow::reconcile` — `rust/src/workflow.rs:8182` | `workflow:manage` |
| `workflow.recover` | `workflow::recover` — `rust/src/workflow.rs:7626` | `workflow:recover` (Admin on-demand path); the maintenance tick authenticates with the per-launch token instead of a session (actor `system:maintenance`) |
| `workflow.releaseRelaySlot` | `workflow::release_relay_slot` — `rust/src/workflow.rs:8487` | `workflow:manage` |
| `workflow.resume_compensation` | `workflow::resume_compensation` — `rust/src/workflow.rs:8364` | `workflow:manage` |
| `workflow.signal` | `workflow::WorkflowService::signal -> signal_instance` — `rust/src/workflow.rs:2956` | `workflow:signal` |
| `workflow.start` | `workflow::WorkflowService::start -> start_instance` — `rust/src/workflow.rs:2775` | `workflow:manage` |

### `relay.*` — 38 methods

| Method | Handler | Permission |
|---|---|---|
| `relay.device.compareBaseline` | `relay::rpc_device_compare_baseline` — `rust/src/relay.rs:6497` | `relay:read` |
| `relay.device.getPlatformFacts` | `relay::rpc_device_get_platform_facts` — `rust/src/relay.rs:5776` | `relay:read` |
| `relay.device.listCredentials` | `relay::rpc_device_list_credentials` — `rust/src/relay.rs:6000` | `relay:read` |
| `relay.device.revokeCredential` | `relay::rpc_device_revoke_credential` — `rust/src/relay.rs:6026` | `relay:manage` |
| `relay.device.rotateCredential` | `relay::rpc_device_rotate_credential` — `rust/src/relay.rs:6121` | `relay:manage` |
| `relay.device.setCredential` | `relay::rpc_device_set_credential` — `rust/src/relay.rs:5845` | `relay:manage` |
| `relay.device.setPlatformFacts` | `relay::rpc_device_set_platform_facts` — `rust/src/relay.rs:5718` | `relay:manage` |
| `relay.endpoint.create` | `relay::rpc_endpoint_create` — `rust/src/relay.rs:5395` | `relay:manage` |
| `relay.endpoint.get` | `relay::rpc_endpoint_get` — `rust/src/relay.rs:5491` | `relay:read` |
| `relay.endpoint.list` | `relay::rpc_endpoint_list` — `rust/src/relay.rs:5472` | `relay:read` |
| `relay.endpoint.retire` | `relay::rpc_endpoint_retire` — `rust/src/relay.rs:5634` | `relay:manage` |
| `relay.endpoint.update` | `relay::rpc_endpoint_update` — `rust/src/relay.rs:5500` | `relay:manage` |
| `relay.evidence.delete` | `relay::rpc_evidence_delete` — `rust/src/relay.rs:5284` | `relay:evidence_read` |
| `relay.evidence.get` | `relay::rpc_evidence_get` — `rust/src/relay.rs:5216` | `relay:evidence_read` |
| `relay.evidence.getChunk` | `relay::rpc_evidence_get_chunk` — `rust/src/relay.rs:5236` | `relay:evidence_read` |
| `relay.evidence.list` | `relay::rpc_evidence_list` — `rust/src/relay.rs:5153` | `relay:evidence_read` |
| `relay.group.addMember` | `relay::rpc_group_add_member` — `rust/src/relay.rs:4355` | `relay:manage` |
| `relay.group.create` | `relay::rpc_group_create` — `rust/src/relay.rs:4271` | `relay:manage` |
| `relay.group.get` | `relay::rpc_group_get` — `rust/src/relay.rs:4346` | `relay:read` |
| `relay.group.list` | `relay::rpc_group_list` — `rust/src/relay.rs:4329` | `relay:read` |
| `relay.group.removeMember` | `relay::rpc_group_remove_member` — `rust/src/relay.rs:4421` | `relay:manage` |
| `relay.group.revoke` | `relay::rpc_group_revoke` — `rust/src/relay.rs:4549` | `relay:manage` |
| `relay.group.suspend` | `relay::rpc_group_suspend` — `rust/src/relay.rs:4524` | `relay:manage` |
| `relay.health` | `relay::rpc_health` — `rust/src/relay.rs:3839` | `relay:read` |
| `relay.hostkey.list` | `relay::rpc_hostkey_list` — `rust/src/relay.rs:4981` | `relay:read` |
| `relay.hostkey.revoke` | `relay::rpc_hostkey_revoke` — `rust/src/relay.rs` | `relay:hostkey_trust` |
| `relay.hostkey.rotate` | `relay::rpc_hostkey_rotate` — `rust/src/relay.rs:5021` | `relay:hostkey_trust` |
| `relay.hostkey.trust` | `relay::rpc_hostkey_trust` — `rust/src/relay.rs:4913` | `relay:hostkey_trust` |
| `relay.job.cancel` | `relay::rpc_job_cancel` — `rust/src/relay.rs:4148` | `relay:submit` |
| `relay.job.get` | `relay::rpc_job_get` — `rust/src/relay.rs:4016` | `relay:read` |
| `relay.job.list` | `relay::rpc_job_list` — `rust/src/relay.rs:4088` | `relay:read` |
| `relay.job.submit` | `relay::rpc_job_submit` — `rust/src/relay.rs:3924` | `relay:submit` |
| `relay.node.get` | `relay::rpc_node_get` — `rust/src/relay.rs:4699` | `relay:read` |
| `relay.node.list` | `relay::rpc_node_list` — `rust/src/relay.rs:4671` | `relay:read` |
| `relay.node.register` | `relay::rpc_node_register` — `rust/src/relay.rs:4620` | `relay:manage` |
| `relay.node.revoke` | `relay::rpc_node_revoke` — `rust/src/relay.rs:4785` | `relay:manage` |
| `relay.node.suspend` | `relay::rpc_node_suspend` — `rust/src/relay.rs:4769` | `relay:manage` |
| `relay.platform.listCapabilities` | `relay::rpc_platform_list_capabilities` — `rust/src/relay.rs:6693` | `relay:read` |
| `relay.platform.setCapability` | `relay::rpc_platform_set_capability` — `rust/src/relay.rs:6733` | `relay:manage` |

### `checks.*` — 10 methods

| Method | Handler | Permission |
|---|---|---|
| `checks.pack.create` | `checks::dispatch` → `pack_create` — `rust/src/checks.rs:3775` | `checks:manage` |
| `checks.pack.get` | `checks::dispatch` → `pack_get` — `rust/src/checks.rs:3840` | `checks:read` |
| `checks.pack.list` | `checks::dispatch` → `pack_list` — `rust/src/checks.rs:3850` | `checks:read` |
| `checks.pack.publish` | `checks::dispatch` → `pack_publish` — `rust/src/checks.rs:3966` | `checks:publish` |
| `checks.pack.retire` | `checks::dispatch` → `pack_retire` — `rust/src/checks.rs:4055` | `checks:publish` |
| `checks.pack.test` | `checks::dispatch` → `pack_test` — `rust/src/checks.rs:4121` | `checks:manage` |
| `checks.pack.update` | `checks::dispatch` → `pack_update` — `rust/src/checks.rs:3890` | `checks:manage` |
| `checks.precheck.run` | `checks::dispatch` → `precheck_run` — `rust/src/checks.rs:4155` | `checks:manage` |
| `checks.run.get` | `checks::dispatch` → `run_get` — `rust/src/checks.rs:4269` | `checks:read` |
| `checks.run.list` | `checks::dispatch` → `run_list` — `rust/src/checks.rs:4290` | `checks:read` |

### `textfsm.*` — 9 methods

| Method | Handler | Permission |
|---|---|---|
| `textfsm.coverage` | `checks::dispatch` → `template_coverage` — `rust/src/checks.rs:4952` | `checks:read` |
| `textfsm.template.create` | `checks::dispatch` → `template_create` — `rust/src/checks.rs:4347` | `checks:manage` |
| `textfsm.template.get` | `checks::dispatch` → `template_get` — `rust/src/checks.rs:4514` | `checks:read` |
| `textfsm.template.list` | `checks::dispatch` → `template_list` — `rust/src/checks.rs:4527` | `checks:read` |
| `textfsm.template.publish` | `checks::dispatch` → `template_publish` — `rust/src/checks.rs:4671` | `checks:publish` |
| `textfsm.template.retire` | `checks::dispatch` → `template_retire` — `rust/src/checks.rs:4784` | `checks:publish` |
| `textfsm.template.testParse` | `checks::dispatch` → `template_test_parse` — `rust/src/checks.rs:4875` | `checks:read` |
| `textfsm.template.update` | `checks::dispatch` → `template_update` — `rust/src/checks.rs:4599` | `checks:manage` |
| `textfsm.template.validate` | `checks::dispatch` → `template_validate` — `rust/src/checks.rs:4842` | `checks:read` |

### `search.*` — 12 methods

| Method | Handler | Permission |
|---|---|---|
| `search.elasticsearch.configure` | `elasticsearch::elasticsearch_configure` — `rust/src/elasticsearch.rs:1735` | `search:admin` |
| `search.elasticsearch.disable` | `elasticsearch::elasticsearch_disable` — `rust/src/elasticsearch.rs:1843` | `search:admin` |
| `search.elasticsearch.getConfig` | `elasticsearch::elasticsearch_get_config` — `rust/src/elasticsearch.rs:1829` | `search:admin` |
| `search.elasticsearch.probe` | `elasticsearch::elasticsearch_probe` — `rust/src/elasticsearch.rs:1877` | `search:admin` |
| `search.elasticsearch.rebuild` | `elasticsearch::elasticsearch_rebuild` — `rust/src/elasticsearch.rs:1908` | `search:admin` |
| `search.elasticsearch.reconcile` | `elasticsearch::elasticsearch_reconcile` — `rust/src/elasticsearch.rs:1933` | `search:admin` |
| `search.mappings.list` | `search::search_mappings_list` — `rust/src/search.rs:3418` | session-only |
| `search.mappings.update` | `search::search_mappings_update` — `rust/src/search.rs:3556` | `search:admin` |
| `search.query` | `search::search_query` — `rust/src/search.rs:2650` | session-only |
| `search.reconcile` | `search::search_reconcile` — `rust/src/search.rs:3394` | `search:admin` |
| `search.reindex` | `search::search_reindex` — `rust/src/search.rs:3004` | `search:admin` |
| `search.status` | `search::search_status` — `rust/src/search.rs:2816` | session-only |

### `integration.*` — 30 methods

| Method | Handler | Permission |
|---|---|---|
| `integration.adapter.defaultMapping` | `itsm_step8::adapter_default_mapping` — `rust/src/itsm_step8.rs:1354` | session-only |
| `integration.adapter.profile` | `itsm_step8::adapter_profile` — `rust/src/itsm_step8.rs:1341` | session-only |
| `integration.adapters.list` | `itsm_step7::adapters_list` — `rust/src/itsm_step7.rs:811` | session-only |
| `integration.capabilities.discover` | `itsm_step7::capabilities_discover` — `rust/src/itsm_step7.rs:1675` | `itsm.sync:manage` |
| `integration.capabilities.list` | `itsm_step7::capabilities_list` — `rust/src/itsm_step7.rs:1615` | `integration:admin OR itsm.sync:manage (via `require_integration_read`)` |
| `integration.correlation.link` | `itsm_step7::correlation_link` — `rust/src/itsm_step7.rs:2610` | `itsm.sync:manage` |
| `integration.correlation.list` | `itsm_step7::correlation_list` — `rust/src/itsm_step7.rs:2573` | `integration:admin OR itsm.sync:manage (via `require_integration_read`)` |
| `integration.generic.dryRun` | `itsm_step7::generic_dry_run` — `rust/src/itsm_step7.rs:4831` | `integration:admin OR itsm.sync:manage (via `require_integration_read`)` |
| `integration.generic.getDefinition` | `itsm_step7::generic_get_definition` — `rust/src/itsm_step7.rs:4655` | `integration:admin OR itsm.sync:manage (via `require_integration_read`)` |
| `integration.generic.importOpenApi` | `itsm_step7::generic_import_openapi` — `rust/src/itsm_step7.rs:4518` | `integration:admin` |
| `integration.generic.listDefinitions` | `itsm_step7::generic_list_definitions` — `rust/src/itsm_step7.rs:4634` | `integration:admin OR itsm.sync:manage (via `require_integration_read`)` |
| `integration.generic.testConnection` | `itsm_step7::generic_test_connection` — `rust/src/itsm_step7.rs:4674` | `integration:admin` |
| `integration.health.list` | `itsm_step7::health_list` — `rust/src/itsm_step7.rs:4199` | `integration:admin OR itsm.sync:manage (via `require_integration_read`)` |
| `integration.instance.create` | `itsm_step7::instance_create` — `rust/src/itsm_step7.rs:1046` | `integration:admin` |
| `integration.instance.delete` | `itsm_step7::instance_delete` — `rust/src/itsm_step7.rs:1341` | `integration:admin` |
| `integration.instance.get` | `itsm_step7::instance_get` — `rust/src/itsm_step7.rs:1186` | `integration:admin OR itsm.sync:manage (via `require_integration_read`)` |
| `integration.instance.list` | `itsm_step7::instance_list` — `rust/src/itsm_step7.rs:1166` | `integration:admin OR itsm.sync:manage (via `require_integration_read`)` |
| `integration.instance.testConnection` | `itsm_step7::instance_test_connection` — `rust/src/itsm_step7.rs:1426` | `integration:admin` |
| `integration.instance.update` | `itsm_step7::instance_update` — `rust/src/itsm_step7.rs:1195` | session-only |
| `integration.mapping.activate` | `itsm_step7::mapping_activate` — `rust/src/itsm_step7.rs:2173` | `itsm.sync:manage` |
| `integration.mapping.create` | `itsm_step7::mapping_create` — `rust/src/itsm_step7.rs:2076` | `itsm.sync:manage` |
| `integration.mapping.get` | `itsm_step7::mapping_get` — `rust/src/itsm_step7.rs:2165` | `integration:admin OR itsm.sync:manage (via `require_integration_read`)` |
| `integration.mapping.list` | `itsm_step7::mapping_list` — `rust/src/itsm_step7.rs:2145` | `integration:admin OR itsm.sync:manage (via `require_integration_read`)` |
| `integration.mapping.validate` | `itsm_step7::mapping_validate` — `rust/src/itsm_step7.rs:2235` | `integration:admin OR itsm.sync:manage (via `require_integration_read`)` |
| `integration.review.list` | `itsm_step7::review_list` — `rust/src/itsm_step7.rs:2805` | `integration:admin OR itsm.sync:manage (via `require_integration_read`)` |
| `integration.review.resolve` | `itsm_step7::review_resolve` — `rust/src/itsm_step7.rs:3932` | `itsm.sync:manage` |
| `integration.snapshot.get` | `itsm_step7::snapshot_get` — `rust/src/itsm_step7.rs:2703` | `integration:admin` |
| `integration.sync.getRun` | `itsm_step7::sync_get_run` — `rust/src/itsm_step7.rs:3901` | `integration:admin OR itsm.sync:manage (via `require_integration_read`)` |
| `integration.sync.listRuns` | `itsm_step7::sync_list_runs` — `rust/src/itsm_step7.rs:3867` | `integration:admin OR itsm.sync:manage (via `require_integration_read`)` |
| `integration.sync.run` | `itsm_step7::sync_run` — `rust/src/itsm_step7.rs:3158` | `itsm.sync:manage` |

### `intel.*` — 45 methods

| Method | Handler | Permission |
|---|---|---|
| `intel.calibration.fit` | `itsm_step12::calibration_fit` — `rust/src/itsm_step12.rs:1018` | `intel:admin (via `require_admin`)` |
| `intel.calibration.get` | `itsm_step12::calibration_get` — `rust/src/itsm_step12.rs:1229` | `intel:admin (via `require_admin`)` |
| `intel.calibration.list` | `itsm_step12::calibration_list` — `rust/src/itsm_step12.rs:1198` | `intel:admin (via `require_admin`)` |
| `intel.changerisk.gate` | `itsm_step12::changerisk_gate` — `rust/src/itsm_step12.rs:1296` | `intel:admin (via `require_admin`)` |
| `intel.changerisk.gate.get` | `itsm_step12::changerisk_gate_get` — `rust/src/itsm_step12.rs:1455` | session-only |
| `intel.changerisk.gate.list` | `itsm_step12::changerisk_gate_list` — `rust/src/itsm_step12.rs:1439` | session-only |
| `intel.compare.get` | `itsm_step12::compare_get` — `rust/src/itsm_step12.rs:798` | `intel:admin (via `require_admin`)` |
| `intel.compare.list` | `itsm_step12::compare_list` — `rust/src/itsm_step12.rs:775` | `intel:admin (via `require_admin`)` |
| `intel.compare.run` | `itsm_step12::compare_run` — `rust/src/itsm_step12.rs:599` | `intel:admin (via `require_admin`)` |
| `intel.dataset.addRow` | `itsm_step9::dataset_add_row` — `rust/src/itsm_step9.rs:2746` | `intel:admin (via `require_admin`)` |
| `intel.dataset.create` | `itsm_step9::dataset_create` — `rust/src/itsm_step9.rs:2532` | `intel:admin (via `require_admin`)` |
| `intel.dataset.get` | `itsm_step9::dataset_get` — `rust/src/itsm_step9.rs:2680` | `intel:admin (via `require_admin`)` |
| `intel.dataset.list` | `itsm_step9::dataset_list` — `rust/src/itsm_step9.rs:2647` | `intel:admin (via `require_admin`)` |
| `intel.dataset.quarantine` | `itsm_step9::dataset_quarantine` — `rust/src/itsm_step9.rs:2994` | `intel:admin` (via `dataset_transition`) |
| `intel.dataset.unquarantine` | `itsm_step9::dataset_unquarantine` — `rust/src/itsm_step9.rs:3004` | `intel:admin` (via `dataset_transition`) |
| `intel.decision.get` | `itsm_step9::decision_get` — `rust/src/itsm_step9.rs:1773` | session-only |
| `intel.decision.list` | `itsm_step9::decision_list` — `rust/src/itsm_step9.rs:1704` | session-only |
| `intel.decision.request` | `itsm_step9::decision_request` — `rust/src/itsm_step9.rs:1473` | record-type `:read` (dynamic — see §intel) |
| `intel.evaluation.get` | `itsm_step9::evaluation_get` — `rust/src/itsm_step9.rs:3563` | `intel:admin (via `require_admin`)` |
| `intel.evaluation.list` | `itsm_step9::evaluation_list` — `rust/src/itsm_step9.rs:3535` | `intel:admin (via `require_admin`)` |
| `intel.evaluation.run` | `itsm_step9::evaluation_run` — `rust/src/itsm_step9.rs:3320` | `intel:admin (via `require_admin`)` |
| `intel.features.extract` | `itsm_step9::features_extract` — `rust/src/itsm_step9.rs:1945` | record-type `:read` (dynamic — see §intel) |
| `intel.feedback.list` | `itsm_step9::feedback_list` — `rust/src/itsm_step9.rs:1897` | `intel:admin` |
| `intel.feedback.record` | `itsm_step9::feedback_record` — `rust/src/itsm_step9.rs:1793` | session-only |
| `intel.feedback.summary` | `itsm_step12::feedback_summary` — `rust/src/itsm_step12.rs:408` | `intel:admin (via `require_admin`)` |
| `intel.model.activate` | `itsm_step9::model_activate` — `rust/src/itsm_step9.rs:2356` | `intel:admin (via `require_admin`)` |
| `intel.model.approve` | `itsm_step9::model_approve` — `rust/src/itsm_step9.rs:2287` | `intel:admin (via `require_admin`)` |
| `intel.model.deprecate` | `itsm_step9::model_deprecate` — `rust/src/itsm_step9.rs:2448` | `intel:admin` (via `model_transition`) |
| `intel.model.get` | `itsm_step9::model_get` — `rust/src/itsm_step9.rs:2191` | `intel:admin (via `require_admin`)` |
| `intel.model.list` | `itsm_step9::model_list` — `rust/src/itsm_step9.rs:2165` | `intel:admin (via `require_admin`)` |
| `intel.model.quarantine` | `itsm_step9::model_quarantine` — `rust/src/itsm_step9.rs:2460` | `intel:admin` (via `model_transition`) |
| `intel.model.register` | `itsm_step9::model_register` — `rust/src/itsm_step9.rs:2202` | `intel:admin (via `require_admin`)` |
| `intel.model.rollback` | `itsm_step9::model_rollback` — `rust/src/itsm_step9.rs:2473` | `intel:admin (via `require_admin`)` |
| `intel.prototype.checkpoint.get` | `itsm_step10::checkpoint_get` — `rust/src/itsm_step10.rs:473` | session-only |
| `intel.prototype.checkpoint.list` | `itsm_step10::checkpoint_list` — `rust/src/itsm_step10.rs:454` | session-only |
| `intel.prototype.checkpoint.register` | `itsm_step10::checkpoint_register` — `rust/src/itsm_step10.rs:362` | `intel:admin (via `require_admin`)` |
| `intel.prototype.run` | `itsm_step10::prototype_run` — `rust/src/itsm_step10.rs:735` | `intel:admin (via `require_admin`)` |
| `intel.prototype.run.get` | `itsm_step10::prototype_run_get` — `rust/src/itsm_step10.rs:1210` | `intel:admin (via `require_admin`)` |
| `intel.prototype.run.list` | `itsm_step10::prototype_run_list` — `rust/src/itsm_step10.rs:1181` | `intel:admin (via `require_admin`)` |
| `intel.prototype.status` | `itsm_step10::prototype_status` — `rust/src/itsm_step10.rs:485` | session-only |
| `intel.provider.health` | `itsm_step9::provider_health` — `rust/src/itsm_step9.rs:2020` | session-only |
| `intel.provider.list` | `itsm_step9::provider_list` — `rust/src/itsm_step9.rs:2003` | session-only |
| `intel.status` | `itsm_step9::status` — `rust/src/itsm_step9.rs:2036` | session-only |
| `intel.usecase.thresholds.get` | `itsm_step12::usecase_thresholds_get` — `rust/src/itsm_step12.rs:315` | session-only |
| `intel.usecase.thresholds.set` | `itsm_step12::usecase_thresholds_set` — `rust/src/itsm_step12.rs:335` | `intel:admin (via `require_admin`)` |

### `update.*` — 9 methods (self-update #35)

Staged self-update with exclusive engine handover and rollback (NOT true blue-green). All nine methods are Admin-only (`update:admin`); the supervisor also calls them with the per-launch maintenance token (actor `system:update`). State is durable in `update_operations` (migration v27); the lifecycle is `requested → fetching → verifying → building → preflight → maintenance → migrating → validating → promoted`, with `rolling_back → rolled_back` on rollback and `recovery` / `failed` / `cancelled` as terminal states. `app.updateRun` is NOT an engine method — it is the main-process supervisor entry point (`src/main/bridge.ts` → `src/main/update-supervisor.ts`) and is documented in the TypeScript contract (`src/shared/ipc.ts`), not here. `workflow.start` refuses NEW executions while the engine is in maintenance mode (`MAINTENANCE_MODE`); resume/advance of running instances is unaffected.

| Method | Handler | Permission |
|---|---|---|
| `update.check` | `update::check` — `rust/src/update.rs:1421` | `update:admin` (or maintenance token). Lightweight availability check only (`git ls-remote`); no local state change, no operation row. Returns `{checked, available, currentCommit, candidateCommit, reason?}`; a remote that cannot be reached is `{checked: false}`, not an error. |
| `update.prepare` | `update::prepare` — `rust/src/update.rs:1484` | `update:admin` (or maintenance token). Fetch + verify (fixed remote, fast-forward, clean tree) + classify into a release manifest. Creates the operation row first (state `requested` → `fetching` → `verifying`); a failure leaves the row in `failed` with the reason. Returns `{available, operation, manifest, changedPaths}` (or `{available: false, currentCommit, candidateCommit, operation}` when up to date). |
| `update.status` | `update::status` — `rust/src/update.rs:1652` | `update:admin` (or maintenance token). The latest operation, or one by `operationId`. Read-only. |
| `update.set_stage` | `update::set_stage` — `rust/src/update.rs:1671` | `update:admin` (or maintenance token). The supervisor records a stage transition (`building` / `preflight` / `migrating` / `rolling_back`) with an optional per-stage result JSON. The state machine is enforced (no skipping, no leaving a terminal state). |
| `update.begin_maintenance` | `update::begin_maintenance` — `rust/src/update.rs:1704` | `update:admin` (or maintenance token). Enters maintenance mode; the operation must be in `preflight`. From here the engine refuses NEW workflow executions (`MAINTENANCE_MODE`). |
| `update.handover` | `update::handover` — `rust/src/update.rs:1730` | `update:admin` (or maintenance token). Drain + release W4 ownership. Returns `{released, runningNodes, releasedInstances}`; when workflows are still executing (`runningNodes > 0`) the handover is NOT performed — the supervisor waits and retries, never terminates mid-operation. |
| `update.health` | `update::health` — `rust/src/update.rs:1774` | `update:admin` (or maintenance token). The layered health report (process → protocol → version → DB → ownership → recovery → application). When the operation is in `migrating`, the call moves it to `validating`. |
| `update.rollback_decision` | `update::rollback_decision_rpc` — `rust/src/update.rs:1811` | `update:admin` (or maintenance token). The schema-aware rollback decision (pure: no state change). Returns `restart_previous` / `restore_backup_then_restart_previous` / `recovery`. A backup is restored ONLY when the candidate never accepted writes AND the previous release cannot open the migrated schema. |
| `update.record_outcome` | `update::record_outcome` — `rust/src/update.rs:1851` | `update:admin` (or maintenance token). Records the terminal outcome (`promoted` / `rolled_back` / `recovery` / `failed` / `cancelled`) and leaves maintenance mode. |

## Detailed shapes

Conventions for this section: `sessionId: string` is required in `params` for every method whose permission is not "public" (it is the `require_session` token); it is repeated in each table only where the handler reads it under a different name or where it is the pending-session token. Types are JSON types as produced/consumed by the Rust code (`string`, `integer`, `boolean`, `string[]`, `object`, `Value`/arbitrary JSON). "Required" means `p_str`/`p_req`/`p_i64` (missing/empty → `VALIDATION_FAILED`); "optional" means `p_opt_str`/`p_opt`/`p_bool` with the stated default. Examples are illustrative values in the exact shapes the code produces — every field named appears in the cited handler.

### Shared envelopes per namespace

- **All namespaces**: the outer JSON-RPC + `ApiResult` envelope of §Transport and envelope, and the `ErrorCode` set. No namespace has its own envelope.
- **`app.` / `health.`**: `app.ping` returns `data = {"status": "ok", "apiVersion": "1"}` (no session). `app.getStatus` returns `{"apiVersion": "1", "appVersion": <engine::APP_VERSION>, "instanceId": <string>, "backendAvailable": true, "firstAdminRequired": <bool — true iff user count is 0>, "designPreview": false}`. `health.list` returns a bare array of 12 `{service, state, detail, lastCheckedAt}` objects (services: `engine`, `database`, `secret-store`, `tacacs-server`, `radius-server`, `itsm-outbox`, `event-dispatcher`, `kafka-producer`, `search-index`, `search-elasticsearch`, `workflow-engine`, `relay-worker`; TACACS+/RADIUS states are `not-implemented` by design — configuration/client registry only).
- **`itsm.*`**: list methods return `{<plural>: [...], "total": <int>, "limit": <int>, "offset": <int>}` (see pagination table); `get`/mutation methods return the single record object. Records carry optimistic-concurrency `version` fields where the handler calls `check_version` (incidents, changes); the `version` param name is `version` (not documented per-method here — see §Not documented).
- **`events.*` / `itsm.outbox.*`**: the stored event envelope is `outbox_envelope` (`events.rs:154-184`): `{event_id, event_type, event_version, occurred_at, producer, source, workspace, entity: {type, id, aggregate_id}, actor, correlation_id, causation_id, aggregate_sequence, payload, trace_id, idempotency_key, data_classification, metadata: {schema_id, instance_id, api_version}, status, attempts, dispatched_at, last_error}` — snake_case field names (this is the one envelope that is **not** camelCase). `events.list` returns `{events: [<envelope>, …], total, limit, offset}`.
- **`workflow.*`**: definitions are `definition_json` (`workflow.rs:609-622`); instances are `instance_json` (`workflow.rs:667-680`); steps are `step_json` (`workflow.rs:682-692`). See §workflow for field lists.
- **`relay.*`**: jobs are `job_public_json` (`relay.rs:3946-3964`); evidence rows are `evidence_list_json` (`relay.rs:5273-5286`); credentials are `credential_public_json` (`relay.rs:5935-5952`). See §relay.
- **`search.*`**: `search.query` returns `{results: [...], total, degraded, lag, provider, degradationNotice?}`; `search.status` is a flat status object (see §search).
- **`checks.*` / `textfsm.*`**: routed through the single grouped arm to `checks::dispatch` (`checks.rs:5174-5211`); per-method permissions are `checks:read` / `checks:manage` / `checks:publish` (see the tables). Pack/template shapes are not detailed here — see §Not documented.

### auth — all 11 methods

No separate "forgot password" / password-recovery method exists. Recovery is via `auth.mfaChallenge` with `method: "recovery-code"` (single-use recovery code as the MFA factor), and via the admin flows `auth.adminResetPassword` / `auth.adminResetMfa`.

#### `auth.setupFirstAdmin` — public, `handlers.rs:1349`

| Param | Type | Required | Notes |
|---|---|---|---|
| `username` | string | yes | 3–64 chars, `[A-Za-z0-9._-]` (`valid_username`, `handlers.rs:39-57`). |
| `password` | string | yes | Must be ≥ `policy.min_password_length`. |
| `enableMfa` | boolean | no (default `false`) | When true a TOTP secret is created and returned. |
| `displayName` | string | no (default = `username`) | |

Result: `{"username": <string>, "recoveryCodes": [<string>, …]}` — `recoveryCodes` are the plaintext codes, shown **exactly once** (only hashes are stored); the count is `policy.recovery_codes_count` (default 10). When `enableMfa` is true the result additionally contains `"totpSecret"` (base32) and `"totpUri"`. The new user is created with role `["Admin"]`, status `active`. Errors: `VALIDATION_FAILED` `"First admin already exists"` if any user exists; `VALIDATION_FAILED` on bad username / short password.

Example: `{"username": "admin", "recoveryCodes": ["…", "…"]}` (plus `totpSecret`/`totpUri` only if `enableMfa` was true).

#### `auth.login` — public, `handlers.rs:1415`

| Param | Type | Required |
|---|---|---|
| `username` | string | yes |
| `password` | string | yes |

Result is `login_response` (`handlers.rs:58-83`):

```json
{"sessionId": "…", "pendingSessionId": null, "mfaRequired": false, "mfaSetupRequired": false,
 "passwordChangeRequired": false, "username": "alice", "displayName": "Alice",
 "roles": ["Network Engineer-Operator"], "permissions": ["aaa.intent:read", "…"]}
```

- `sessionId` is **omitted entirely** when MFA is required (never an empty string); in that case `mfaRequired` is true and `pendingSessionId` holds the pending-session token to pass as `sessionId` to `auth.mfaChallenge`.
- `mfaSetupRequired` is true when a role the user holds is in `policy.mfa_required_roles` and MFA is not yet enabled.
- `passwordChangeRequired` is true when the login is a pending password-change session (see `auth.changePassword`); a password-change pending session is never also an MFA pending session.
- `pendingSessionId` is `null` when there is no pending session.
- Failures use a generic `INVALID_CREDENTIALS` for a wrong password (the failed-attempt count is recorded; reaching `policy.lockout_threshold` locks the account → `ACCOUNT_LOCKED` with `lockoutMinutes` from policy, and the `account-locked` security event carries `failedAttempts`/`threshold`/`lockoutMinutes`). Disabled account → `ACCOUNT_DISABLED`; locked account → `ACCOUNT_LOCKED` (`"Account is locked due to repeated failed logins. Try again later."`). A login with `must_change_password` set never creates a usable session.

#### `auth.mfaChallenge` — public, `handlers.rs:1653`

| Param | Type | Required | Notes |
|---|---|---|---|
| `sessionId` | string | yes | The **pending** session id from `auth.login` (`pendingSessionId`). `require_session` rejects pending sessions, so this handler resolves the pending token itself. |
| `code` | string | yes | TOTP code, or a recovery code when `method` is `"recovery-code"`. |
| `method` | string | no (default `"totp"`) | `"totp"` or `"recovery-code"`. |

Result: the same `login_response` shape as `auth.login` — on success `sessionId` is present (a full session) and `mfaRequired` is false. A recovery code is **single-use**: it is removed from the stored hash list when used. Error: `MFA_INVALID` on a wrong code.

#### `auth.logout` — session-only, inline in `dispatch` (`handlers.rs:674`)

| Param | Type | Required |
|---|---|---|
| `sessionId` | string | yes |

Revokes the caller's own session (`UPDATE sessions SET state = 'revoked'`) and emits `molecule.security.session_revoked`. Result: `data: null`. (One of the two methods usable while `must_change_password` is set.)

#### `auth.changePassword` — session-only, `handlers.rs:1819`

| Param | Type | Required | Notes |
|---|---|---|---|
| `sessionId` | string | yes | Full session, **or** a pending password-change token (pending path). |
| `currentPassword` | string | yes on the normal path | Not required on the pending path (the pending token is the credential). |
| `newPassword` | string | yes | Must be ≥ `policy.min_password_length`. |

Result (normal path): `{"changed": true}`. Pending path (`try_pending_password_change`, `handlers.rs:1890`): the pending token is exchanged for a `login_response` — i.e. a fresh `login_response` object, which may itself carry a fresh `pendingSessionId` if MFA is then required (password is changed first, MFA second). A bogus pending token is a validation/unknown error, not a session error, on that path.

#### `auth.setupMfa` — session-only, `handlers.rs:2029`

No params beyond `sessionId`. Generates a fresh TOTP secret, stores it encrypted (`mfa_secret_enc`), emits `molecule.security.mfa_changed` with `{"username", "mfaMethod": "totp", "action": "setup-started"}`. Result: `{"totpSecret": <base32>, "totpUri": <otpauth URI>}`. The user is **not** MFA-enabled until `auth.verifyMfaSetup` succeeds.

#### `auth.verifyMfaSetup` — session-only, `handlers.rs:2056`

| Param | Type | Required |
|---|---|---|
| `sessionId` | string | yes |
| `code` | string | yes (TOTP code for the secret from `auth.setupMfa`) |

Error `VALIDATION_FAILED` `"MFA setup has not been started"` if no secret is stored; `MFA_INVALID` on a wrong code. Result: `{"mfaEnabled": true, "recoveryCodes": [<string>, …]}` — the recovery codes are issued here, shown once.

#### `auth.regenerateRecoveryCodes` — session-only, `handlers.rs:2101`

| Param | Type | Required |
|---|---|---|
| `sessionId` | string | yes |
| `password` | string | yes (the caller's own password, re-verified; wrong password → `INVALID_CREDENTIALS`) |

Result: `{"recoveryCodes": [<string>, …]}` (replaces the stored hash list; old codes stop working).

#### `auth.me` — session-only, `handlers.rs:2156`

No params beyond `sessionId`. Result:

```json
{"username": "alice", "displayName": "Alice", "roles": ["…"], "permissions": ["…"],
 "mfaEnabled": true, "mfaSetupRequired": false, "status": "active"}
```

`mfaSetupRequired` is computed from policy (`mfa_required_roles` ∩ user roles, and MFA not enabled). A `must_change_password` user gets `PASSWORD_CHANGE_REQUIRED` from `require_session` before this body runs.

#### `auth.adminResetPassword` — `user:admin`, `handlers.rs:2190`

| Param | Type | Required | Notes |
|---|---|---|---|
| `sessionId` | string | yes | Admin session. |
| `username` | string | yes | Target user; **self-reset is refused** (`VALIDATION_FAILED`, "Use Change password for your own account…"). |
| `newPassword` | string | yes | ≥ `policy.min_password_length`. Never returned, logged, or placed in an event — the admin conveys it out of band. |
| `mustChangePassword` | boolean | no (default `true`) | When true the target must change the password at next login. |

Effect: target's password hash replaced, `failed_attempts` reset, `locked_until` cleared, **all** target sessions revoked (each revocation emits `molecule.security.session_revoked`), event `molecule.security.password_reset`. Result: `{"reset": true, "mustChangePassword": <bool>}`.

#### `auth.adminResetMfa` — `user:admin`, `handlers.rs:2257`

| Param | Type | Required | Notes |
|---|---|---|---|
| `sessionId` | string | yes | Admin session. |
| `username` | string | yes | Target user; self-reset refused. |

Effect: clears the target's TOTP secret, `mfa_enabled = 0`, recovery codes emptied; revokes all target sessions; emits `molecule.security.mfa_reset` (`{"username", "mfaMethod": "totp", "action": "reset-by-admin"}`). **No recovery codes are issued to the admin** — the user re-enrols via `auth.setupMfa`. Result: `{"reset": true}`.

### relay — `relay.health`, `relay.job.submit`, `relay.job.get`, `relay.evidence.get`, `relay.device.rotateCredential` (plus the relay shapes these depend on)

All relay handlers live in `rust/src/relay.rs` (committed state). Relay params use `p_req` (required, non-empty string) / `p_opt` (optional string) / `p_limit` / `p_offset` (`relay.rs:3775-3813`; limit default 100, clamp 1–500; offset default 0, ≥ 0).

The job shape (`job_public_json`, `relay.rs:3946-3964`):

```json
{"id": "…", "jobId": "…", "capability": "inventory.collect", "state": "created",
 "targetCiId": "…", "endpointId": "…", "groupId": null, "changeId": null,
 "idempotencyKey": null, "failureKind": null, "failureCode": null,
 "credentialId": null, "createdAt": "…", "updatedAt": "…", "completedAt": null}
```

`state` is the stored status; `targetCiId` is the (single) CI id stored on the row. The evidence shape (`evidence_list_json`, `relay.rs:5273-5286`): `{"id", "sha256", "kind", "recordType", "recordId", "sizeBytes", "content": null, "requiresChunked": <bool — true iff sizeBytes > 512 KiB>, "redacted": <bool>, "createdAt"}`. The credential shape (`credential_public_json`, `relay.rs:5935-5952`): `{"id", "ciId", "endpointId", "credentialRef", "kind", "privilege", "state", "createdAt", "revokedAt", "supersededAt", "supersededBy"}` — references only; values are never returned.

#### `relay.health` — `relay:read`, `rpc_health` (`relay.rs:3839`)

No params beyond `sessionId`. Result:

```json
{"worker": {"state": "running", "pid": 12345},
 "runtime": {"state": "…", "pythonPath": "…", "venvReady": true},
 "jobs": {"active": 2, "total": 17}}
```

- `worker.state` is mapped from the supervisor view: `ready` + fresh heartbeat → `running`; `ready` + stale heartbeat (detail contains "heartbeat is stale") → `unresponsive`; `not-started` → `stopped`; `degraded` → `degraded`; `down` with runtime `relay-runtime-not-installed` → `not-installed`; `down` otherwise → `stopped`.
- `runtime.pythonPath` is present when the runtime resolves; `runtime.venvReady` is present **only** when the packaged venv python exists (and then `true`) — with a system python the field is omitted rather than misreported. There is **no** `version` field (the worker reports no version on the protocol).
- `jobs.active` counts jobs in `created|validated|dispatched|acknowledged|running|evaluated`; `jobs.total` counts all rows.

#### `relay.job.submit` — `relay:submit`, `rpc_job_submit` (`relay.rs:3924`)

| Param | Type | Required | Notes |
|---|---|---|---|
| `capability` | string | yes | e.g. `inventory.collect`. |
| `targetCiId` | string | no | Single target CI; may be combined with `targetCiIds`. |
| `targetCiIds` | string[] | no | Additional target CIs. |
| `endpointId` | string | no | |
| `groupId` | string | no | |
| `changeId` | string | no | **If present, the caller also needs `itsm.change:execute`** (in addition to `relay:submit`) — fail-closed delegated-execution authorisation (W2). Otherwise `PERMISSION_DENIED`. |
| `workflowInstanceId` | string | no | Must name an existing instance in status `waiting` — otherwise `VALIDATION_FAILED` (results are delivered as signals only to a waiting instance). |
| `stepRef` | string | no | |
| `idempotencyKey` | string | no | |
| `expiresAt` | string | no | |

Result: the `job_public_json` shape above (the submitted job re-loaded after `submit_job_inner`). Note `plan_ref` and `precheck` are **not** settable through this method — `submit_job_inner` is called with `plan_ref: None, precheck: None`.

#### `relay.job.get` — `relay:read`, `rpc_job_get` (`relay.rs:4016`)

| Param | Type | Required |
|---|---|---|
| `jobId` (or `id`) | string | yes |

Result: `{"job": <job_public_json>, "targets": [<target>, …], "events": [<event>, …]}`.

- Each target: `{"ciId", "status", "failureKind", "failureCode", "evidenceRefs": [<evidence id>, …], "timing": {"startedAt", "completedAt", "durationMs": null}, "summary"}`. Before the job finishes, one pending target per target CI is synthesised from the stored row (status = the job status, `evidenceRefs: []`, `summary: null`) — results are never invented. `durationMs` is always `null` in this shape.
- Each event: `{"eventType", "createdAt", "detail"}` from the outbox rows for the job (`entity_type = 'relay_job'`), ordered by `aggregate_sequence`.
- Unknown job → `VALIDATION_FAILED` (`"Relay job not found: <id>"`).

#### `relay.evidence.get` — `relay:evidence_read`, `rpc_evidence_get` (`relay.rs:5216`)

| Param | Type | Required |
|---|---|---|
| `evidenceId` (or `id`) | string | yes |

Result: the `evidence_list_json` shape, with `content` / `requiresChunked` filled in: if the artifact is **not** redacted and `sizeBytes ≤ 512 KiB` (`EVIDENCE_INLINE_MAX_BYTES`, `relay.rs:115`), `content` is the artifact text (UTF-8 lossy) and `requiresChunked` is `false`. Otherwise `content` stays `null` and `requiresChunked` reflects the size — large artifacts must be fetched via `relay.evidence.getChunk`; redacted artifacts return `null` content and are **refused** by the chunked path as well. Unknown evidence → `VALIDATION_FAILED`.

Related: `relay.evidence.getChunk` (`relay:evidence_read`, `relay.rs:5236`) takes `evidenceId` (or `id`, required), `offset` (integer, default 0, ≥ 0), `length` (integer, default and cap `512 KiB` = `EVIDENCE_CHUNK_MAX_BYTES`); result `{"evidenceId", "offset", "length", "base64"}` where `length` is the **actual** chunk length returned (the caller advances by the returned `length`, never by the request). `offset` past the end → `VALIDATION_FAILED`. `relay.evidence.list` (`relay:evidence_read`) takes optional `recordType`, `recordId`, `jobId` filters plus `limit`/`offset`, and returns `{"evidence": [<evidence_list_json>, …], "total": <int>}` (soft-deleted rows excluded). `relay.evidence.delete` (`relay:evidence_read`, despite the name — see §Discrepancies) takes `evidenceId` (or `id`) and soft-deletes the row (audited; the content-addressed file is removed only when no other live row references the same hash).

#### `relay.device.rotateCredential` — `relay:manage`, `rpc_device_rotate_credential` (`relay.rs:6121`)

| Param | Type | Required | Notes |
|---|---|---|---|
| `credentialId` (or `id`) | string | yes | The old credential. Must be in state `active` or `suspended`; `revoked`/`superseded` → `VALIDATION_FAILED`. |
| `policy` | string | no (default `"supersede"`) | `"supersede"` (old → `superseded`) or `"revoke"` (old → `revoked`). Anything else → `VALIDATION_FAILED`. |
| `endpointId` | string | no | Defaults to the old credential's endpoint; if given, it must belong to the same CI. |
| `kind` | string | no | Defaults to the old `kind`. |
| `privilege` | string | no | Defaults to the old `privilege`. |
| `username` | string | no | Defaults to the old `username`. |
| `secretRef` | string | no | **Either** `secretRef` (an existing secret id, validated to exist) **or** `value` — never both. |
| `value` | string | no | New secret value; encrypted immediately and stored as a new secret row (`kind: device-credential`). At least one of `secretRef`/`value` is required. |

Result: the new credential in `credential_public_json` shape (`load_credential` on the new id), i.e. `{"id": <new id>, "ciId", "endpointId", "credentialRef", "kind", "privilege", "state": "active", "createdAt", "revokedAt": null, "supersededAt": null, "supersededBy": null}`. The rotation is transactional: a failure resolving the secret leaves the old credential untouched and creates no rows. The old credential's terminal state is recorded in its `supersededBy`/`supersededAt` (or `revokedAt`) fields.

The sibling `relay.device.setCredential` (`relay:manage`, `relay.rs:5845`) takes `ciId` (required, must be a real CMDB CI), optional `endpointId` (must belong to that CI), `secretRef`/`value` (exactly one, same rule), `kind` (default `"password"`), `privilege` (default `"read-only"`), `username` (default `""`), `expiresAt`, `supersedeExisting` (boolean, default `false` — when true, active credentials in the same `(ci_id, endpoint_id)` scope are superseded in the same transaction). `relay.device.listCredentials` (`relay:read`) takes `ciId` and returns a **bare array** of `credential_public_json` objects. `relay.device.revokeCredential` (`relay:manage`) takes `credentialId` (or `id`) and returns the revoked credential object; revocation is about the binding, not the secret — the secret row itself is untouched.

#### `relay.device.compareBaseline` — `relay:read`, `rpc_device_compare_baseline` (`relay.rs:6497`)

Params and result were **not** fully extracted in this pass (the handler reads the stored job outcome / platform facts; the committed `relay.rs` at HEAD stores facts as written by the worker — see §Not documented and the working-tree divergence note: the uncommitted facts-fallback change is not in the committed code). The result shape observed in the handler includes `{"ciId", "baselineId", "comparedAt", "eligible", "matches", "differences": [{"field", "expected", "actual"}, …]}` — treat the `differences` element shape as provisional until verified against a passing run.

### workflow — all 21 methods (`rust/src/workflow.rs`)

Step-type vocabulary (enforced at definition-save and step-dispatch time): supported action types are `sla.evaluate`, `notification.send`, `itsm.change.requestApproval`, `itsm.change.schedule`, `itsm.change.checkConflicts`, `itsm.change.startPrecheck`, `itsm.change.completePrecheck`, `automation.render`, `relay.job.submit`, `wait.signal`, `wait.timer`, `wait.window`, `human.task` (`SUPPORTED_ACTION_TYPES`, `workflow.rs:~130`). The NEVER list (`workflow.rs:~145`) forbids `itsm.change.approve`, `itsm.change.decideApproval`, `itsm.approval.decide`, `itsm.change.verify`, `itsm.change.recordExecution`, `itsm.change.execute`, any `aaa.*` operation, and anything naming a secret (`aaa.secrets.read`, `aaa.secrets.rotate`, `secret.read`, `secret:reference:read`, `secret:reference:manage`, `aaa.apply:request`, `aaa.intent:write`). `system:workflow` itself holds only `itsm.change:read`, `itsm.change:write`, `itsm.sla:read` (`WORKFLOW_PERMISSIONS`).

Definition shape (`definition_json`, `workflow.rs:609-622`):

```json
{"id": "…", "version": 1, "name": "…", "enabled": true,
 "triggerEventType": "itsm.change.requested", "condition": null,
 "steps": [{"key": "…", "type": "…", "params": {}, "maxAttempts": 3}],
 "compensation": [{"key": "…", "type": "…", "params": {}, "maxAttempts": 3}],
 "createdBy": "alice", "createdAt": "…"}
```

Instance shape (`instance_json`, `workflow.rs:667-680`): `{"id", "definitionId", "definitionVersion", "status", "triggerEventId", "correlationId", "aggregateType", "aggregateId", "currentStep", "startedBy", "authorizedBy", "createdAt", "updatedAt", "completedAt", "state": {}}`. Step shape (`step_json`, `workflow.rs:682-692`): `{"id", "instanceId", "stepKey", "status", "attempt", "maxAttempts", "nextAttemptAt", "idempotencyKey", "lockedBy", "leaseExpiresAt", "inputRef", "outputRef", "errorCode"}`.

| Method | Permission | Params (required / optional) | Result |
|---|---|---|---|
| `workflow.definition.create` (`create_definition`, 2537) | `workflow:manage` | `name` req (1–256 chars); `id` opt (default `wf-def-<uuid>`, 1–128 chars); `trigger` opt (object, default `{}`); `steps` opt (object `{steps: [...]}`, default empty); `enabled` opt bool (default `true`); `format` opt (`"molecule-flow/1"` for a canonical definition), `schemaVersion`, `catalogueVersion`, `description`, `inputs`, `variables`, `outputs` opt (canonical envelope fields) | `definition_json` (version 1). Duplicate `id` → `VALIDATION_FAILED` ("use `workflow.definition.update` for a new version"). Legacy saves store steps normalised as `{key, type, params, maxAttempts}` per step plus a `compensation` list (`schemaVersion` 0); canonical saves store the full envelope verbatim (`schemaVersion` 1, `format` `molecule-flow/1`, strict keys, pinned `actionVersion` per step, secret-scanned params). |
| `workflow.definition.update` (`update_definition`, 2613) | `workflow:manage` | `id` req; `expectedVersion` req (positive integer — the current/latest version reviewed; missing/invalid refused, mismatch → `CONFLICT`, checked inside the mint transaction); `name`, `trigger`, `steps`, `enabled` opt (default = current values); `keyRenames` opt (`{oldKey: newKey}` — renames step keys and rewrites `{{steps.<old>.output}}` references); canonical envelope fields as for create | `definition_json` at the **new version** — an update always mints a new version; version rows are never mutated.  |
| `workflow.definition.list` (`list_definitions`, 2667) | `workflow:read` | `enabled` opt bool filter | Bare array of `definition_json` (latest version per id only). |
| `workflow.definition.get` (`get_definition`, 2692) | `workflow:read` | `id` req; `version` opt positive integer (absent = latest; present-but-invalid refused, never served as latest) | `definition_json` for that version. |
| `workflow.definition.enable` / `.disable` (`enable_definition` / `disable_definition` → `set_definition_enabled`) | `workflow:manage` | `id` req, `expectedVersion` req (integer — the reviewed version; missing/invalid refused, mismatch → `CONFLICT`) | `definition_json` after the toggle. |
| `workflow.catalog.get` (`get_catalog`, handlers.rs:978) | `workflow:read` | none | The versioned Rust-owned workflow catalogue (Automation Studio; catalogue v3 seeded by migration v28): `format` (`molecule-catalogue/1`), `catalogueVersion` (3), `actions` (13, each with `type`, `version`, `versions`, `displayName`, `category`, `description`, `inputSchema`, `outputSchema`, `requiredPermissions`, `requiresDelegation`, `supported`, `supportNote`, `simulation`), `neverList` (13), `controlSteps` (3), `triggerTypes` (4), `expressionOperators` (18 in catalogue v3; `matches`/`changed` `supported:false`), `relayCapabilities` (4), `notes`. |
| `workflow.start` (`WorkflowService::start` → `start_instance`, 2775) | `workflow:manage` | `definitionId` req; `triggerEventId` opt (default `manual-<uuid>`); `input` opt object (default `{}`; must be an object); `aggregateType`, `aggregateId`, `correlationId` opt; `chainDepth` opt integer (checked against `events::MAX_CHAIN_DEPTH`); `delegation` opt object `{executor, changeId, expiresAt}` (validated at start and re-validated at every delegated dispatch) | `instance_json`, plus `"duplicate": true` when `(definition_id, trigger_event_id)` already has an instance (idempotent start — the existing instance is returned). Disabled definition → `VALIDATION_FAILED`. |
| `workflow.signal` (`WorkflowService::signal` → `signal_instance`, 2956) | `workflow:signal` | `instanceId` req; `name` req (signal name); `payload` opt (any JSON, default `{}`) | Instance/step acknowledgement object including `instanceId`, `definitionId`, `definitionVersion`, `signalName`, `stepKey` (exact top-level keys vary by path — see §Not documented). |
| `workflow.cancel` (`WorkflowService::cancel` → `cancel_instance`, 3057) | `workflow:manage` | `instanceId` req; `reason` req | `instance_json` (status cancelled) — fields include `instanceId`, `definitionId`, `definitionVersion`, `status`. |
| `workflow.describe` (`WorkflowService::describe` → `describe_instance`, 3101) | `workflow:read` | `instanceId` req | Instance detail including timers/signals: fields observed include `id`, `name`, `payload`, `purpose`, `fireAt`, `fired`, `consumed`, `createdAt` (full shape not pinned here — see §Not documented). Phase 2 W7 adds per-exec-node reconciliation fields: `reconciliationVerdict` (latest verdict or null), `nextReconcileAt` (next scheduled reconciliation query or null), `reconciliationRequired` (derived flag — `uncertain` for longer than the 1 h backoff cap; never stored), `verdicts` (append-only history, each `{verdict, source, evidenceSource, decidedBy, evidenceRef, note, decidedAt}`). |
| `workflow.getInstance` (`get_instance`, 3166) | `workflow:read` | `instanceId` req | `instance_json`. |
| `workflow.listInstances` (`list_instances`, 3172) | `workflow:read` | `definitionId`, `status` opt filters; `limit` opt int (default 50, clamp 1–200), `offset` opt int (default 0) | Bare array of `instance_json` (no `total` — verify against §Not documented). |
| `workflow.advance` (`advance`, 3208) | `workflow:manage` | `instanceId` req | `instance_json` after advancing (loop cap 100 steps; terminal instance returned as-is). |
| `workflow.processTimers` (`process_timers`, 2446) | `workflow:manage` | `limit` opt integer | Timer-processing summary with `firedCount`, and per-timer `timerId`, `instanceId`, `definitionId`, `definitionVersion`, `stepKey`, `purpose`, `fired`. |
| `workflow.checkStep` (`check_step`, 3229) | `workflow:manage` | `instanceId` req; `stepKey` req; `outcome` req — must be `completed`, `failed`, or `retry`; `note` opt (≤ 500 chars) | Step/instance object including `instanceId`, `definitionId`, `definitionVersion`, `stepKey`, `actionType`, `attempt`, `maxAttempts`, `errorCode`. Terminal instance → `VALIDATION_FAILED`. Phase 2 W7: an `uncertain`/`state-check` **exec node** for the step key resolves first via the shared verdict machinery (outcome `completed`→`operator_completed`, `failed`→`operator_failed`, `retry`→`operator_retry`; source `workflow.checkStep`, evidence source `operator`; verdict row + node transition + slot release + unblock + `molecule.workflow.node.reconciled` + audit in one tx) — several matching nodes → `VALIDATION_FAILED` (resolve by node path via `workflow.reconcile`); no matching exec node → the flat path below, unchanged. On a terminal instance only `completed`/`failed` (Gate 1 §8 rule 2b); a verdict on an instance whose compensation phase is already terminal → `LATE_RECONCILIATION_REFUSED_TERMINAL`. A `retry` of a non-idempotent action needs a non-empty `note` (4C attestation). |
| `workflow.reconcile` (`reconcile`, 8182) | `workflow:manage` | `instanceId` req; `nodePath` req; `verdict` req — one of `external_succeeded`, `external_failed`, `external_in_progress`, `operator_completed`, `operator_failed`, `operator_retry` (Gate 2 §3.4); `evidenceRef` opt (≤ 500 chars, **required** for `external_*` verdicts — an adapter verdict without adapter evidence is not a verdict); `note` opt (≤ 500 chars; required as 4C attestation for `operator_retry` of a non-idempotent action) | Resolves an `uncertain` exec node (Phase 2 W7, G2-OD-2/G2-OD-5). Verdict row + node transition + Relay-slot release + compensation unblock + `molecule.workflow.node.reconciled` event + audit in one tx (OD-19). `external_succeeded` → node `completed` (output ref = `evidenceRef`); `external_failed` → `failed` (error code = `evidenceRef`); `external_in_progress` → stays `uncertain`, `next_reconcile_at` = now + 300 s, no event, no advance; `operator_completed`/`operator_failed`/`operator_retry` → `completed`/`failed`/`pending` (attempt reset, same logical operation id). A resolving verdict on a non-terminal instance advances it (returns the advanced instance JSON); on a terminal instance returns `{instanceId, nodePath, nodeStatus, verdict, evidenceSource, compensationPhase, instanceStatus}` and never reopens it. Refusals: non-`uncertain` node → `VALIDATION_FAILED`; terminal compensation phase → `LATE_RECONCILIATION_REFUSED_TERMINAL` (audited); `operator_retry` / `external_in_progress` on a terminal instance → `VALIDATION_FAILED` (rule 2b). |
| `workflow.resume_compensation` (`resume_compensation`, 8364) | `workflow:manage` | `instanceId` req | Re-invokes W5's `run_compensation` for a stranded post-terminal compensation phase (Phase 2 W7, OD-12). `pending` → `running` (tx + audit) then the driver runs; `running` → the driver re-runs (re-entrant; node rows authoritative, `compensation_position` a hint — completed steps never re-run). Returns `instance_json` after the run. Refusals: `needs_intervention` (or a `running` phase with an uncertain compensation node) → `COMPENSATION_BLOCKED_NEEDS_INTERVENTION` (resolve the nodes first); terminal phases (`completed`/`partial`/`failed`/`abandoned`), `not_started`, or a non-`failed` instance → `COMPENSATION_NOT_RESUMABLE`. The definition must load + parse before the phase moves, else `VALIDATION_FAILED` (`DEFINITION_UNAVAILABLE`). |
| `workflow.releaseRelaySlot` (`release_relay_slot`, 8487) | `workflow:manage` | `instanceId` req; `stepKey` req; `reason` req (≤ 500 chars, secret-scanned — the explicit acknowledgement that the external operation may still be running) | Frees a Relay concurrency slot held by an `uncertain` `relay.job.submit` node WITHOUT resolving it (Phase 2 W7, G2-OD-4, contract matrix §8.4). Sets the job `status = 'released'` + `reconciliation_status = 'uncertain'` (one tx + audit `workflow.relay_slot.release`); the node stays `uncertain` and still requires reconciliation. Returns `{instanceId, stepKey, nodePath, jobId, groupId, released: true, nodeStillUncertain: true}`. Refusals: no uncertain relay node for the key, or several (`VALIDATION_FAILED` — resolve by node path via `workflow.reconcile`); no job row; job already `closed`/`released` (slot already free). A later resolution still records `reconciliation_status = reconciled_*` on the released job row. |
| `workflow.abandon_compensation` (`abandon_compensation`, 8631) | `workflow:manage` | `instanceId` req; `reason` opt (≤ 500 chars, secret-scanned) | Operator escape hatch for a compensation run that cannot proceed (Phase 2 W7, Gate 1 I-12; W5 handoff addition). Sets phase `running`/`pending`/`needs_intervention` → `abandoned` (terminal — never runs again) in a tx with audit (`workflow.compensation.abandon`); node rows are left as they are (completed steps stay completed, unrun steps stay unrun — abandoning claims no rollback). Returns `instance_json`. Refusals: non-`failed` instance or a terminal phase → `COMPENSATION_NOT_RESUMABLE`. |

### events — all 14 `events.*` methods, plus `itsm.outbox.*` and `events.kafka.*`

Handlers in `rust/src/events.rs`. The stored-event envelope is `outbox_envelope` (snake_case, quoted in §Shared envelopes). `events.list` filters: `module` (maps `itsm` → `itsm.%`, `molecule` → `molecule.%`, `security` → `molecule.security.%`, `network` → `molecule.network.%`, `aaa` → `molecule.security.%` + `molecule.network.%`, `secrets` → `molecule.security.secret_%`, anything else → `<value>%` prefix match), `eventType`, `actorId`, `aggregateId`, `from`, `to`, plus `limit` (default 50, clamp 1–200) / `offset` (default 0).

| Method | Permission | Params (required / optional) | Result |
|---|---|---|---|
| `events.list` (`list_events`, 947) | `events:read` | All filters optional (see above); `limit`/`offset` | `{"events": [<envelope>, …], "total": <int>, "limit": <int>, "offset": <int>}` — `total` uses exactly the same filters as the page. |
| `events.get` (`get_event`, 1029) | `events:read` | `eventId` req | Single envelope. |
| `events.schema.list` (`list_schemas`, 1038) | `events:read` | `eventType`, `prefix` opt | Array of `{schemaId, eventType, version, compatibility, supersededBy, createdAt, …}` (field list from the row JSON; see §Not documented for the full field set). |
| `events.schema.get` (`get_schema`, 1101) | `events:read` | `eventType` req; `version` opt integer | Single schema object including `fields` plus the list fields above. |
| `events.dlq.list` (`dlq_list`, 1800) | `events:read` | `consumer`, `eventType` opt; `limit` opt int | Array of dead-letter deliveries: `{eventId, eventType, consumer, status, attempts, lastError, createdAt, …}`. |
| `events.rules.list` (`list_rules`, 2425) | `events:read` | (no params observed beyond `sessionId`; `limit`/`offset` not confirmed — see §Not documented) | Array of ECA rule objects. |
| `events.rules.get` (`get_rule`, 2443) | `events:read` | `ruleId` req | Rule object incl. `{id, ruleId, ruleVersion, actions, conditionResult, correlationId, triggeringEventId, createdAt, durationMs}` (keys observed in the handler's JSON construction). |
| `events.rules.create` (`create_rule`, 2503) | `events:manage` | `triggerEventType` req; `id`, `name` opt | Created rule object. |
| `events.rules.update` (`update_rule`, 2555) | `events:manage` | `ruleId` req; `triggerEventType` opt | Updated rule object. |
| `events.rules.enable` / `.disable` (`enable_rule` / `disable_rule`, 2614/2618 → `set_rule_enabled`) | `events:manage` | `ruleId` req | Updated rule object (via `eca_rule_json`). |
| `events.rules.test` (`test_rule`, 2625) | `events:read` | `eventId` req; `ruleId` opt (or an inline rule — see §Not documented) | `{"eventId", "ruleId", "matched": <bool>, "actionsWouldFire": […], "note": …}` — a dry run: nothing is executed and no run row is written. |
| `events.kafka.status` (`kafka_status`, 2691) | `events:read` | — | `{"configured": <bool>, "broker": <string|null>, "state": <string>, "tls": <bool>, "saslMechanism": <string|null>, "saslUsername": <string|null>, "passwordSecretRef": <string|null>, "note": <string|null>}` — the API-key/password value is never returned, only the secret reference. |
| `events.kafka.configure` (`kafka_configure`, 2728) | `events:manage` | `broker` req — must be `host:port`, **no URL scheme** (`://` → `VALIDATION_FAILED`); `saslMechanism` opt; `saslUsername` opt; `passwordSecretRef` opt (secret reference, not a value); TLS flag — see §Not documented | Kafka config object (same shape as `kafka.status` result). |
| `itsm.outbox.status` (`outbox_status`, 1184) | `events:read` | — | `{"total", "pending", "dispatched", "failed", "deadLetter", "deadLetterDeliveries", "oldestPending", "oldestPendingAgeSeconds", "perConsumerPending": {…}, …}` (keys observed in the handler). |
| `itsm.outbox.list` (`outbox_list`, 1229) | `events:read` | `eventType`, `status`, `aggregateId`, `entityId` opt; `limit` (default 50, clamp 1–200) / `offset` | `{events: [<envelope>, …], total, limit, offset}` (same page shape as `events.list`). |
| `itsm.outbox.dispatch` (`outbox_dispatch`, 1440) | any of `events:manage`, `itsm.incident:write` | `limit` opt int (default 100, clamp 1–1000); `consumer` opt — must be one of `eca`, `local-sweep`, `kafka`, `search-indexer`, `intel`, `workflow` | Dispatch summary from `dispatch_events` (exact keys not pinned here — see §Not documented). |
| `itsm.outbox.retry` (`outbox_retry`, 1636) | `events:manage` | `eventId` req; `reason` req | `{"eventId", "retried": true, "status": "pending"}`. Only `failed`/`dead_letter` events can be retried. |
| `itsm.outbox.discard` (`outbox_discard`, 1675) | `events:manage` | `eventId` req; `reason` req | Discard acknowledgement (event + deliveries moved to `dead_letter`; the row is never deleted). Exact result keys not pinned — see §Not documented. |
| `itsm.outbox.replay` (`outbox_replay`, 1722) | `events:manage` | `reason` req; **scope required** — at least one of `aggregateId`, `eventType`, `from`, `to` (no replay-everything without a scope); `limit` opt int | Replay summary (exact keys not pinned — see §Not documented). |

### search — all 12 methods

Handlers in `rust/src/search.rs` (`search.*`) and `rust/src/elasticsearch.rs` (`search.elasticsearch.*`). There is deliberately **no** `search:read` permission: `search.query` is gated per record class by that class's `:read` permission (a caller with no applicable `:read` sees `null` counts and no results, never an error), and `search.status` / `search.mappings.list` are session-readable. `search:admin` gates `search.reindex`, `search.reconcile`, `search.mappings.update`, and all six `search.elasticsearch.*` methods.

#### `search.query` — session-only, `search_query` (`search.rs:2650`)

| Param | Type | Required | Notes |
|---|---|---|---|
| `query` | string | no (default `""`) | Empty/missing query is valid and returns no results (not an error). The query string is never logged. |
| `recordTypes` | string[] | no | `p_opt_string_array`. |
| `state`, `assignee`, `owner`, `category`, `dateFrom`, `dateTo` | string | no | Filters. |
| `limit` | integer | no (default 20, clamp 1–100) | |
| `offset` | integer | no (default 0, ≥ 0) | |

Result:

```json
{"results": [{"recordType": "incident", "recordId": "…", "number": "…", "title": "…",
              "snippet": "…", "state": "…", "rank": 1.0, "updatedAt": "…"}],
 "total": 4, "degraded": false, "lag": 0, "provider": "sqlite-fts5",
 "degradationNotice": null}
```

`provider` is the active provider (`sqlite-fts5` or Elasticsearch when configured); `degraded`/`lag` report index lag and are never hidden. ES candidates are re-fetched and re-validated in Rust before being returned, so the cluster never decides what a caller may see.

#### `search.status` — session-only, `search_status` (`search.rs:2816`)

No params. Result (flat object; fields observed in the handler): `{"provider", "degraded", "lag", "pendingEvents", "lastIndexedEventId", "counts": {…per-type counts, null for types the caller cannot read…}, "total", "indexed", "done", "backfill", "capabilities", "elasticsearch": {…}, "integrity", "mappingVersions", "redactionVersion", "schemaCurrent", "schemaVersion", "sqliteVersion", "staleMappingRows", "degradationNotice"}`. The README's note that `search.status` carries `backfill`, `capabilities`, `redactionVersion`, `schemaCurrent`, `sqliteVersion`, `staleMappingRows` agrees with the code.

#### `search.reindex` — `search:admin`, `search_reindex` (`search.rs:3004`)

| Param | Type | Required |
|---|---|---|
| `recordType` | string | no |

Result: `{"recordType", "status", "indexed", "total", "skipped", "drift", "durationMs", "lastSourceId", "elasticsearch": {…}, "note"}` (keys observed in the handler).

#### `search.reconcile` — `search:admin`, `search_reconcile` (`search.rs:3394`)

No params beyond `sessionId`. Result shape not pinned in this pass — see §Not documented.

#### `search.mappings.list` — session-only, `search_mappings_list` (`search.rs:3418`)

No params. Returns an array of `{recordType, mappingVersion, textFields: […], filterFields: […], neverIndexed: […]}`.

#### `search.mappings.update` — `search:admin`, `search_mappings_update` (`search.rs:3556`)

| Param | Type | Required |
|---|---|---|
| `recordType` | string | yes |

Result: the updated mapping object, same shape as a `search.mappings.list` element (bumps `mappingVersion`). The UI deliberately does not call this method (brief specifies a read-only mappings view) — it exists in the engine only.

#### `search.elasticsearch.*` — all `search:admin`, `rust/src/elasticsearch.rs`

| Method | Handler (line) | Params | Result |
|---|---|---|---|
| `search.elasticsearch.configure` | `elasticsearch_configure` (1735) | `baseUrl` req; `model` opt (default `"b"` — from the handler's `p_opt_str(params, "model")`); `apiKeySecretId` req (secret reference only — the key value is never returned/logged/emitted) | ES config object. TLS/other options not pinned — see §Not documented. |
| `search.elasticsearch.getConfig` | `elasticsearch_get_config` (1829) | — | ES config object (secret reference only). |
| `search.elasticsearch.disable` | `elasticsearch_disable` (1843) | — | Acknowledgement object. |
| `search.elasticsearch.probe` | `elasticsearch_probe` (1877) | — (params not pinned — see §Not documented) | Probe result object. |
| `search.elasticsearch.rebuild` | `elasticsearch_rebuild` (1908) | — (params not pinned) | Rebuild summary. |
| `search.elasticsearch.reconcile` | `elasticsearch_reconcile` (1933) | — (params not pinned) | Reconcile summary. |

### `app.ping` / `relay.health`

- `app.ping` — public, inline (`handlers.rs:631`): no params; `data` is `{"status": "ok", "apiVersion": "1"}`. The only method whose `data` is a fixed literal with no engine state.
- `relay.health` — `relay:read`, `rpc_health` (`relay.rs:3839`): documented in full under §relay above.

## Discrepancies

Discrepancies are places where a doc in `docs/` or `README.md` disagrees with the code at HEAD. Historical changelog entries that describe a *past* state are **not** listed as discrepancies unless they are presented as current state; the two README items below are current-state claims (or a current-state section contradicting a later section of the same file).

1. **README.md line 196 — Security Events "read-only — no acknowledge method exists" — FIXED in the #14 commit.** The current code has `aaa.securityEvents.acknowledge` (`handlers.rs:837` → `acknowledge_security_event`, `handlers.rs:4208`; permission `any of audit:read, aaa.intent:read` in the dispatch arm). The same README contradicted itself: lines 1904 and 1942–1944 describe the acknowledge method (triage marker, `aaa.intent:read` so a read-only user can acknowledge), and lines 2785–2789 record "`aaa.securityEvents.acknowledge` implemented". Line 196 sat in a Phase C feature list that was not updated when acknowledge landed; the #14 commit corrects it to "Security Events (acknowledgeable — `aaa.securityEvents.acknowledge`)". The Phase D open-items paragraph (line 2585) still lists "no security-event acknowledge" as a dated Phase D item; it carries a Step 13 closure annotation in the same style as the line 2785 item. No live contradiction remains.
2. **`docs/itsm/MOLECULE_ITSM_PERMISSION_MATRIX.md` §0 — "the engine enforces exactly 13 permissions" is stale.** The matrix is explicitly a Step 1 design note ("NOT IMPLEMENTED — design note only", dated 2026-12-01), so §0 was true when written — but it is still presented as the "Verified baseline (what exists today)" and is now false: `ALL_PERMISSIONS` (`engine.rs:31-85`) has **54** entries, Admin holds all 54, and the four built-in roles hold 54 / 27 / 15 / 10 permissions respectively (see §Auth model). (#35 amendment: 54, not 52 — `update:admin` added.) The matrix's own later annotations already record the implemented additions (e.g. §1 marks `itsm.problem:read/write`, `itsm.request:read/write` IMPLEMENTED Step 4; §3.11 records `intel:admin` implemented Step 9 *instead of* the D-01-decided `ml:configure`, which was **never seeded** — `ml:configure` appears nowhere in `rust/src/`). A reader taking §0 at face value will undercount the permission set by 41. The fix is a dated correction note on §0, not a rewrite of the design history.
3. **Same matrix, §3.10/§3.11 vs code — these agree and are *not* discrepancies (recorded to avoid re-checking):** §3.10's "no `search:read`; `search:admin` gates `search.reindex`, `search.reconcile`, `search.mappings.update` only; `search.status`/`search.mappings.list` session-readable" matches `search.rs` exactly; §3.11's "read intelligence status/providers/use cases: any valid session" matches `intel.status` / `intel.provider.list` / `intel.provider.health` / `intel.decision.list` / `intel.decision.get` / `intel.feedback.record` (all session-only in the code). One nuance the matrix does not state: `intel.feedback.list` is `intel:admin`, not session-only, and `intel.features.extract` / `intel.decision.request` use the *record's* `:read` permission dynamically (`record_permissions`, `itsm_step9.rs:212-222`), not a fixed permission.
4. **README.md line 12 vs lines 2003/2070 — intermediate count, not a live discrepancy.** The README status line was refreshed in W11 to schema v28 / 430 methods; this inventory verifies **430** at HEAD `6c2953c` (Phase 1 `workflow.catalog.get`; W6 `workflow.recover`; W7 `workflow.reconcile`, `workflow.resume_compensation`, `workflow.releaseRelaySlot`, `workflow.abandon_compensation`; #35 nine `update.*`). Lines 2003/2070 say "358 total" — that is the Step 14 changelog entry (343 + 15), a historical count that the changelog narrative never re-states at the end. No action needed unless the changelog is meant to be re-read as current state.
5. **`relay.evidence.delete` doc comment vs its permission (code-internal, noted for the schema series).** The handler comment (`relay.rs`, above `rpc_evidence_delete`) says "Admin only (`relay:evidence_read`)" — i.e. the comment claims Admin-only while the enforced permission is `relay:evidence_read`, which Read-Only also holds (via `checks:read`-style grants? — no: Read-Only holds `relay:read`, **not** `relay:evidence_read`; see `BUILTIN_ROLES`). In fact only Admin holds `relay:evidence_read` among built-in roles, so the comment's outcome is right for built-in roles but the mechanism is a distinct permission, not Admin-ness, and a custom role with `relay:evidence_read` could delete evidence. The table records the enforced permission (`relay:evidence_read`), not the comment's paraphrase. Same pattern: `relay.evidence.delete` is the only delete in the relay surface gated by a `:read`-suffixed permission — worth a rename or a comment fix, not a code change.
6. **No `kafka.*` namespace (README line 12 says "20 Kafka topics" — topics, not methods).** Any doc or client that assumes `kafka.*` methods exist will fail with `-32601`; the Kafka surface is `events.kafka.status` / `events.kafka.configure` only. This is a naming note, not a code/doc contradiction found in a doc — no doc checked here claims `kafka.*` methods.

## Not documented

Anything in this section was **not** documented (or only partially) because the shape could not be determined from the code within this pass. Nothing here was guessed.

- **Per-method request/response shapes for the 173 `itsm.*` methods** (incidents, changes, problems, requests, CMDB, catalog, SLA, knowledge, approvals, custom fields) beyond the inventory table (name, handler, permission). The handlers exist in `rust/src/itsm.rs` / `itsm_step4.rs` and their params/results are derivable from `p_str`/`p_opt_str` calls and `*_json` constructors, but extracting all 173 shapes was out of scope for this file; a follow-up pass should do them namespace by namespace. Known partial facts recorded so far: list methods return `{<plural>, total, limit, offset}`; `get` methods accept `id` (or `number` for incidents); several mutations require a `version` param for optimistic concurrency (`check_version`); `itsm.change.*` transitions take `toState`-style params in some handlers — none of this is pinned per-method here.
- **Per-method shapes for `integration.*` (30), `intel.*` (45, beyond the permission notes in §Discrepancies item 3), `aaa.*` (35, beyond the table), `users.*` / `roles.*` / `sessions.*` / `audit.*` / `policies.*` / `settings.*` (19)** — same reason: inventory only. The `aaa.*` read methods' `require_any` lists are in the table; their filter params and result row shapes were not extracted.
- **`workflow.signal` / `workflow.describe` / `workflow.listInstances` exact result keys.** `signal_instance` and `describe_instance` build their results from several branches (waiting timers, consumed signals); only the field names observed in grep output are listed in §workflow. `listInstances` returns a bare array of `instance_json` per the code read (`workflow.rs:3172-3200` builds `out` as an array), but the presence/absence of a `total` was not confirmed by reading the tail of that function.
- **`events.schema.list` / `events.schema.get` full field sets; `events.rules.list` params; `events.rules.test` inline-rule form; `events.rules.create` / `.update` full param sets (only `triggerEventType`/`id`/`name`/`ruleId` were extracted); `itsm.outbox.dispatch` / `.discard` / `.replay` exact result keys; `itsm.outbox.status` full field set.** The handler bodies exist in `events.rs`; the result `json!` blocks were only partially read.
- **`search.reconcile`, `search.elasticsearch.probe` / `.rebuild` / `.reconcile`, `search.elasticsearch.configure` TLS options.** Params/results not extracted; the Elasticsearch handlers live in `elasticsearch.rs:1735-1960`.
- **`checks.*` / `textfsm.*` pack and template shapes.** Method names, routing (`checks::dispatch`, `checks.rs:5174`), and per-method permissions (`checks:read`/`manage`/`publish`) are documented; pack/template JSON shapes (fields, versions, validation rules) live in `checks.rs` (`pack_json` line 491, `template_json` line 538, `pack_create` 3775ff.) and were not extracted.
- **`relay.device.compareBaseline` full contract.** The result keys quoted in §relay (`ciId`, `baselineId`, `comparedAt`, `eligible`, `matches`, `differences[{field, expected, actual}]`) were read from the handler, but the *request* params, the `eligible`/`baseline_eligibility` rules, and the facts shape it compares were not fully extracted — and the committed code's facts handling is the subject of the uncommitted working-tree change noted at the top (facts top-level vs `details.facts` fallback) and of issue #13. Do not treat the quoted shape as final until the #13 fix lands and a passing run is observed.
- **`relay.device.setPlatformFacts` / `getPlatformFacts` and `relay.platform.listCapabilities` / `setCapability` shapes.** Inventory only (names, handlers, permissions). The platform-facts JSON shape is the same facts contract as `compareBaseline` (see above).
- **Session/token field formats.** `sessionId` values are opaque tokens (hashed server-side); their length/format is not specified in the code read and is not documented here. `AuthPolicy` defaults (min password length, lockout threshold/minutes, session idle minutes, recovery-code count) live in `engine.rs:200-240` (`AuthPolicy::default`) and were not transcribed — the values matter for `auth.login`/`auth.setupFirstAdmin` errors and should be added by the policy-schema pass.
- **Renderer-side contract (`src/shared/ipc.ts`, `src/renderer/lib/api.ts`).** This file documents the Rust engine only. Whether the TypeScript `MoleculeApi` exposes all 430 methods (the README notes 358 at Step 14 and later additions) was not checked — a renderer-coverage check belongs in a follow-up. (Automation Studio Phase 1 added `workflow.catalog.get` to the renderer plumbing — `ipc.ts`, `preload.ts`, `webBridge.ts`, `api.ts` — and the Workflows pages consume it; Phase 2 W7 added the four reconciliation methods to `ipc.ts` only; #35 added the nine `update.*` methods plus `app.updateRun` to `ipc.ts`, `preload.ts`, `webBridge.ts`, `api.ts`, and the Settings Updates tab consumes them; the remaining renderer coverage was not re-audited.)
- **Counts quoted from README line 12 for non-method schemas** ("424 registered event types, 20 Kafka topics") were **not** verified here; they belong to the event-catalogue and Kafka companion files.

> Vault amendment (2026-12-07, issue #36 Phase 1): **458** distinct
> names in `is_known_method` (430 + 28 new `vault.*` methods:
> `vault.status`, `vault.secrets.list/create/rotate/revoke/unrevoke/delete`,
> `vault.bindings.list/bind/unbind`, `vault.testSecret`,
> `vault.kek.rotate/abortRotation`,
> `vault.degraded.acknowledge/revokeAcknowledgement`, `vault.promote`,
> `vault.audit.list/openAttempts/recover`,
> `vault.migration.status/run/reset`, `vault.destruction.cleanup`,
> `vault.restore.reconcile`, `vault.checkpoint`,
> `vault.reservation.reserve`, `vault.config.set`, `vault.leases.list`).
> All require `vault:admin` except status/list/bindings-list
> (`vault:admin` or `vault:use`). No method returns a secret value
> or wrapped DEK. Key-backup export/import is CLI-only
> (`vault-key-export` / `vault-key-import`); no RPC takes a passphrase.

> Docker adapter amendment (2026-12-07, issue #35): **459** distinct
> names in `KNOWN_METHODS` (458 + `update.reconstruct`, signed
> maintenance only). `app.updateRun`/`app.updaterStatus` are web-bridge
> methods, not engine RPCs. Every known method is classified exactly
> once Read/Write/Update for the durable gate (`docker_gate.rs`);
> all `vault.*` methods classify Write (refused while gated — vault
> reads can audit, so none are gate-safe reads).

> Verify-loop amendment (2026-12-07, issue #1 Step 18): **462**
> distinct names in `KNOWN_METHODS` (459 + `checks.verify.run`,
> `checks.rollback.execute`, `checks.rollback.get`).
> `checks.verify.run {changeId?, packId, packVersion?,
> parameters?, targetCiIds?, phase?: post|soak, preRunId?, mode?,
> delegationId?, parentRunId?}` returns `{runId, immediateRunId,
> verdict, immediateVerdict, finalVerdict, finalRunId, state,
> phase, mode, changeId?, packId, packVersion, targetCiIds,
> preRunId, pendingSoak, pendingSoaks, dimensions
> {configuration, operational}, verificationFailureReason,
> results, authContextId, authContextExpiresAt, rollback}`.
> Mode table: no mode + no changeId defaults `device-health`;
> changeId without explicit mode refused; `device-health` with
> changeId refused; `change-linked` without changeId refused.
> `checks.rollback.execute {changeId, delegationId?}` is the
> one-tap "Restore pre-change configuration"; authorization is
> recorded before execution, and execution refuses honestly while
> the Relay contract has no restore capability.
> `checks.rollback.get {changeId}` is Read-classified for the
> docker gate; verify/rollback.execute classify Write.
> `checks.run.get` also returns `finalVerdict`, `finalRunId`,
> `pendingSoak(s)`, `mode`, `parentRunId`, `dimensions`,
> `templateVersions`, `rollback`, `diffs` (per-check compare
> diffs); `checks.run.list` rows carry the same full shape.
> `workflow.catalog.get` returns catalogue v4 (15 actions,
> `relayCapabilities` incl. `verify.run`). `workflow.recover`
> also runs the due-soak sweep and returns `soakSweep`.
