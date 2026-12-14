"""Job envelope validation (Relay Design §3.4) + job-message validation.

The six §3.4 checks run IN ORDER, before any device contact. A failed
check produces a ``rejected`` result with a reason code — no device
contact, no inventory build, no credential use.

Check order:
  1. sig — HMAC-SHA256 over the canonical envelope (sans sig).
  2. expiresAt — against the worker's clock (backstop; Core's expiry
     is authoritative).
  3. nonce — against the in-memory per-process seen set. The nonce is
     recorded as seen only AFTER all six checks pass: a job rejected
     at check 4–6 was never accepted, and Core's one re-dispatch of an
     unaccepted job must not trip replay protection. A replay of an
     ACCEPTED job is rejected here.
  4. relayGroup — must match this worker's group.
  5. capability — must be in this worker's capability set for the
     target's platform.
  6. plan re-validation — Step 16 has no plans: planRef must be null
     (read-only capabilities). A non-null planRef is rejected with
     ``plan-unexpected``; a null planRef records the note ``"no plan"``.
     Step 17 ``precheck.run`` (and verify-loop ``verify.run``, D-V4)
     inverts this: planRef is the pack version id and MUST be
     non-null; a null planRef is rejected with ``plan-required`` and
     the pack version id is recorded in the note.

The job MESSAGE (separate from the envelope) carries the resolved
endpoint, the pipe-only credential, the expected host key, the
allow-list, limits, the evidence dir, and (for config.diff) the
previous backup. A missing field fails the job with failureKind
``protocol-response`` — the worker never guesses a value.
"""

from __future__ import annotations

import time
from datetime import datetime, timezone
from typing import Any, Optional

from molecule_relay.canonical import hmac_verify, strip_sig
from molecule_relay.protocol import (
    DEFAULT_CONNECT_TIMEOUT_SECONDS,
    DEFAULT_MAX_TARGETS,
    DEFAULT_READ_TIMEOUT_SECONDS,
)

# Rejection reason codes (also the ``reason`` field of a rejected result).
REASON_BAD_SIGNATURE = "bad-signature"
REASON_EXPIRED = "expired"
REASON_NONCE_REPLAY = "nonce-replay"
REASON_WRONG_GROUP = "wrong-relay-group"
REASON_UNSUPPORTED_CAPABILITY = "unsupported-capability"
REASON_PLAN_UNEXPECTED = "plan-unexpected"
REASON_PLAN_REQUIRED = "plan-required"
REASON_MALFORMED_ENVELOPE = "malformed-envelope"

ENVELOPE_REQUIRED_FIELDS = (
    "jobId",
    "idempotencyKey",
    "relayGroup",
    "capability",
    "target",
    "planRef",
    "stepRef",
    "correlation",
    "authorizedBy",
    "expiresAt",
    "nonce",
    "sig",
)

JOB_MESSAGE_REQUIRED_FIELDS = (
    "envelope",
    "credential",
    "endpoint",
    "expectedHostKey",
    "allowedTargets",
    "evidenceDir",
)


def parse_expires_at(value: Any) -> Optional[float]:
    """Parse an ISO-8601 expiry (``...Z``) to epoch seconds; None if unparseable."""
    if not isinstance(value, str):
        return None
    text = value.strip()
    if text.endswith("Z"):
        text = text[:-1] + "+00:00"
    try:
        return datetime.fromisoformat(text).timestamp()
    except ValueError:
        return None


class EnvelopeValidator:
    """Stateful §3.4 validator: holds the per-process nonce seen-set."""

    def __init__(self, key: bytes, relay_group: str, capabilities_by_platform: dict[str, set[str]]) -> None:
        self.key = key
        self.relay_group = relay_group
        self.capabilities_by_platform = capabilities_by_platform
        self.seen_nonces: set[str] = set()

    def validate(
        self,
        envelope: Any,
        platform: Optional[str],
        now: Optional[float] = None,
    ) -> tuple[bool, Optional[str], dict[str, Any]]:
        """Run the six checks in order.

        Returns ``(ok, reason, notes)``. ``notes`` carries ``"no plan"``
        under ``plan`` on success. On failure ``reason`` is the code
        and the job must be rejected with no device contact.
        """
        now = time.time() if now is None else now
        if not isinstance(envelope, dict):
            return False, REASON_MALFORMED_ENVELOPE, {}
        for field in ENVELOPE_REQUIRED_FIELDS:
            if field not in envelope:
                return False, REASON_MALFORMED_ENVELOPE, {"missingField": field}
        # 1. Signature, before parsing any other job field.
        if not hmac_verify(self.key, strip_sig(envelope), envelope.get("sig")):
            return False, REASON_BAD_SIGNATURE, {}
        # 2. Expiry (worker-clock backstop).
        expires = parse_expires_at(envelope.get("expiresAt"))
        if expires is None or now > expires:
            return False, REASON_EXPIRED, {}
        # 3. Nonce replay (seen-set is per worker process).
        nonce = envelope.get("nonce")
        if not isinstance(nonce, str) or not nonce:
            return False, REASON_MALFORMED_ENVELOPE, {"missingField": "nonce"}
        if nonce in self.seen_nonces:
            return False, REASON_NONCE_REPLAY, {}
        # 4. Relay group match.
        if envelope.get("relayGroup") != self.relay_group:
            return False, REASON_WRONG_GROUP, {}
        # 5. Capability in the worker's set for the target platform.
        capabilities = self.capabilities_by_platform.get(platform or "", set())
        if envelope.get("capability") not in capabilities:
            return False, REASON_UNSUPPORTED_CAPABILITY, {"platform": platform}
        # 6. Plan re-validation — Step 16: plan is null for read-only
        # capabilities, so this is a no-op that records "no plan".
        # Step 17 precheck.run / verify-loop verify.run invert it:
        # planRef is the pack version id and must be non-null (it pins
        # the pack version the change was approved with — Checks
        # Design §2.1, §6.2; D-V4 for the post phase).
        if envelope.get("capability") in ("precheck.run", "verify.run", "config.apply"):
            if envelope.get("planRef") is None:
                return False, REASON_PLAN_REQUIRED, {}
            self.seen_nonces.add(nonce)
            return True, None, {"plan": envelope.get("planRef")}
        if envelope.get("planRef") is not None:
            return False, REASON_PLAN_UNEXPECTED, {}
        # All six checks passed: record the nonce as seen now.
        self.seen_nonces.add(nonce)
        return True, None, {"plan": "no plan"}


def validate_job_message(msg: Any) -> tuple[bool, Optional[str], dict[str, Any]]:
    """Validate the job message's non-envelope fields.

    Returns ``(ok, reason, details)``. ``details`` carries the
    resolved limits on success. Missing/invalid fields fail the job
    with ``protocol-response`` — never guess a value.
    """
    if not isinstance(msg, dict):
        return False, "malformed-job", {}
    for field in JOB_MESSAGE_REQUIRED_FIELDS:
        if field not in msg:
            return False, "missing-field", {"missingField": field}
    endpoint = msg.get("endpoint")
    if not isinstance(endpoint, dict):
        return False, "missing-field", {"missingField": "endpoint"}
    for field in ("address", "port", "transport", "platform"):
        if field not in endpoint:
            return False, "missing-field", {"missingField": f"endpoint.{field}"}
    from molecule_relay.drivers import normalize_transport

    if normalize_transport(endpoint.get("transport")) is None:
        return False, "malformed-job", {"missingField": "endpoint.transport (ssh|tcp-cli|eapi)"}
    credential = msg.get("credential")
    if not isinstance(credential, dict) or "username" not in credential or "password" not in credential:
        return False, "missing-field", {"missingField": "credential.username/password"}
    expected = msg.get("expectedHostKey")
    if not isinstance(expected, dict) or "algorithm" not in expected or "fingerprint" not in expected:
        return False, "missing-field", {"missingField": "expectedHostKey.algorithm/fingerprint"}
    trusted = msg.get("expectedHostKeys")
    if trusted is not None and (
        not isinstance(trusted, list)
        or not trusted
        or any(not isinstance(k, dict) or "algorithm" not in k or "fingerprint" not in k for k in trusted)
    ):
        return False, "missing-field", {"missingField": "expectedHostKeys[].algorithm/fingerprint"}
    allowed = msg.get("allowedTargets")
    if not isinstance(allowed, list) or not allowed:
        return False, "missing-field", {"missingField": "allowedTargets"}
    target = msg.get("envelope", {}).get("target", {}) if isinstance(msg.get("envelope"), dict) else {}
    ci_id = target.get("ciId")
    if ci_id not in allowed:
        return False, "target-not-allowed", {"ciId": ci_id}
    limits_in = msg.get("limits") if isinstance(msg.get("limits"), dict) else {}
    try:
        connect_timeout = float(limits_in.get("connectTimeoutS", DEFAULT_CONNECT_TIMEOUT_SECONDS))
        read_timeout = float(limits_in.get("perCommandReadTimeoutS", DEFAULT_READ_TIMEOUT_SECONDS))
        max_targets = int(limits_in.get("maxTargets", DEFAULT_MAX_TARGETS))
    except (TypeError, ValueError):
        return False, "malformed-job", {"missingField": "limits"}
    if connect_timeout <= 0 or read_timeout <= 0 or max_targets <= 0:
        return False, "malformed-job", {"missingField": "limits"}
    if max_targets > DEFAULT_MAX_TARGETS:
        return False, "over-limit", {"limit": "maxTargets"}
    evidence_dir = msg.get("evidenceDir")
    if not isinstance(evidence_dir, str) or not evidence_dir:
        return False, "missing-field", {"missingField": "evidenceDir"}
    # Step 17 precheck.run / verify-loop verify.run: the job message
    # must carry the check specs and the engine-resolved templates
    # (parameters were already substituted by the engine). Missing or
    # malformed fields fail the job with protocol-response — never
    # guess a pack.
    envelope_in = msg.get("envelope")
    capability = envelope_in.get("capability") if isinstance(envelope_in, dict) else None
    if capability in ("precheck.run", "verify.run"):
        checks = msg.get("checks")
        if not isinstance(checks, list):
            return False, "missing-field", {"missingField": "checks"}
        templates = msg.get("templates")
        if not isinstance(templates, list):
            return False, "missing-field", {"missingField": "templates"}
        for check in checks:
            if (
                not isinstance(check, dict)
                or not isinstance(check.get("name"), str)
                or not check.get("name")
                or not isinstance(check.get("collect"), str)
                or not check.get("collect")
            ):
                return False, "missing-field", {"missingField": "checks[].name/collect"}
        for template in templates:
            if not isinstance(template, dict):
                return False, "missing-field", {"missingField": "templates[]"}
            for field in ("command", "templateId", "templateVersion", "templateSha256", "body"):
                if field not in template:
                    return False, "missing-field", {"missingField": "templates[].%s" % field}
        # V6: `parseDebug` (Test Lab only) must be an explicit boolean
        # when present — a truthy string must never turn on debug
        # excerpts for a production run.
        if "parseDebug" in msg and not isinstance(msg.get("parseDebug"), bool):
            return False, "malformed-job", {"missingField": "parseDebug"}
    if capability == "config.apply":
        from molecule_relay.apply_ops import ApplyOpError, validate_apply
        try:
            validate_apply(msg.get("apply"))
        except ApplyOpError as exc:
            return False, "malformed-job", {"missingField": "apply", "detail": str(exc)}
    elif "apply" in msg:
        return False, "malformed-job", {"missingField": "apply"}
    if capability not in ("precheck.run",) and "parseDebug" in msg:
        # Parse debug exists only on check-run jobs; anywhere else it
        # is a malformed job, never silently ignored.
        return False, "malformed-job", {"missingField": "parseDebug"}
    limits = {
        "connectTimeoutS": connect_timeout,
        "perCommandReadTimeoutS": read_timeout,
        "maxTargets": max_targets,
    }
    return True, None, {"limits": limits, "ciId": ci_id}
