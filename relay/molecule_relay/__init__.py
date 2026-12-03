"""Molecule Relay worker — local/lab-only Python executor (Step 16).

The worker is a child process of the Molecule engine. It speaks NDJSON
over stdio (protocol ``molecule.relay/1``), verifies a per-launch
HMAC-SHA256 job envelope before touching any device, and runs exactly
one read-only capability per job against lab targets only.

Design sources (read first):
- docs/itsm/MOLECULE_ITSM_STEP15_RELAY_DESIGN.md (protocol, envelope,
  capabilities, redaction, failure mapping, bounds)
- docs/itsm/MOLECULE_ITSM_DEVICE_MODEL.md (per-platform capability table;
  IOS-XE is the only seeded platform row for Step 16)
- docs/itsm/MOLECULE_ITSM_PYTHON_DEPENDENCY_REVIEW.md (pins, licences)

Step 16 scope: read-only capabilities only (``inventory.collect``,
``config.fetch``, ``config.backup``, ``config.diff``), IOS-XE only,
lab targets only. No plans, no writes, no free-form commands.
"""

from __future__ import annotations

__version__ = "0.1.0-step17-fortios"
__protocol__ = "molecule.relay/1"

from molecule_relay.canonical import canonical_json_bytes, hmac_sign, hmac_verify

__all__ = ["__version__", "__protocol__", "canonical_json_bytes", "hmac_sign", "hmac_verify"]
