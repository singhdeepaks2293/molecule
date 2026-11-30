"""Client-side AAA intent shape check (NOT engine validation).

The engine is the sole authority for whether an intent is valid,
authorised, and applicable. This module only checks that an intent
dict is well-formed enough to be worth sending — wrong types, missing
required fields, unknown top-level keys — so engineer tooling fails
fast locally instead of wasting an engine round-trip on a typo.

It never authorises anything, never talks to the engine, and never
decides policy. A ``valid`` result here is NOT permission to apply.
Applying always goes through the engine's approval workflow
(``aaa.approvals.request`` etc.), which enforces permissions,
self-approval refusal, and audit.
"""

from __future__ import annotations

from dataclasses import dataclass, field
from typing import Any

# Vendor-neutral intent shape for Phase C. Vendors are NOT rendered here;
# there are no vendor renderers in this phase (see phase-c-contract.md).
REQUIRED_FIELDS: dict[str, type] = {
    "kind": str,  # e.g. "aaa" — intent family
    "action": str,  # e.g. "create-user", "set-policy"
    "target": str,  # what the intent applies to, e.g. a username / policy id
}

OPTIONAL_FIELDS: dict[str, type] = {
    "description": str,
    "parameters": dict,
    "metadata": dict,
}


@dataclass(frozen=True)
class IntentValidationResult:
    valid: bool
    errors: list[str] = field(default_factory=list)

    def raise_if_invalid(self) -> None:
        """Raise ValidationError (from errors.py) if the intent is malformed."""
        if not self.valid:
            from .errors import ValidationError

            raise ValidationError("VALIDATION_FAILED", "; ".join(self.errors))


def validate_aaa_intent(intent: Any) -> IntentValidationResult:
    """Check the shape of an AAA intent dict. Returns, never raises
    (use ``result.raise_if_invalid()`` to raise instead)."""
    errors: list[str] = []
    if not isinstance(intent, dict):
        return IntentValidationResult(
            valid=False, errors=["intent must be an object (dict)"]
        )
    for name, typ in REQUIRED_FIELDS.items():
        if name not in intent:
            errors.append(f"missing required field: {name!r}")
        elif not isinstance(intent[name], typ):
            errors.append(f"field {name!r} must be {typ.__name__}")
        elif typ is str and not str(intent[name]).strip():
            errors.append(f"field {name!r} must not be empty")
    for name, value in intent.items():
        if name in REQUIRED_FIELDS:
            continue
        if name in OPTIONAL_FIELDS:
            if not isinstance(value, OPTIONAL_FIELDS[name]):
                errors.append(
                    f"field {name!r} must be {OPTIONAL_FIELDS[name].__name__}"
                )
        else:
            errors.append(f"unknown field: {name!r}")
    return IntentValidationResult(valid=not errors, errors=errors)
