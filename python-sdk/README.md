# Molecule Python SDK — Phase C skeleton (C4)

Pure-Python client for the `molecule-engine` sidecar, speaking
**JSON-RPC 2.0 over stdio (NDJSON)** — the primary integration path in
`../docs/phase-c-contract.md` (frozen, `apiVersion: "1"`). The engine is
the sole authority for authentication, authorisation, policy,
accounting, and audit. This SDK never reads the engine database
(`molecule.db`) or any secret store directly, never bypasses a
permission / approval / audit rule, and never logs or raises with a
plaintext secret, password, TOTP/recovery code, or session token.

> **Status: skeleton.** Correct, typed, documented, tested against a
> fake engine — not a full client library for every future method.
> Write methods that the contract gates behind `user:admin` /
> `policy:admin` / `service:admin` (user create/update, role create,
> TACACS+/RADIUS config writes, secret create/rotate) are deliberately
> **not** exposed here; the read surface plus approval-request is the
> engineer-facing core. If scope forces a choice, the Rust engine +
> Electron integration win over growing this SDK.

## Install

Python **3.12+**, stdlib only — no runtime dependencies to install.

```bash
cd python-sdk
python3 -m pip install -e .        # or: pip install .
# No venv needed for a try-out; for import without installing:
PYTHONPATH=$PWD python3 -c "import molecule_sdk"
```

## Quickstart

```python
from pathlib import Path
from molecule_sdk import MoleculeClient

with MoleculeClient(data_dir=Path("/tmp/molecule-data")) as client:
    print(client.app_status())          # no session needed
    login = client.login("admin", "correct horse battery staple")
    if login.mfa_required:
        # MFA flow — see below; login.pending_session_id is the handoff
        login = client.mfa_challenge(login.pending_session_id, "123456")
    session_id = login.session_id       # keep in memory only, never log it
    users = client.list_users(session_id)
    audit = client.list_audit(session_id)
    client.logout(session_id)
```

`MoleculeClient(engine_path="molecule-engine", data_dir=..., timeout=10.0)`
spawns the engine as a subprocess with `MOLECULE_DATA_DIR` set, verifies
it answers `app.ping` within 5 s, and shuts it down cleanly on context
exit (stdin EOF → wait → SIGTERM → SIGKILL). Every privileged call takes
the caller's `session_id` and passes it through; the engine enforces
permissions and returns `PERMISSION_DENIED` (raised as
`PermissionDeniedError`) when the session lacks one. The SDK performs
no permission check of its own and never works around a denial.

## Auth flow (incl. MFA)

1. **First run only** — `setup_first_admin(username, password,
   enable_mfa=False)` creates the first admin, once, when the DB has no
   users (engine-enforced). It returns recovery codes **once** — store
   them securely; the SDK never logs them and they are never returned
   again.
2. `login(username, password)` → `LoginResponse`:
   - no MFA: `session_id` set, `mfa_required=False` — use that session id.
   - MFA required: `pending_session_id` set, `mfa_required=True`,
     `session_id` is `None`. This is the pending-session handoff that
     fixes the Phase A/B gap (the renderer previously had no session id
     to pass to MFA).
3. `mfa_challenge(pending_session_id, code, method="totp")` — pass the
   pending id (never `""`; the SDK raises `ValueError` locally if it is
   empty) and a 6-digit TOTP code, or a single-use recovery code with
   `method="recovery-code"`. Returns the completed `LoginResponse` with
   a real `session_id`.
4. `logout(session_id)` revokes the session engine-side; drop your
   in-memory copy too.

Wrong credentials return the same generic `InvalidCredentialsError`
for unknown users as for a wrong password (no account-enumeration leak).
5 failed logins → 15 min lockout (`AccountLockedError`). Sessions are
opaque 256-bit tokens, 8 h absolute / 30 min idle (engine policy).

## Methods

Every method below is one JSON-RPC call (same method name) unless noted.
Permissions are **engine-enforced**; the table states what the contract
requires where it specifies it, and "engine-enforced" where the contract
leaves the exact permission to the engine — the SDK never assumes one.

| Method | RPC | Permission (engine-enforced) |
|---|---|---|
| `ping()` | `app.ping` | none (liveness) |
| `app_status()` | `app.getStatus` | none |
| `setup_first_admin(u, p, enable_mfa)` | `auth.setupFirstAdmin` | none — only when no users exist |
| `login(u, p)` | `auth.login` | none |
| `mfa_challenge(pending, code, method)` | `auth.mfaChallenge` | pending session only |
| `logout(session_id)` | `auth.logout` | own session |
| `list_users(session_id)` | `users.list` | authenticated, read access |
| `get_user(session_id, username)` | *(client-side filter over `users.list` — no `users.get` exists in v1, so no RPC method is invented)* | as `users.list` |
| `list_sessions(session_id)` | `sessions.list` | authenticated |
| `list_health(session_id)` | `health.list` | authenticated |
| `get_auth_policy(session_id)` | `policies.getAuth` | engine-enforced (writes need `policy:admin`) |
| `list_aaa_policies(session_id)` | `aaa.policies.list` | authenticated, read access |
| `validate_intent(intent)` | *(local only — no RPC)* | none; shape check only, grants nothing |
| `request_approval(session_id, intent, reason)` | `aaa.approvals.request` | `aaa.apply:request` |
| `list_approvals(session_id)` | `aaa.approvals.list` | authenticated, read access |
| `list_audit(session_id, actor?, action?, from_?, to?)` | `audit.list` | `audit:read` |
| `verify_audit_chain(session_id)` | `audit.verifyChain` | engine-enforced |
| `get_tacacs_config(session_id)` | `aaa.tacacs.getConfig` | authenticated, read access |
| `list_tacacs_clients(session_id)` | `aaa.tacacs.listClients` | authenticated, read access |
| `list_tacacs_accounting(session_id)` | `aaa.tacacs.listAccounting` | authenticated, read access |
| `get_radius_config(session_id)` | `aaa.radius.getConfig` | authenticated, read access |
| `list_radius_clients(session_id)` | `aaa.radius.listClients` | authenticated, read access |
| `list_radius_accounting(session_id)` | `aaa.radius.listAccounting` | authenticated, read access |
| `list_accounting(session_id)` | `aaa.accounting.list` | authenticated, read access |

Errors are typed (`molecule_sdk.errors`): `InvalidCredentialsError`,
`AccountLockedError`, `MfaRequiredError`, `MfaInvalidError`,
`SessionExpiredError`, `FirstAdminRequiredError`,
`PermissionDeniedError`, `NotConfiguredError`, `ValidationError`,
`ServiceUnavailableError` (engine died / `AUTH_SERVICE_UNAVAILABLE` —
offer a restart, never fake a successful auth), `TransportError`
(engine won't start, timeout, malformed reply). All carry the engine
`code`; messages are the engine's user-safe message verbatim.

## What is NOT supported

- **No PyO3 native module** — see "PyO3 decision" below.
- **No write/admin surface** in this skeleton: user/role create-update-
  delete, `policies.setAuth`, AAA policy create/update, TACACS+/RADIUS
  config/client writes, secret create/rotate/delete, session revoke,
  approval approve/reject. These are engine-gated admin operations;
  add them only as thin wrappers over the same `_call` path, with the
  contract's permission in the docstring.
- **No TACACS+/RADIUS protocol server.** Phase C scope is config +
  client registry + accounting records only; the engine reports the
  protocol server as `not-implemented` and this SDK never presents it
  as running.
- **No vendor renderers, no device access, no live-device work.**
  `validate_intent()` is a client-side shape check only; the engine
  validates, authorises, approves, and audits every real change.
- **No second auth engine.** No JWT, no local password hashing, no
  session store in Python — auth lives entirely in the Rust engine.
- **No DB / secret access.** The SDK never opens `molecule.db`, the OS
  credential store, or the key file. Secret storage health is reported
  by the engine (`health.list`); when the key-file fallback is in use
  the engine reports secrets as `degraded`, never `running`.
- Single-threaded use is assumed: one client, one engine, calls
  serialised by an internal lock. Concurrent clients against one engine
  process are not supported.

## PyO3 decision — DEFERRED (not built)

**Decision: do not add a PyO3 native module in Phase C.**

The spec lists PyO3 for "supported native in-process integrations"
(Master UI/UX spec, §2 architecture: "Python SDK via PyO3"), but the
frozen Phase C contract (`docs/phase-c-contract.md`) specifies the
**primary** integration path as JSON-RPC over stdio to the
`molecule-engine` sidecar — the same path Electron uses — and this SDK
implements exactly that. A PyO3 module would:

- add a native build toolchain (maturin, Rust–Python ABI coupling,
  per-platform wheels) for an SDK whose only job is to speak a
  line-delimited JSON protocol the stdlib already handles;
- duplicate the transport (a second, in-process way into the engine)
  with no capability the stdio path lacks — every method in the table
  above works over stdio, with identical auth, permission, and audit
  enforcement, because enforcement lives in the engine, not the transport;
- create a second surface that must be kept in lock-step with the
  `apiVersion: "1"` contract, for no user-visible benefit in Phase C.

Verified against the spec: PyO3 is named as a *supported* integration
option, not a *required* one for Phase C, and nothing in the frozen
contract requires in-process calls. The correct call for this phase is
therefore **defer**: ship the stdio JSON-RPC SDK now; revisit PyO3 only
if a concrete use case appears that stdio cannot serve (e.g. a measured
latency/throughput need for bulk operations, or an embedding that cannot
spawn a subprocess). If PyO3 is ever added, it **must** be a thin wrapper
over the same JSON-RPC client (same method names, same `ApiResult`
handling, same permission model) — never a second engine, never a
second auth path, and never direct DB/secret access from Python.

**Needs user approval:** this deferral. If the user wants the native
module after all, the follow-up is a thin PyO3 wrapper over this client
— it does not change any method, permission, or auth behaviour.

## Dependencies

| Dependency | Licence | Why |
|---|---|---|
| *(none — Python 3.12 stdlib only)* | — | `subprocess` + `json` + `dataclasses` + `logging` cover the whole transport; adding a dependency would add supply-chain and install burden for zero capability. |

No `requests`, no `pydantic`, no `maturin`/PyO3, no test framework
dependency (see Tests). Any future dependency must be justified here
with licence + why, per the Phase C brief.

## Tests

`pytest` is **not installed** in this sandbox, and nothing was
pip-installed for this task — so the runner is **stdlib `unittest`**:

```bash
cd python-sdk
python3 -m unittest discover -s tests -v
```

- `tests/test_client.py` — transport, status, login (+MFA pending flow,
  wrong-code, empty pending id), first-admin, logout, users/sessions/
  health/audit, policies, approvals, TACACS+/RADIUS read surface,
  intent validation, and a no-secrets-in-errors check — all against
  `tests/fake_engine.py`, a canned NDJSON test double. The fake is a
  test double for SDK logic only; it performs no real auth and must
  never be shipped as an engine.
- `tests/test_smoke_real_engine.py` — skipped unless
  `rust/ENGINE_READY.md` exists **and** the engine binary is present
  (`MOLECULE_ENGINE` env var, default
  `../rust/target/release/molecule-engine`). Flow, in a temp data dir
  that is cleaned up: first-admin → login → list users → audit →
  logout. Run explicitly:
  ```bash
  MOLECULE_ENGINE=../rust/target/release/molecule-engine \
    python3 -m unittest tests.test_smoke_real_engine -v
  ```

## Layout

```
python-sdk/
  pyproject.toml            # setuptools, stdlib-only, Python >=3.12
  README.md                 # this file
  molecule_sdk/
    __init__.py             # public exports
    client.py               # MoleculeClient (subprocess + NDJSON JSON-RPC)
    errors.py               # typed ApiError exceptions
    types.py                # v1 dataclasses mirroring src/shared/ipc.ts
    validation.py           # client-side AAA intent shape check only
  tests/
    fake_engine.py          # canned NDJSON test double (tests only)
    test_client.py          # unittest suite vs the fake engine
    test_smoke_real_engine.py  # skipped until rust/ENGINE_READY.md exists
```
