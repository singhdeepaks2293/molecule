"""Typed errors for the Molecule SDK.

Every engine ``ApiResult`` error (``{apiVersion: "1", ok: false,
error: {code, message}}``) is surfaced as a typed exception so callers
can branch on the failure kind instead of string-matching.

Security rule: exception messages are the engine's user-safe message
verbatim. This module never adds secrets, passwords, codes, tokens, or
stack traces to a message, and callers must not wrap a secret into one.
"""

from __future__ import annotations


class MoleculeError(Exception):
    """Base class for all SDK errors. ``code`` is the engine ErrorCode."""

    def __init__(self, code: str, message: str) -> None:
        super().__init__(f"{code}: {message}")
        self.code = code
        self.message = message


class TransportError(MoleculeError):
    """The engine process / stdio transport failed (not an engine reply).

    Covers: engine not found, start timeout, unexpected exit, malformed
    NDJSON line, response timeout, shutdown failure.
    """

    def __init__(self, message: str) -> None:
        super().__init__("TRANSPORT_ERROR", message)


class AuthError(MoleculeError):
    """Base class for authentication / session errors."""


class InvalidCredentialsError(AuthError):
    """Wrong username or password (engine deliberately does not say which)."""


class AccountLockedError(AuthError):
    """Account locked after repeated failed logins (default: 5 -> 15 min)."""


class AccountDisabledError(AuthError):
    """Account is suspended / disabled."""


class MfaRequiredError(AuthError):
    """Login succeeded but MFA is required; complete via mfa_challenge().

    Carries the pending session id (not a secret to the caller who just
    authenticated, but still never log it).
    """

    def __init__(self, message: str, pending_session_id: str) -> None:
        super().__init__("MFA_REQUIRED", message)
        self.pending_session_id = pending_session_id


class MfaInvalidError(AuthError):
    """TOTP / recovery code rejected."""


class SessionExpiredError(AuthError):
    """Session expired, revoked, or unknown — log in again."""


class PasswordChangeRequiredError(AuthError):
    """Engine requires a password change before the session is usable."""


class FirstAdminRequiredError(AuthError):
    """No users exist yet; call setup_first_admin() first."""


class PermissionDeniedError(MoleculeError):
    """The caller's session lacks the permission the engine requires.

    The SDK never retries with different credentials and never works
    around this — the engine is the authority.
    """


class NotConfiguredError(MoleculeError):
    """The requested service / feature is not configured."""


class ValidationError(MoleculeError):
    """Engine (or client-side intent check) rejected the request shape.

    For client-side intent validation see molecule_sdk.validation.
    """


class ServiceUnavailableError(MoleculeError):
    """Engine unavailable (AUTH_SERVICE_UNAVAILABLE) — offer a restart,
    never fake a successful auth."""


#: Engine ErrorCode -> exception class. Unknown codes map to MoleculeError.
_ERROR_MAP: dict[str, type[MoleculeError]] = {
    "AUTH_SERVICE_UNAVAILABLE": ServiceUnavailableError,
    "INVALID_CREDENTIALS": InvalidCredentialsError,
    "ACCOUNT_LOCKED": AccountLockedError,
    "ACCOUNT_DISABLED": AccountDisabledError,
    "MFA_REQUIRED": MfaRequiredError,
    "MFA_INVALID": MfaInvalidError,
    "SESSION_EXPIRED": SessionExpiredError,
    "PASSWORD_CHANGE_REQUIRED": PasswordChangeRequiredError,
    "FIRST_ADMIN_REQUIRED": FirstAdminRequiredError,
    "NOT_CONFIGURED": NotConfiguredError,
    "PERMISSION_DENIED": PermissionDeniedError,
    "VALIDATION_FAILED": ValidationError,
    "UNKNOWN": MoleculeError,
}


def error_from_api(code: str, message: str) -> MoleculeError:
    """Build the typed exception for an engine ApiError (code, message)."""
    cls = _ERROR_MAP.get(code, MoleculeError)
    if cls is MfaRequiredError:
        # No pending session id is carried in the ApiError envelope; the
        # MFA flow returns it in LoginResponse.pendingSessionId instead.
        return MfaRequiredError(message, pending_session_id="")
    return cls(code, message)
