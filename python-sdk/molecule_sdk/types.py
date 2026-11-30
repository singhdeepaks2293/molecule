"""Typed data shapes for the Molecule SDK (apiVersion 1).

Field names mirror ``src/shared/ipc.ts`` and ``docs/phase-c-contract.md``.
All ``from_dict`` constructors are tolerant of extra engine fields
(additive extension) and of missing optional fields (``None`` default),
but they never invent a value the engine did not return.
"""

from __future__ import annotations

from dataclasses import dataclass, field
from typing import Any, Generic, Literal, TypeVar

T = TypeVar("T")


@dataclass(frozen=True)
class ApiResult(Generic[T]):
    """The v1 envelope every engine reply carries."""

    api_version: str
    ok: bool
    data: T | None = None
    error_code: str | None = None
    error_message: str | None = None


@dataclass(frozen=True)
class AppStatus:
    api_version: str
    app_version: str
    instance_id: str
    backend_available: bool
    first_admin_required: bool
    design_preview: bool

    @classmethod
    def from_dict(cls, d: dict[str, Any]) -> AppStatus:
        return cls(
            api_version=str(d.get("apiVersion", "1")),
            app_version=str(d.get("appVersion", "")),
            instance_id=str(d.get("instanceId", "")),
            backend_available=bool(d.get("backendAvailable", False)),
            first_admin_required=bool(d.get("firstAdminRequired", False)),
            design_preview=bool(d.get("designPreview", False)),
        )


@dataclass(frozen=True)
class LoginResponse:
    """Result of ``auth.login`` / ``auth.mfaChallenge``.

    Exactly one of ``session_id`` / ``pending_session_id`` is set:
    ``pending_session_id`` + ``mfa_required=True`` means MFA is still
    outstanding — pass the pending id (never ``""``) to
    :meth:`MoleculeClient.mfa_challenge`. This fixes the Phase A/B gap
    where the renderer had no pending-session handoff.
    """

    session_id: str | None
    pending_session_id: str | None
    username: str
    display_name: str
    roles: list[str]
    permissions: list[str] = field(default_factory=list)
    mfa_required: bool = False

    @classmethod
    def from_dict(cls, d: dict[str, Any]) -> LoginResponse:
        session_id = d.get("sessionId") or None
        pending = d.get("pendingSessionId") or None
        return cls(
            session_id=session_id,
            pending_session_id=pending,
            username=str(d.get("username", "")),
            display_name=str(d.get("displayName", "")),
            roles=list(d.get("roles") or []),
            permissions=list(d.get("permissions") or []),
            mfa_required=bool(d.get("mfaRequired", pending is not None)),
        )

    @property
    def is_complete(self) -> bool:
        """True when login is fully authenticated (usable session)."""
        return self.session_id is not None


@dataclass(frozen=True)
class FirstAdminResponse:
    username: str
    # Recovery codes are returned ONCE, at creation, and never again.
    # The SDK stores them in this object only; it never logs them.
    recovery_codes: list[str] = field(default_factory=list)

    @classmethod
    def from_dict(cls, d: dict[str, Any]) -> FirstAdminResponse:
        return cls(
            username=str(d.get("username", "")),
            recovery_codes=list(d.get("recoveryCodes") or []),
        )


@dataclass(frozen=True)
class UserSummary:
    username: str
    display_name: str
    roles: list[str] = field(default_factory=list)
    status: str = "active"
    mfa_enabled: bool = False
    last_login_at: str | None = None
    created_at: str = ""

    @classmethod
    def from_dict(cls, d: dict[str, Any]) -> UserSummary:
        return cls(
            username=str(d.get("username", "")),
            display_name=str(d.get("displayName", "")),
            roles=list(d.get("roles") or []),
            status=str(d.get("status", "active")),
            mfa_enabled=bool(d.get("mfaEnabled", False)),
            last_login_at=d.get("lastLoginAt"),
            created_at=str(d.get("createdAt", "")),
        )


@dataclass(frozen=True)
class SessionInfo:
    id: str
    username: str
    created_at: str = ""
    last_activity_at: str = ""
    expires_at: str = ""
    auth_method: str = ""
    mfa_verified: bool = False
    state: str = "active"

    @classmethod
    def from_dict(cls, d: dict[str, Any]) -> SessionInfo:
        return cls(
            id=str(d.get("id", "")),
            username=str(d.get("username", "")),
            created_at=str(d.get("createdAt", "")),
            last_activity_at=str(d.get("lastActivityAt", "")),
            expires_at=str(d.get("expiresAt", "")),
            auth_method=str(d.get("authMethod", "")),
            mfa_verified=bool(d.get("mfaVerified", False)),
            state=str(d.get("state", "active")),
        )


@dataclass(frozen=True)
class HealthEntry:
    service: str
    state: str  # running | stopped | degraded | unavailable | not-configured
    detail: str = ""
    last_checked_at: str | None = None

    @classmethod
    def from_dict(cls, d: dict[str, Any]) -> HealthEntry:
        return cls(
            service=str(d.get("service", "")),
            state=str(d.get("state", "")),
            detail=str(d.get("detail", "")),
            last_checked_at=d.get("lastCheckedAt"),
        )


@dataclass(frozen=True)
class AuditEvent:
    id: str
    actor: str
    action: str
    resource: str = ""
    timestamp: str = ""
    result: str = ""
    reason: str | None = None

    @classmethod
    def from_dict(cls, d: dict[str, Any]) -> AuditEvent:
        return cls(
            id=str(d.get("id", "")),
            actor=str(d.get("actor", "")),
            action=str(d.get("action", "")),
            resource=str(d.get("resource", "")),
            timestamp=str(d.get("timestamp", "")),
            result=str(d.get("result", "")),
            reason=d.get("reason"),
        )


@dataclass(frozen=True)
class AuthPolicy:
    """Auth policy as returned by ``policies.getAuth`` (engine-shaped)."""

    raw: dict[str, Any] = field(default_factory=dict)

    @classmethod
    def from_dict(cls, d: dict[str, Any]) -> AuthPolicy:
        return cls(raw=dict(d))


@dataclass(frozen=True)
class AaaPolicy:
    id: str
    name: str
    raw: dict[str, Any] = field(default_factory=dict)

    @classmethod
    def from_dict(cls, d: dict[str, Any]) -> AaaPolicy:
        return cls(
            id=str(d.get("id", "")),
            name=str(d.get("name", "")),
            raw=dict(d),
        )


@dataclass(frozen=True)
class Approval:
    id: str
    state: str = ""
    raw: dict[str, Any] = field(default_factory=dict)

    @classmethod
    def from_dict(cls, d: dict[str, Any]) -> Approval:
        return cls(
            id=str(d.get("id", "")),
            state=str(d.get("state", d.get("status", ""))),
            raw=dict(d),
        )


@dataclass(frozen=True)
class TacacsClient:
    id: str
    name: str = ""
    address: str = ""
    raw: dict[str, Any] = field(default_factory=dict)

    @classmethod
    def from_dict(cls, d: dict[str, Any]) -> TacacsClient:
        return cls(
            id=str(d.get("id", "")),
            name=str(d.get("name", "")),
            address=str(d.get("address", d.get("host", ""))),
            raw=dict(d),
        )


@dataclass(frozen=True)
class RadiusClient:
    id: str
    name: str = ""
    address: str = ""
    raw: dict[str, Any] = field(default_factory=dict)

    @classmethod
    def from_dict(cls, d: dict[str, Any]) -> RadiusClient:
        return cls(
            id=str(d.get("id", "")),
            name=str(d.get("name", "")),
            address=str(d.get("address", d.get("host", ""))),
            raw=dict(d),
        )


@dataclass(frozen=True)
class AccountingRecord:
    id: str
    raw: dict[str, Any] = field(default_factory=dict)

    @classmethod
    def from_dict(cls, d: dict[str, Any]) -> AccountingRecord:
        return cls(id=str(d.get("id", "")), raw=dict(d))
