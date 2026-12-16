"""Secret redaction (Relay Design §8).

Layered controls:
1. Every library logger (nornir, netmiko, paramiko, ntc-templates,
   textfsm, scp) is set to CRITICAL at startup — effectively off.
2. ALL Python logging is routed through a single handler that scrubs
   each record against the secret patterns + an exact match against
   the current job's credential value before writing to stderr.
   Nothing is ever logged to stdout.
3. Every result and every evidence artifact is secret-scanned before
   it leaves the worker; a hit replaces the span with ``[REDACTED]``
   and is recorded in the result's ``redactionLog``.

The scan patterns cover the shapes Relay Design §8 names: password /
secret / key / token assignments, PEM private-key blocks, SNMP
community strings, enable secrets, and ``username ... password``
assignments. Exact-match scanning uses the job's credential value
(the worker knows the credential it was given).
"""

from __future__ import annotations

import logging
import re
import sys
from typing import Any, Iterable, Optional, TextIO

REDACTED = "[REDACTED]"

# (pattern name, compiled regex). Order matters: the first matching
# pattern name is recorded per span, AND scrubbing applies patterns
# in list order — a FortiOS span must be matched by the FortiOS
# pattern BEFORE the generic assignment patterns see it (below).
SECRET_PATTERNS: list[tuple[str, "re.Pattern[str]"]] = [
    (
        "fortios-set-secret",
        # FortiOS config form: "set <key> [ENC] <value>". The value
        # may carry a TYPE TOKEN (ENC) between the key and the secret,
        # which the generic password/secret-assignment patterns match
        # as the value and leave the hash visible — verified on the
        # real Drones config: `set password ENC sha256$drones$…`
        # kept the hash (issue #17, plan §6, review finding 1). This
        # FortiOS-anchored pattern runs FIRST so the whole span — key
        # + optional type token + value — is replaced. Keys (plan §6):
        # password, secret (RADIUS/TACACS+ shared secrets under
        # `config user radius` / `config user tacacs+`), preshared-key
        # / psksecret, private-key, community (SNMP), auth-password /
        # priv-password (SNMPv3), key (IPsec / misc). A benign line
        # such as `set force-password-change disable` does not match
        # (the key must follow `set ` immediately, then whitespace +
        # a value). The generic one-token gap is NOT fixed here: the
        # same class of gap is pre-existing for EOS (`secret sha512
        # <hash>`) and belongs to its own issue — see the #17 handoff.
        re.compile(
            r"(?i)\bset\s+(password|secret|preshared-key|psksecret|private-key|community|auth-password|priv-password|key)(\s+\S+)?\s+\S+"
        ),
    ),
    (
        "pem-private-key",
        re.compile(
            r"-----BEGIN [A-Z0-9 ]*PRIVATE KEY-----.*?-----END [A-Z0-9 ]*PRIVATE KEY-----",
            re.DOTALL,
        ),
    ),
    (
        "enable-secret",
        # IOS forms: "enable secret <hash>", "enable secret 5 <hash>",
        # "enable password <value>".
        re.compile(r"(?i)enable\s+(secret|password)(\s+(?:\d+|sha(?:1|256|512)|md5|enc))?\s+\S+"),
    ),
    (
        "username-password",
        # IOS forms: "username <name> password <value>",
        # "username <name> secret 5 <hash>".
        re.compile(r"(?i)username\s+\S+(?:\s+(?:privilege\s+\d+|role\s+\S+))*\s+(password|secret)(\s+(?:\d+|sha(?:1|256|512)|md5|enc))?\s+\S+"),
    ),
    (
        "snmp-community",
        re.compile(r"(?i)snmp-server\s+community\s+\S+"),
    ),
    (
        "password-assignment",
        # Assignment forms ("password=...", "password: ...") AND the
        # IOS space form ("password <value>", "password 7 <hash>").
        # The separator between the keyword and the value is REQUIRED
        # (one of whitespace, "=", ":"): without it the pattern ate
        # bare identifiers — the template id "passwords", the config
        # keyword "password-encryption" — which Step 17 puts in result
        # fields (check names, template ids) where redaction corrupts
        # the protocol instead of protecting a secret.
        re.compile(r"(?i)(password|passwd|pwd)[\s=:]+((?:\d+|sha(?:1|256|512)|md5|enc)\s+)?\S+"),
    ),
    (
        "secret-assignment",
        # Same separator rule as password-assignment: a bare word
        # such as the check name "all-secrets-type-6-or-9" must survive.
        re.compile(r"(?i)(secret|api[_-]?key|apikey|token|auth[_-]?token)[\s=:]+((?:\d+|sha(?:1|256|512)|md5|enc)\s+)?\S+"),
    ),
    (
        "key-assignment",
        re.compile(r"(?i)\b(private[_-]?key|secret[_-]?key)[\s=:]+(\d+\s+)?\S+"),
    ),
]

# Library loggers that must be silenced at startup (Relay Design §8.2).
LIBRARY_LOGGERS = (
    "nornir",
    "netmiko",
    "paramiko",
    "ntc_templates",
    "textfsm",
    "scp",
    "napalm",
    "ncclient",
)


class SecretRegistry:
    """Holds the exact secret values the current job must never emit.

    The worker sets the job credential at job start and clears it at
    job end. Only the password value is registered (a username is not
    a secret — Device Model §5 stores it in the clear for audit).
    """

    def __init__(self) -> None:
        self._secrets: list[str] = []

    def set_secrets(self, secrets: Iterable[str]) -> None:
        self._secrets = [s for s in secrets if isinstance(s, str) and len(s) >= 4]

    def clear(self) -> None:
        self._secrets = []

    def secrets(self) -> list[str]:
        return list(self._secrets)


# One process-wide registry; the worker owns it.
REGISTRY = SecretRegistry()


def scrub_text(text: str, secrets: Optional[Iterable[str]] = None) -> tuple[str, list[str]]:
    """Scrub secret spans from ``text``.

    Returns ``(scrubbed_text, hit_pattern_names)``. A hit replaces the
    matched span with ``[REDACTED]``; the pattern name (or
    ``exact-credential-match``) is recorded. Exact-match secrets are
    applied first so a credential echoed inside a larger assignment
    is caught even where the assignment pattern would miss it.
    """
    if not isinstance(text, str):
        text = str(text)
    hits: list[str] = []
    out = text
    exact = list(secrets) if secrets is not None else REGISTRY.secrets()
    for secret in exact:
        if secret and secret in out:
            out = out.replace(secret, REDACTED)
            if "exact-credential-match" not in hits:
                hits.append("exact-credential-match")
    for name, pattern in SECRET_PATTERNS:
        if pattern.search(out):
            hits.append(name)
            out = pattern.sub(REDACTED, out)
    return out, hits


def scrub_value(value: Any, secrets: Optional[Iterable[str]] = None) -> tuple[Any, list[str]]:
    """Recursively scrub a JSON-shaped value (dict/list/str).

    Strings are scrubbed with :func:`scrub_text`; containers are
    walked. This is how RESULTS are scanned — never by scrubbing the
    serialized JSON, because a pattern's trailing ``\\S+`` can eat a
    closing quote and corrupt the JSON itself.
    """
    hits: list[str] = []
    if isinstance(value, str):
        scrubbed, found = scrub_text(value, secrets)
        hits.extend(found)
        return scrubbed, hits
    if isinstance(value, dict):
        out: dict[Any, Any] = {}
        for key, item in value.items():
            scrubbed_key, found = scrub_value(key, secrets) if isinstance(key, str) else (key, [])
            hits.extend(found)
            scrubbed_item, found = scrub_value(item, secrets)
            hits.extend(found)
            out[scrubbed_key] = scrubbed_item
        return out, hits
    if isinstance(value, list):
        out_list = []
        for item in value:
            scrubbed_item, found = scrub_value(item, secrets)
            hits.extend(found)
            out_list.append(scrubbed_item)
        return out_list, hits
    return value, hits


def scan_bytes(data: bytes, secrets: Optional[Iterable[str]] = None) -> tuple[bytes, list[str]]:
    """Secret-scan a byte artifact (evidence body). Returns redacted bytes + hits.

    Non-UTF-8 bytes are passed through unchanged (binary artifacts are
    not secret-scanned as text); text artifacts are scanned as UTF-8
    with errors replaced so a scan never fails a job on decode.
    """
    try:
        text = data.decode("utf-8")
    except UnicodeDecodeError:
        return data, []
    scrubbed, hits = scrub_text(text, secrets)
    return scrubbed.encode("utf-8"), hits


class RedactingHandler(logging.Handler):
    """A logging handler that scrubs every record before writing it.

    Writes to stderr only — the worker MUST NOT print anything to
    stdout except protocol messages.
    """

    def __init__(self, stream: Optional[TextIO] = None) -> None:
        super().__init__()
        self.stream = stream if stream is not None else sys.stderr
        self.setFormatter(logging.Formatter("%(asctime)s %(levelname)s %(name)s %(message)s"))

    def emit(self, record: logging.LogRecord) -> None:
        try:
            message = self.format(record)
            scrubbed, _hits = scrub_text(message)
            self.stream.write(scrubbed + "\n")
            self.stream.flush()
        except Exception:
            self.handleError(record)


def setup_logging(stream: Optional[TextIO] = None) -> logging.Logger:
    """Configure the worker's logging: one scrubbing handler, stderr only.

    Sets every library logger to CRITICAL (Relay Design §8.2) and
    routes all Python logging through the single scrubbing handler.
    There is no code path in the worker that logs at DEBUG.
    """
    for name in LIBRARY_LOGGERS:
        logging.getLogger(name).setLevel(logging.CRITICAL)
        logging.getLogger(name).propagate = True
    root = logging.getLogger()
    root.handlers = []
    root.setLevel(logging.INFO)
    root.addHandler(RedactingHandler(stream))
    logger = logging.getLogger("molecule_relay")
    logger.setLevel(logging.INFO)
    logger.propagate = True
    return logger
