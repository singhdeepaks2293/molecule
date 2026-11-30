"""Engine client: spawns ``molecule-engine`` and speaks JSON-RPC 2.0
over stdio (one request per line, NDJSON), per docs/phase-c-contract.md.

Transport rules (frozen contract):
- ``MOLECULE_DATA_DIR`` is passed in the child environment.
- Every request: ``{"jsonrpc": "2.0", "id": <n>, "method": ...,
  "params": {...}}``; responses matched by ``id``.
- Every reply's ``result`` is the v1 ``ApiResult`` envelope
  (``{apiVersion: "1", ok: true, data}`` or ``{ok: false, error}``).
  An ``ok: false`` envelope is raised as a typed exception
  (see errors.py); a JSON-RPC ``error`` object is raised likewise.
- Engine must start within 5 s and answer ``app.ping``; shutdown is
  clean on stdin EOF, with SIGTERM then SIGKILL as fallback.
- If the engine exits unexpectedly the client raises
  :class:`ServiceUnavailableError` / :class:`TransportError` — it never
  fakes a successful auth.

Security rules (spec):
- Every privileged call takes the caller's ``session_id`` and passes it
  through; the SDK performs no permission check of its own and never
  bypasses one — the engine enforces permissions, approval, and audit.
- The SDK never opens the SQLite DB or any secret store directly.
- Passwords, TOTP/recovery codes, recovery codes at creation, and
  session tokens are NEVER written to logs or exception messages.
  Logging records only method names, request ids, and coarse outcomes.
"""

from __future__ import annotations

import json
import logging
import os
import subprocess
import threading
import time
from pathlib import Path
from typing import Any, Callable, TypeVar

from .errors import (
    MoleculeError,
    ServiceUnavailableError,
    TransportError,
    error_from_api,
)
from .types import (
    AaaPolicy,
    AccountingRecord,
    AppStatus,
    Approval,
    AuditEvent,
    AuthPolicy,
    FirstAdminResponse,
    HealthEntry,
    LoginResponse,
    RadiusClient,
    SessionInfo,
    TacacsClient,
    UserSummary,
)
from .validation import IntentValidationResult, validate_aaa_intent

logger = logging.getLogger("molecule_sdk")

T = TypeVar("T")

# Methods whose params contain secrets and must never be logged, even
# as keys/values. The client logs only method names, never params.
_SECRET_METHODS = frozenset(
    {
        "auth.login",
        "auth.mfaChallenge",
        "auth.setupFirstAdmin",
        "auth.changePassword",
        "auth.setupMfa",
        "auth.verifyMfaSetup",
        "auth.regenerateRecoveryCodes",
    }
)


class MoleculeClient:
    """Client for one ``molecule-engine`` subprocess.

    Use as a context manager (recommended — guarantees clean shutdown)::

        with MoleculeClient(data_dir=Path("/tmp/molecule-data")) as client:
            status = client.app_status()
            login = client.login("admin", "correct horse battery staple")
            ...

    Or manage the lifecycle explicitly with :meth:`start` / :meth:`close`.

    ``engine_path`` defaults to ``molecule-engine`` on PATH; pass an
    explicit path (or ``command=`` for tests / a fake engine) otherwise.
    ``data_dir`` sets ``MOLECULE_DATA_DIR`` for the child. ``timeout``
    is the per-request response timeout in seconds.
    """

    def __init__(
        self,
        engine_path: str | Path | None = None,
        *,
        data_dir: str | Path | None = None,
        command: list[str] | None = None,
        timeout: float = 10.0,
        startup_timeout: float = 5.0,
    ) -> None:
        if command is not None:
            self._command = [str(c) for c in command]
        else:
            self._command = [str(engine_path or "molecule-engine")]
        self._data_dir = Path(data_dir) if data_dir is not None else None
        self.timeout = timeout
        self.startup_timeout = startup_timeout
        self._proc: subprocess.Popen[str] | None = None
        self._next_id = 0
        self._lock = threading.Lock()
        self._closed = False

    # -- lifecycle -----------------------------------------------------

    def start(self) -> MoleculeClient:
        """Spawn the engine and verify it answers ``app.ping``."""
        if self._proc is not None and self._proc.poll() is None:
            return self
        self._closed = False
        env = dict(os.environ)
        if self._data_dir is not None:
            env["MOLECULE_DATA_DIR"] = str(self._data_dir)
        try:
            self._proc = subprocess.Popen(
                self._command,
                stdin=subprocess.PIPE,
                stdout=subprocess.PIPE,
                stderr=subprocess.PIPE,
                text=True,
                bufsize=1,
                env=env,
            )
        except (OSError, ValueError) as exc:
            raise TransportError(f"failed to start engine: {exc}") from exc
        deadline = time.monotonic() + self.startup_timeout
        while time.monotonic() < deadline:
            if self._proc.poll() is not None:
                rc = self._proc.returncode
                self.close()
                raise TransportError(f"engine exited during startup (rc={rc})")
            try:
                self.ping()
                return self
            except (TransportError, MoleculeError):
                time.sleep(0.1)
        self.close()
        raise TransportError("engine did not answer app.ping within 5 s")

    def close(self) -> None:
        """Shut the engine down cleanly: close stdin (EOF), wait, then
        SIGTERM, then SIGKILL. Idempotent."""
        if self._closed:
            return
        self._closed = True
        proc = self._proc
        self._proc = None
        if proc is None:
            return
        try:
            if proc.stdin and proc.poll() is None:
                proc.stdin.close()
            proc.wait(timeout=5)
        except subprocess.TimeoutExpired:
            proc.terminate()
            try:
                proc.wait(timeout=5)
            except subprocess.TimeoutExpired:
                proc.kill()
                proc.wait(timeout=5)
        except Exception:  # noqa: BLE001 - shutdown must not raise
            logger.debug("engine shutdown: ignoring error", exc_info=True)
        finally:
            # Close the pipes explicitly so no ResourceWarning leaks.
            for stream in (proc.stdin, proc.stdout, proc.stderr):
                try:
                    if stream is not None:
                        stream.close()
                except Exception:  # noqa: BLE001 - shutdown must not raise
                    pass

    def __enter__(self) -> MoleculeClient:
        return self.start()

    def __exit__(self, *exc: object) -> None:
        self.close()

    @property
    def is_running(self) -> bool:
        return self._proc is not None and self._proc.poll() is None

    # -- transport -----------------------------------------------------

    def _call(self, method: str, params: dict[str, Any] | None = None) -> Any:
        """One JSON-RPC request; returns the unwrapped ``data`` of the
        v1 ApiResult envelope, or raises a typed exception."""
        if self._proc is None or self._proc.stdin is None or self._proc.stdout is None:
            raise TransportError("engine is not running; call start() first")
        if self._proc.poll() is not None:
            raise ServiceUnavailableError(
                "AUTH_SERVICE_UNAVAILABLE",
                "engine process exited unexpectedly; restart required",
            )
        with self._lock:
            self._next_id += 1
            req_id = self._next_id
            request = {
                "jsonrpc": "2.0",
                "id": req_id,
                "method": method,
                "params": params or {},
            }
            line = json.dumps(request)
            # Log method + id only. Never params (may hold secrets) and
            # never the session token.
            logger.debug("-> %s id=%s", method, req_id)
            try:
                self._proc.stdin.write(line + "\n")
                self._proc.stdin.flush()
            except (BrokenPipeError, OSError) as exc:
                raise ServiceUnavailableError(
                    "AUTH_SERVICE_UNAVAILABLE",
                    "engine process exited unexpectedly; restart required",
                ) from exc
            return self._read_response(req_id, method)

    def _read_response(self, req_id: int, method: str) -> Any:
        assert self._proc is not None and self._proc.stdout is not None
        deadline = time.monotonic() + self.timeout
        while True:
            if time.monotonic() > deadline:
                raise TransportError(
                    f"timeout waiting for response to {method} (id={req_id})"
                )
            if self._proc.poll() is not None:
                raise ServiceUnavailableError(
                    "AUTH_SERVICE_UNAVAILABLE",
                    "engine process exited unexpectedly; restart required",
                )
            # Blocking readline with a short poll loop is avoided by
            # relying on the OS pipe buffer + timeout check above; use
            # select-free readline in a thread-safe way: readline blocks,
            # so run it with a deadline via a helper thread.
            line = self._readline_with_timeout(deadline)
            if line is None:
                raise TransportError(
                    f"timeout waiting for response to {method} (id={req_id})"
                )
            if not line.strip():
                continue
            try:
                resp = json.loads(line)
            except json.JSONDecodeError as exc:
                raise TransportError(f"engine returned malformed JSON: {exc}") from exc
            if not isinstance(resp, dict) or resp.get("id") != req_id:
                # Out-of-order / notification lines are ignored; the
                # engine speaks strict request/response, so this should
                # not happen in practice.
                logger.debug("ignoring unmatched engine line for %s", method)
                continue
            logger.debug("<- %s id=%s", method, req_id)
            if "error" in resp and resp["error"] is not None:
                err = resp["error"]
                raise error_from_api(
                    str(err.get("code", "UNKNOWN")),
                    str(err.get("message", "engine returned a JSON-RPC error")),
                )
            result = resp.get("result")
            return self._unwrap(result, method)

    def _readline_with_timeout(self, deadline: float) -> str | None:
        """Read one line from engine stdout, or None on timeout."""
        assert self._proc is not None and self._proc.stdout is not None
        result: list[str | None] = [None]

        def _read() -> None:
            try:
                result[0] = self._proc.stdout.readline()  # type: ignore[union-attr]
            except Exception:  # noqa: BLE001 - reported as timeout/exit
                result[0] = None

        t = threading.Thread(target=_read, daemon=True)
        t.start()
        remaining = deadline - time.monotonic()
        t.join(timeout=max(0.0, remaining))
        if t.is_alive():
            return None
        line = result[0]
        if line is None or line == "":
            # EOF: engine closed stdout.
            if self._proc.poll() is not None:
                raise ServiceUnavailableError(
                    "AUTH_SERVICE_UNAVAILABLE",
                    "engine process exited unexpectedly; restart required",
                )
            return None
        return line

    @staticmethod
    def _unwrap(result: Any, method: str) -> Any:
        """Unwrap the v1 ApiResult envelope; raise on ``ok: false``.

        Tolerates a bare (non-envelope) result for forward compatibility,
        but the contract requires the envelope.
        """
        if isinstance(result, dict) and "ok" in result:
            if result.get("ok") is True:
                return result.get("data")
            err = result.get("error") or {}
            raise error_from_api(
                str(err.get("code", "UNKNOWN")),
                str(err.get("message", f"{method} failed")),
            )
        return result

    # -- helpers -------------------------------------------------------

    @staticmethod
    def _with_session(session_id: str, extra: dict[str, Any] | None = None) -> dict[str, Any]:
        if not session_id:
            raise ValueError("session_id is required (never pass an empty session id)")
        params: dict[str, Any] = {"sessionId": session_id}
        if extra:
            params.update(extra)
        return params

    @staticmethod
    def _as_list(data: Any, item: Callable[[dict[str, Any]], T]) -> list[T]:
        if data is None:
            return []
        if not isinstance(data, list):
            raise TransportError("engine returned a non-list where a list was expected")
        return [item(dict(x)) for x in data]

    # -- app / health (no session for status & ping) --------------------

    def ping(self) -> bool:
        """``app.ping`` — liveness check. Returns True when the engine
        answers; raises TransportError / ServiceUnavailableError otherwise."""
        self._call("app.ping")
        return True

    def app_status(self) -> AppStatus:
        """``app.getStatus`` — no session required. Engine-enforced
        permission: none (public status)."""
        return AppStatus.from_dict(dict(self._call("app.getStatus")))

    def list_health(self, session_id: str) -> list[HealthEntry]:
        """``health.list`` — service health. Permission: authenticated
        session (engine-enforced); secret storage reports ``degraded``
        when the key-file fallback is in use — never trust ``running``
        for secrets in that case."""
        return self._as_list(
            self._call("health.list", self._with_session(session_id)),
            HealthEntry.from_dict,
        )

    # -- auth ----------------------------------------------------------

    def setup_first_admin(
        self, username: str, password: str, enable_mfa: bool = False
    ) -> FirstAdminResponse:
        """``auth.setupFirstAdmin`` — creates the first admin, once,
        only when the DB has no users (engine enforces; afterwards it
        fails). Recovery codes are returned ONCE — store them securely
        and never log them. No session required."""
        return FirstAdminResponse.from_dict(
            dict(
                self._call(
                    "auth.setupFirstAdmin",
                    {"username": username, "password": password, "enableMfa": enable_mfa},
                )
            )
        )

    def login(self, username: str, password: str) -> LoginResponse:
        """``auth.login`` — returns a completed session, or a pending
        session when MFA is required (``mfa_required=True``,
        ``pending_session_id`` set). On wrong credentials the engine
        returns the same generic error for unknown users as for a wrong
        password. No session required."""
        return LoginResponse.from_dict(
            dict(self._call("auth.login", {"username": username, "password": password}))
        )

    def mfa_challenge(
        self, pending_session_id: str, code: str, method: str = "totp"
    ) -> LoginResponse:
        """``auth.mfaChallenge`` — completes a pending login. Takes the
        ``pendingSessionId`` from :meth:`login` (never ``""``) and a
        6-digit TOTP code (``method="totp"``) or a single-use recovery
        code (``method="recovery-code"``). Returns the completed session."""
        if not pending_session_id:
            raise ValueError("pending_session_id is required (never pass an empty id)")
        if method not in ("totp", "recovery-code"):
            raise ValueError("method must be 'totp' or 'recovery-code'")
        return LoginResponse.from_dict(
            dict(
                self._call(
                    "auth.mfaChallenge",
                    {"sessionId": pending_session_id, "code": code, "method": method},
                )
            )
        )

    def logout(self, session_id: str) -> None:
        """``auth.logout`` — revokes the session (engine-side). The
        caller must also drop its in-memory copy of the session id."""
        self._call("auth.logout", self._with_session(session_id))

    # -- users / sessions (read surface; writes are engine-gated) ------

    def list_users(self, session_id: str) -> list[UserSummary]:
        """``users.list`` — read-only. Permission: authenticated session
        with read access (engine-enforced; ``user:admin`` is required
        only for create/update/suspend — not implemented in this skeleton)."""
        return self._as_list(
            self._call("users.list", self._with_session(session_id)),
            UserSummary.from_dict,
        )

    def get_user(self, session_id: str, username: str) -> UserSummary | None:
        """Client-side lookup over ``users.list`` — there is no separate
        ``users.get`` method in the v1 contract, so no new RPC method is
        invented here. Returns None when the user does not exist."""
        for user in self.list_users(session_id):
            if user.username == username:
                return user
        return None

    def list_sessions(self, session_id: str) -> list[SessionInfo]:
        """``sessions.list`` — read-only. Permission: authenticated
        session (engine-enforced)."""
        return self._as_list(
            self._call("sessions.list", self._with_session(session_id)),
            SessionInfo.from_dict,
        )

    # -- policies ------------------------------------------------------

    def get_auth_policy(self, session_id: str) -> AuthPolicy:
        """``policies.getAuth`` — read the password / lockout / MFA /
        session policy. Permission: engine-enforced (``policy:admin``
        for writes; read per engine policy)."""
        return AuthPolicy.from_dict(
            dict(self._call("policies.getAuth", self._with_session(session_id)))
        )

    def list_aaa_policies(self, session_id: str) -> list[AaaPolicy]:
        """``aaa.policies.list`` — vendor-neutral AAA intent policies.
        Read-only in this skeleton; create/update are engine-gated
        (``policy:admin``) and not exposed here."""
        return self._as_list(
            self._call("aaa.policies.list", self._with_session(session_id)),
            AaaPolicy.from_dict,
        )

    # -- intent validation (client-side only) --------------------------

    def validate_intent(self, intent: dict[str, Any]) -> IntentValidationResult:
        """Client-side shape check only — see validation.py. The engine
        remains the authority; a valid result here grants nothing."""
        return validate_aaa_intent(intent)

    # -- approvals -----------------------------------------------------

    def request_approval(
        self, session_id: str, intent: dict[str, Any], reason: str
    ) -> Approval:
        """``aaa.approvals.request`` — request approval to apply an AAA
        intent. Permission: ``aaa.apply:request`` (engine-enforced).
        The intent is shape-checked client-side first; the engine still
        validates, authorises, and audits the request. Self-approval is
        refused by the engine, not by this SDK."""
        validate_aaa_intent(intent).raise_if_invalid()
        return Approval.from_dict(
            dict(
                self._call(
                    "aaa.approvals.request",
                    self._with_session(
                        session_id, {"intent": intent, "reason": reason}
                    ),
                )
            )
        )

    def list_approvals(self, session_id: str) -> list[Approval]:
        """``aaa.approvals.list`` — read-only. Permission: authenticated
        session with read access (engine-enforced)."""
        return self._as_list(
            self._call("aaa.approvals.list", self._with_session(session_id)),
            Approval.from_dict,
        )

    # -- audit ---------------------------------------------------------

    def list_audit(
        self,
        session_id: str,
        *,
        actor: str | None = None,
        action: str | None = None,
        from_: str | None = None,
        to: str | None = None,
    ) -> list[AuditEvent]:
        """``audit.list`` — append-only, hash-chained audit records.
        Permission: ``audit:read`` (engine-enforced). Filters are
        passed through to the engine; no audit record ever contains a
        secret. ``from_``/``to`` are ISO timestamps."""
        params: dict[str, Any] = {}
        if actor is not None:
            params["actor"] = actor
        if action is not None:
            params["action"] = action
        if from_ is not None:
            params["from"] = from_
        if to is not None:
            params["to"] = to
        return self._as_list(
            self._call("audit.list", self._with_session(session_id, params)),
            AuditEvent.from_dict,
        )

    def verify_audit_chain(self, session_id: str) -> bool:
        """``audit.verifyChain`` — verifies the hash chain. Returns
        True when the chain is intact; the engine reports a failure as
        an error / false result, which the caller must treat as a
        security event, not a routine failure."""
        data = self._call("audit.verifyChain", self._with_session(session_id))
        if isinstance(data, dict):
            return bool(data.get("valid", data.get("ok", False)))
        return bool(data)

    # -- TACACS+ / RADIUS (read surface; config is engine-gated) ------

    def get_tacacs_config(self, session_id: str) -> dict[str, Any]:
        """``aaa.tacacs.getConfig`` — read-only config. Protocol-server
        capability is NOT implemented in Phase C (see contract §TACACS+/
        RADIUS scope): the engine reports it as not-implemented; this
        SDK never presents it as running."""
        return dict(self._call("aaa.tacacs.getConfig", self._with_session(session_id)))

    def list_tacacs_clients(self, session_id: str) -> list[TacacsClient]:
        """``aaa.tacacs.listClients`` — read-only client registry."""
        return self._as_list(
            self._call("aaa.tacacs.listClients", self._with_session(session_id)),
            TacacsClient.from_dict,
        )

    def list_tacacs_accounting(self, session_id: str) -> list[AccountingRecord]:
        """``aaa.tacacs.listAccounting`` — read-only accounting records."""
        return self._as_list(
            self._call("aaa.tacacs.listAccounting", self._with_session(session_id)),
            AccountingRecord.from_dict,
        )

    def get_radius_config(self, session_id: str) -> dict[str, Any]:
        """``aaa.radius.getConfig`` — read-only config (same
        not-implemented protocol-server caveat as TACACS+)."""
        return dict(self._call("aaa.radius.getConfig", self._with_session(session_id)))

    def list_radius_clients(self, session_id: str) -> list[RadiusClient]:
        """``aaa.radius.listClients`` — read-only client registry."""
        return self._as_list(
            self._call("aaa.radius.listClients", self._with_session(session_id)),
            RadiusClient.from_dict,
        )

    def list_radius_accounting(self, session_id: str) -> list[AccountingRecord]:
        """``aaa.radius.listAccounting`` — read-only accounting records."""
        return self._as_list(
            self._call("aaa.radius.listAccounting", self._with_session(session_id)),
            AccountingRecord.from_dict,
        )

    def list_accounting(self, session_id: str) -> list[AccountingRecord]:
        """``aaa.accounting.list`` — read-only combined accounting records."""
        return self._as_list(
            self._call("aaa.accounting.list", self._with_session(session_id)),
            AccountingRecord.from_dict,
        )
