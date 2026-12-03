"""Per-job evidence buffer (Relay Design §4.5).

One directory per job under the engine data dir (path from the job
message), mode 0700, one file per artifact, SHA-256 as written. The
result carries refs (id + SHA-256 + kind) — never content. Every
artifact is secret-scanned before it is written; a hit replaces the
span with ``[REDACTED]`` in the stored copy and is recorded in the
redaction log.

Limits (Relay Design §2.4): one evidence body 10 MiB, total per job
50 MiB. A body over the limit is refused with ``evidence-too-large``
(a failed job with a named reason, not a truncated success).

Lifecycle: the worker deletes its buffer copy after Core confirms
receipt (the ``evidence-ack`` message). If no ack arrives within
60 s after the job ends, the buffer is retained until the job's
expiry, then deleted by the worker's retention sweep.
"""

from __future__ import annotations

import hashlib
import os
import shutil
from datetime import datetime, timezone
from typing import Any, Optional

from molecule_relay.protocol import MAX_EVIDENCE_BODY_BYTES, MAX_EVIDENCE_TOTAL_BYTES
from molecule_relay.redaction import scan_bytes

EVIDENCE_TOO_LARGE = "evidence-too-large"


class EvidenceBuffer:
    """A per-job evidence directory with hashed, scanned artifacts."""

    def __init__(self, evidence_dir: str, job_id: str, secrets: Optional[list[str]] = None) -> None:
        self.job_id = job_id
        self.base_dir = evidence_dir
        # The dir IS the per-job buffer dir the engine passes in the
        # job message (<data-dir>/evidence-buffer/<job-id>). Do NOT
        # append a job-id subdirectory: the engine resolves each
        # ref by buffer_dir.join(ref["filename"]), and the fake
        # worker (the protocol reference) writes directly into
        # evidenceDir. Appending the subdir made every file
        # unfindable, so the engine silently stored no evidence
        # (Drones live test 2026-12-03). Artifact filenames already
        # embed the job id (ev_<job>_<nn>_<name>), so no collision
        # is possible if a caller ever shares a dir across jobs.
        self.dir = evidence_dir
        self.secrets = list(secrets or [])
        self._counter = 0
        self._total_bytes = 0
        self._refs: list[dict[str, Any]] = []
        self._hits: dict[str, list[str]] = {}
        os.makedirs(self.dir, mode=0o700, exist_ok=True)
        os.chmod(self.dir, 0o700)

    def write(self, kind: str, name: str, content: bytes) -> dict[str, Any]:
        """Scan, hash and store one artifact. Returns its evidence ref.

        Raises ValueError("evidence-too-large") if the body or the job
        total exceeds the §2.4 limits.
        """
        if len(content) > MAX_EVIDENCE_BODY_BYTES:
            raise ValueError(EVIDENCE_TOO_LARGE)
        if self._total_bytes + len(content) > MAX_EVIDENCE_TOTAL_BYTES:
            raise ValueError(EVIDENCE_TOO_LARGE)
        scanned, hits = scan_bytes(content, self.secrets)
        self._counter += 1
        evidence_id = "ev_%s_%02d" % (_safe_job_id(self.job_id), self._counter)
        filename = "%s_%s" % (evidence_id, _safe_name(name))
        path = os.path.join(self.dir, filename)
        with open(path, "wb") as fh:
            fh.write(scanned)
        os.chmod(path, 0o600)
        sha256 = hashlib.sha256(scanned).hexdigest()
        self._total_bytes += len(scanned)
        ref = {
            "evidenceId": evidence_id,
            "sha256": sha256,
            "kind": kind,
            "name": name,
            # The engine resolves evidence by this literal filename
            # in the job's buffer dir (relay.rs evaluate_result
            # reads ref["filename"]). The display name alone is not
            # enough: the file on disk is <evidenceId>_<safe_name>.
            # Without this field the engine silently skipped every
            # ref and stored no evidence (Drones live test 2026-12-03:
            # jobs completed, 0 device_evidence rows).
            "filename": filename,
            "size": len(scanned),
        }
        self._refs.append(ref)
        # Redaction hits are kept OUT of the ref (refs carry ids +
        # hashes only) and recorded separately for redactionLog.
        self._hits[evidence_id] = hits
        return ref

    def refs(self) -> list[dict[str, Any]]:
        """Evidence refs for the result — ids + hashes only, never content."""
        return [dict(ref) for ref in self._refs]

    def redaction_entries(self) -> list[dict[str, Any]]:
        """Redaction-log entries for artifacts scanned with hits."""
        entries = []
        for ref in self._refs:
            for pattern in self._hits.get(ref["evidenceId"], []):
                entries.append(
                    {
                        "artifact": ref["evidenceId"],
                        "pattern": pattern,
                        "at": datetime.now(timezone.utc).isoformat().replace("+00:00", "Z"),
                    }
                )
        return entries

    def delete(self) -> None:
        """Delete the whole per-job buffer directory (after evidence-ack)."""
        shutil.rmtree(self.dir, ignore_errors=True)
        self._refs = []

    def exists(self) -> bool:
        return os.path.isdir(self.dir)


def _safe_job_id(job_id: str) -> str:
    return "".join(c if c.isalnum() or c in "-_" else "_" for c in job_id)[:64] or "job"


def _safe_name(name: str) -> str:
    base = os.path.basename(name)
    return "".join(c if c.isalnum() or c in "-_." else "_" for c in base)[:80] or "artifact"
