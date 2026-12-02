"""Canonical JSON + HMAC-SHA256 (Relay Design §3.2).

Canonical form: keys sorted, no whitespace — the same canonicalization
the audit hash chain uses. The envelope signature is computed over the
canonical envelope WITHOUT the ``sig`` field; the result signature over
the canonical result WITHOUT the ``sig`` field.
"""

from __future__ import annotations

import hashlib
import hmac
import json
from typing import Any


def canonical_json_bytes(obj: Any) -> bytes:
    """Serialize to canonical JSON bytes (sorted keys, no whitespace)."""
    return json.dumps(obj, sort_keys=True, separators=(",", ":"), ensure_ascii=False).encode("utf-8")


def hmac_sign(key: bytes, obj_without_sig: Any) -> str:
    """HMAC-SHA256 hex digest of the canonical JSON of ``obj_without_sig``."""
    return hmac.new(key, canonical_json_bytes(obj_without_sig), hashlib.sha256).hexdigest()


def hmac_verify(key: bytes, obj_without_sig: Any, sig: Any) -> bool:
    """Constant-time check of a hex HMAC-SHA256 signature."""
    if not isinstance(sig, str):
        return False
    try:
        expected = hmac_sign(key, obj_without_sig)
    except (TypeError, ValueError):
        return False
    return hmac.compare_digest(expected, sig)


def strip_sig(obj: dict) -> dict:
    """Return a copy of a signed object with the ``sig`` field removed."""
    out = dict(obj)
    out.pop("sig", None)
    return out
