"""Molecule Python SDK — Phase C skeleton (apiVersion 1).

Thin, typed client for the ``molecule-engine`` sidecar over stdio NDJSON
JSON-RPC 2.0 (the primary integration path in docs/phase-c-contract.md).

The engine is the sole authority for authentication, authorisation,
policy, accounting and audit. This SDK never reads the engine database
(``molecule.db``) or any secret store directly, never bypasses a
permission / approval / audit rule, and never logs or raises with a
plaintext secret, password, TOTP/recovery code, or session token.

Stdlib only; Python >= 3.12.
"""

from .client import MoleculeClient
from .errors import (
    AccountLockedError,
    AuthError,
    FirstAdminRequiredError,
    InvalidCredentialsError,
    MoleculeError,
    MfaRequiredError,
    NotConfiguredError,
    PermissionDeniedError,
    ServiceUnavailableError,
    SessionExpiredError,
    TransportError,
    ValidationError,
)
from .types import (
    AaaPolicy,
    AccountingRecord,
    ApiResult,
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

__all__ = [
    "MoleculeClient",
    "MoleculeError",
    "TransportError",
    "AuthError",
    "InvalidCredentialsError",
    "AccountLockedError",
    "MfaRequiredError",
    "SessionExpiredError",
    "FirstAdminRequiredError",
    "PermissionDeniedError",
    "NotConfiguredError",
    "ServiceUnavailableError",
    "ValidationError",
    "AppStatus",
    "LoginResponse",
    "FirstAdminResponse",
    "UserSummary",
    "SessionInfo",
    "HealthEntry",
    "AuditEvent",
    "AuthPolicy",
    "AaaPolicy",
    "Approval",
    "TacacsClient",
    "RadiusClient",
    "AccountingRecord",
    "ApiResult",
    "IntentValidationResult",
    "validate_aaa_intent",
]

__version__ = "0.1.0"
