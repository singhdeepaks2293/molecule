"""Protocol constants and message shapes (Relay Design §2).

Limits are the Step 16 values from Relay Design §2.4 / the Step 16
brief (job wall-clock 10 min as the worker-side backstop; Core enforces
authoritatively). Limits are configuration in the engine, not code
constants for the operator — these defaults are what the worker enforces
on its own send path when the job message carries no limits.
"""

from __future__ import annotations

PROTOCOL = "molecule.relay/1"

# One protocol line (job, progress, result): 1 MiB (Relay Design §2.4).
MAX_LINE_BYTES = 1 * 1024 * 1024
# One evidence body (raw config, device output, diff): 10 MiB.
MAX_EVIDENCE_BODY_BYTES = 10 * 1024 * 1024
# Total evidence per job: 50 MiB.
MAX_EVIDENCE_TOTAL_BYTES = 50 * 1024 * 1024
# Per-target structured result: 64 KiB.
MAX_STRUCTURED_RESULT_BYTES = 64 * 1024
# Job wall-clock, worker-side backstop (Core enforces authoritatively).
JOB_WALL_CLOCK_SECONDS = 10 * 60
# Previous-backup content the engine inlines in a job message: 256 KiB.
MAX_INLINE_BACKUP_BYTES = 256 * 1024
# Heartbeat interval while idle (Relay Design §2.2 / Step 13 rhythm).
HEARTBEAT_INTERVAL_SECONDS = 30
# Evidence-ack grace: retain the buffer until expiry if no ack arrives
# within this long after the job ends (Relay Design §4.5).
EVIDENCE_ACK_GRACE_SECONDS = 60

# Defaults the worker uses when the job message omits a limit.
DEFAULT_CONNECT_TIMEOUT_SECONDS = 15
DEFAULT_READ_TIMEOUT_SECONDS = 60
# Per-job target cap (Relay Design §10, proposed 20). Step 16 envelopes
# carry a single target; the cap is enforced as a refusal if ever exceeded.
DEFAULT_MAX_TARGETS = 20

PROGRESS_PHASES = ("connecting", "running", "uploading-evidence")

RESULT_STATUSES = ("completed", "failed", "rejected")

# Rejection details bound (issue #16, plan §3.2 rule 3): the
# canonical bytes of a rejected result's `details` must fit in
# this. Mirrors the Rust MAX_REJECTION_DETAILS_BYTES.
MAX_REJECTION_DETAILS_BYTES = 4 * 1024

# Correlation (issue #16, plan §3.4): `dispatchId` is a REQUIRED
# field of every `result` message — a UUID v4 minted by the engine
# per target dispatch, carried inside the signed envelope, and
# echoed verbatim by the worker into every result for that
# dispatch (completed, failed, rejected). A result without it is
# malformed to the engine; a result carrying a different id is a
# stale/duplicate/late result and is ignored.

# The six engine-defined failure kinds (Relay Design §9 / Change doc).
FAILURE_KINDS = (
    "connectivity",
    "protocol-response",
    "authentication",
    "authorization",
    "command-acceptance",
    "resulting-state",
)
