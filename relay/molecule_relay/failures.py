"""Failure mapping: driver exceptions -> worker failure codes (Relay Design §9).

VERIFIED against the real netmiko 4.8.0 source (sdist read 2026-12-02,
``netmiko/exceptions.py`` + ``netmiko/base_connection.py`` + the
nornir-netmiko 1.0.1 / paramiko 5.1.0 sdists). See relay/README.md §D10
for the full verification table. Do NOT copy class names from the
design doc unverified — the design doc's §9 table was explicitly
NOT VERIFIED; this module is the verified record.

Rules (Relay Design §9):
- The worker reports the driver error CODE + a short detail; Core maps
  the code to the failure kind and re-maps authoritatively. The worker
  also includes its own best-effort ``failureKind`` in the per-target
  result; Core ignores it on that field and re-maps from the code.
- A driver exception matching NO row maps to ``WORKER_ERROR`` /
  ``protocol-response`` — never silently to ``connectivity``, never to
  a success.
- Exactly these seven codes are emitted (the engine worker's table
  must match this set):

    NETMIKO_TIMEOUT, NETMIKO_AUTH_FAILED, NETMIKO_SSH_FAILED,
    TRANSPORT_FAILED (tcp-cli/eapi socket/HTTP failure — never
    reported as SSH), HOST_KEY_MISMATCH, COMMAND_REJECTED,
    STATE_MISMATCH, WORKER_ERROR

Mapping is by exception class NAME (walked up the MRO), not by
importing netmiko at module load: the mapping must work — and be
testable — when the driver libraries are not installed, and a
renamed upstream class degrades to WORKER_ERROR rather than a crash.
"""

from __future__ import annotations

import re
from typing import Optional

# Worker failure codes (the full set; Core maps code -> failure kind).
CODES = (
    "NETMIKO_TIMEOUT",
    "NETMIKO_AUTH_FAILED",
    "NETMIKO_SSH_FAILED",
    "TRANSPORT_FAILED",
    "HOST_KEY_MISMATCH",
    "COMMAND_REJECTED",
    "STATE_MISMATCH",
    "WORKER_ERROR",
)

# Core-side kind per code (Relay Design §9; the worker's copy is
# advisory — Core re-maps authoritatively from the code).
CORE_KIND_BY_CODE = {
    "NETMIKO_TIMEOUT": "protocol-response",  # mid-command; connect-phase maps below
    "NETMIKO_AUTH_FAILED": "authentication",
    "NETMIKO_SSH_FAILED": "connectivity",
    "TRANSPORT_FAILED": "connectivity",
    "HOST_KEY_MISMATCH": "connectivity",
    "COMMAND_REJECTED": "command-acceptance",
    "STATE_MISMATCH": "resulting-state",
    "WORKER_ERROR": "protocol-response",
}

# Verified netmiko 4.8.0 exception class name -> (code, kind).
# Verified 2026-12-02 from the 4.8.0 sdist:
# - NetmikoAuthenticationException: netmiko/exceptions.py, subclass of
#   paramiko AuthenticationException.
# - NetmikoTimeoutException (+ alias NetMikoTimeoutException):
#   exceptions.py, subclass of paramiko SSHException; raised on
#   connect/session timeouts (base_connection.py:543, 1175, 1198,
#   1206, 1264). NOTE: it is the CONNECT/session timeout, not the
#   per-command read timeout.
# - ReadTimeout: exceptions.py, subclass of ReadException (itself a
#   NetmikoBaseException); raised when a pattern is not seen within
#   read_timeout (base_connection.py:764, 841, 1846). There is NO class
#   named NetmikoReadTimeoutException in 4.8.0 — the design doc's
#   "read-timeout exception" is this class.
# - ConfigInvalidException: exceptions.py, subclass of
#   NetmikoBaseException; raised by send_config_set when the device
#   rejects a config line (base_connection.py:2350, 2378). Step 16
#   sends no config, so this fires only if a driver path reuses it.
# - ConnectionException: exceptions.py, generic connection failure.
# - NetmikoParsingException: exceptions.py, subclass of ReadException.
# - SSHException: paramiko.ssh_exception.SSHException (netmiko has no
#   Netmiko-specific SSH exception class; NetmikoTimeoutException
#   subclasses it). Paramiko's RejectPolicy raises SSHException
#   ("Server ... not found in known_hosts", client.py:825-840).
# - enable()/privilege-escalation failure: NO dedicated exception
#   class exists in 4.8.0. BaseConnection.enable() raises plain
#   ValueError("Failed to enter enable mode...") (base_connection.py
#   ~2063-2097) and converts NetmikoTimeoutException to ValueError.
#   STATE_MISMATCH is therefore detected by message, not by class
#   (see ENABLE_FAILURE_RE).
EXCEPTION_CODE_MAP: dict[str, tuple[str, str]] = {
    "NetmikoAuthenticationException": ("NETMIKO_AUTH_FAILED", "authentication"),
    "NetMikoAuthenticationException": ("NETMIKO_AUTH_FAILED", "authentication"),
    "AuthenticationException": ("NETMIKO_AUTH_FAILED", "authentication"),
    "NetmikoTimeoutException": ("NETMIKO_TIMEOUT", "connectivity"),
    "NetMikoTimeoutException": ("NETMIKO_TIMEOUT", "connectivity"),
    "ReadTimeout": ("NETMIKO_TIMEOUT", "protocol-response"),
    "ReadException": ("NETMIKO_TIMEOUT", "protocol-response"),
    "ConfigInvalidException": ("COMMAND_REJECTED", "command-acceptance"),
    "ConnectionException": ("NETMIKO_SSH_FAILED", "connectivity"),
    "NetmikoParsingException": ("WORKER_ERROR", "protocol-response"),
    "NetmikoBaseException": ("WORKER_ERROR", "protocol-response"),
    "SSHException": ("NETMIKO_SSH_FAILED", "connectivity"),
    "BadHostKeyException": ("HOST_KEY_MISMATCH", "connectivity"),
}

# NetmikoTimeoutException means different kinds by phase: a connect
# timeout is connectivity; the same class raised mid-command is a
# protocol-response (device stopped responding; state UNKNOWN).
CONNECT_PHASE_TIMEOUT_KIND = "connectivity"
COMMAND_PHASE_TIMEOUT_KIND = "protocol-response"

# enable() failure has no exception class in netmiko 4.8.0 — it is a
# plain ValueError with this message (base_connection.py enable()).
ENABLE_FAILURE_RE = re.compile(r"Failed to enter enable mode", re.IGNORECASE)

# send_command() does NOT raise when a device rejects a command — the
# rejection is inline in the output. These patterns detect it.
COMMAND_REJECTED_PATTERNS: list[tuple[str, "re.Pattern[str]"]] = [
    ("invalid-input", re.compile(r"% Invalid input", re.IGNORECASE)),
    ("unknown-command", re.compile(r"% Unknown command", re.IGNORECASE)),
    ("incomplete-command", re.compile(r"% Incomplete command", re.IGNORECASE)),
    ("ambiguous-command", re.compile(r"% Ambiguous command", re.IGNORECASE)),
    ("invalid-command", re.compile(r"% Invalid command", re.IGNORECASE)),
    # FortiOS / Drones DRN-FGT rejection shapes (issue #17, plan §10;
    # verified against the live Drones output 2026-12-03/04 — e.g.
    # `show inventory` -> "command parse error before 'inventory'\n
    # Command fail. Return code -61"; bare `execute backup config
    # flash` (no filename) -> parse error before 'flash'). All map to
    # COMMAND_REJECTED / command-acceptance (the seven-code set does
    # not change). Deliberately NOT mapped: a bare `Command fail.
    # Return code -N` with no recognised prefix (e.g. the datasource
    # -3 shape) — an unknown variant falls to a generic failure, never
    # auto-COMMAND_REJECTED (review verify-during item).
    ("fortios-parse-error", re.compile(r"command parse error before", re.IGNORECASE)),
    ("fortios-value-error", re.compile(r"value parse error before", re.IGNORECASE)),
    ("fortios-command-fail", re.compile(r"Command fail\. Return code -61")),
    ("fortios-not-available", re.compile(r"Command fail\. .* is not available on this lab device\.")),
    ("fortios-not-implemented", re.compile(r"Command fail\. Not implemented in this build:")),
]


def detect_command_rejection(output: str) -> Optional[str]:
    """Return the rejection pattern name if device output rejects a command."""
    for name, pattern in COMMAND_REJECTED_PATTERNS:
        if pattern.search(output):
            return name
    return None


def map_exception(exc: BaseException, phase: str = "command") -> tuple[str, str, str]:
    """Map a driver exception to (failureCode, failureKind, shortDetail).

    ``phase`` is ``"connect"`` or ``"command"``; it only changes the
    kind for NetmikoTimeoutException (connectivity vs protocol-response).
    The detail is short, code-only text — never the driver's message
    verbatim (driver messages can contain device output/hostnames).
    Class lookup walks the MRO by name so subclasses map through
    their parents, and unknown exceptions fall through to WORKER_ERROR.
    """
    cls_names: list[str] = [c.__name__ for c in type(exc).__mro__]
    code: Optional[str] = None
    kind: Optional[str] = None
    for name in cls_names:
        if name in EXCEPTION_CODE_MAP:
            code, kind = EXCEPTION_CODE_MAP[name]
            break
    if code is None:
        # enable() privilege-escalation failure: plain ValueError with
        # the "Failed to enter enable mode" message (no dedicated class).
        if isinstance(exc, ValueError) and ENABLE_FAILURE_RE.search(str(exc)):
            return ("STATE_MISMATCH", "resulting-state", "enable-mode-failed")
        # Transport-level socket errors during connect are connectivity.
        if phase == "connect" and isinstance(exc, OSError):
            return ("NETMIKO_SSH_FAILED", "connectivity", "transport-error")
        return ("WORKER_ERROR", "protocol-response", "unmapped-driver-error")
    if code == "NETMIKO_TIMEOUT":
        kind = CONNECT_PHASE_TIMEOUT_KIND if phase == "connect" else COMMAND_PHASE_TIMEOUT_KIND
    # Short, code-only detail: the class name, never the message text.
    detail = cls_names[0]
    return (code, kind or "protocol-response", detail)
