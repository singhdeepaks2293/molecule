"""The Relay worker: stdio NDJSON loop (Relay Design §1.1, §2, §6).

Startup: read the 32-byte per-launch HMAC key from fd 3 (inherited
pipe from the engine — never argv, never env). Exit non-zero if fd 3
is absent or short. The key lives only in this process's memory and
is zeroized (best effort) on exit.

Loop: read one JSON object per line on stdin; write progress/result
on stdout; log (redacted, §8) on stderr only. A heartbeat is emitted
every 30 s while idle. Message kinds: ``job``, ``evidence-ack``,
``cancel``, ``heartbeat``.

Job handling:
1. Validate the job message fields (missing field -> failed result,
   failureKind ``protocol-response`` — never guess).
2. Run the six §3.4 envelope checks in order (rejected result, no
   device contact, on failure).
3. Build the per-job evidence buffer (0700) and the driver (one
   driver per job; host-key pre-check before auth).
4. Run the capability; build the result; secret-scan the result;
   sign it; emit it (refusing to emit an over-limit line).
5. Track the evidence buffer as pending-ack: the engine's
   ``evidence-ack`` deletes it; no ack within 60 s after job end
   retains it until the job's expiry, then the retention sweep
   deletes it.
"""

from __future__ import annotations

import json
import logging
import os
import select
import sys
import time
from datetime import datetime, timezone
from typing import Any, Callable, Optional, TextIO

# The engine spawns this file directly (`python worker.py`), so the
# package parent must be on sys.path before any `molecule_relay`
# import: no launcher (engine supervisor, Docker image, desktop)
# sets PYTHONPATH, and without this the worker dies at import with
# ModuleNotFoundError (found while re-running the Drones live test
# without the PYTHONPATH the earlier repro had set by hand).
sys.path.insert(0, os.path.dirname(os.path.dirname(os.path.abspath(__file__))))

from molecule_relay import __version__ as WORKER_VERSION
from molecule_relay import canonical
from molecule_relay.capabilities import (
    CAPABILITIES_BY_PLATFORM,
    CapabilityContext,
    run_capability,
)
from molecule_relay.drivers import Driver, build_driver, map_driver_error
from molecule_relay.envelope import (
    EnvelopeValidator,
    validate_job_message,
)
from molecule_relay.evidence import EvidenceBuffer
from molecule_relay.netsot_fetch import SotFetchError, run_sot_fetch
from molecule_relay.protocol import (
    EVIDENCE_ACK_GRACE_SECONDS,
    HEARTBEAT_INTERVAL_SECONDS,
    JOB_WALL_CLOCK_SECONDS,
    MAX_LINE_BYTES,
    PROTOCOL,
)
from molecule_relay.redaction import REGISTRY, scrub_value, setup_logging

logger = logging.getLogger("molecule_relay.worker")


def read_launch_key(fd: int = 3) -> bytes:
    """Read the 32-byte per-launch HMAC key from fd 3.

    Raises OSError / ValueError if fd 3 is absent or the key is short.
    The caller exits non-zero; the worker never runs without a key.
    """
    key = os.read(fd, 32)
    if len(key) != 32:
        raise ValueError("per-launch HMAC key on fd 3 is %d bytes, expected 32" % len(key))
    return key


def utc_now_iso() -> str:
    return datetime.now(timezone.utc).isoformat().replace("+00:00", "Z")


class Worker:
    """One long-lived worker process: one job at a time, in order."""

    def __init__(
        self,
        key: bytes,
        relay_group: str,
        stdin: TextIO = sys.stdin,
        stdout: TextIO = sys.stdout,
        stderr: TextIO = sys.stderr,
        driver_factory: Optional[Callable[..., Driver]] = None,
        wall_clock_seconds: int = JOB_WALL_CLOCK_SECONDS,
    ) -> None:
        self.key = key
        self.relay_group = relay_group
        self.stdin = stdin
        self.stdout = stdout
        self.stderr = stderr
        self.driver_factory = driver_factory or build_driver
        self.wall_clock_seconds = wall_clock_seconds
        self.validator = EnvelopeValidator(key, relay_group, CAPABILITIES_BY_PLATFORM)
        self._seq = 0
        self._cancelled_jobs: set[str] = set()
        self._seen_sot_nonces: set[str] = set()
        # dispatchId of the job currently being handled (issue #16):
        # the per-attempt correlation id from the inbound envelope,
        # echoed into every result emitted for this dispatch
        # (completed, failed, rejected). None when the envelope
        # carried none — the worker never invents one.
        self._current_dispatch_id: Optional[str] = None
        # jobId -> (buffer, retain_until_epoch, job_expires_at_epoch)
        self._pending_ack: dict[str, tuple[EvidenceBuffer, float, Optional[float]]] = {}
        self._current_job_id: Optional[str] = None
        self._log = setup_logging(stderr)

    # ---------------------------------------------------------------- emit
    def _next_seq(self) -> int:
        self._seq += 1
        return self._seq

    def _emit(self, message: dict[str, Any]) -> bool:
        """Serialize + size-check + write one protocol line to stdout.

        Returns False if the line is over the 1 MiB limit (the caller
        must then send a minimal failed result naming the limit).
        """
        line = json.dumps(message, ensure_ascii=False).encode("utf-8")
        if len(line) > MAX_LINE_BYTES:
            return False
        self.stdout.write(line.decode("utf-8") + "\n")
        self.stdout.flush()
        return True

    def _emit_result(self, result: dict[str, Any]) -> None:
        # The result's seq is assigned at EMIT time (the last message
        # of the job), so wire order stays monotonic per job.
        result["seq"] = self._next_seq()
        result["sig"] = canonical.hmac_sign(self.key, canonical.strip_sig(result))
        if not self._emit(result):
            minimal = {
                "protocol": PROTOCOL,
                "kind": "result",
                "jobId": result.get("jobId"),
                "seq": self._next_seq(),
                "status": "failed",
                "failureKind": "protocol-response",
                "failureCode": "WORKER_ERROR",
                "capabilityResults": [],
                "evidenceRefs": [],
                "redactionLog": [],
                "startedAt": result.get("startedAt"),
                "finishedAt": utc_now_iso(),
                "summary": "result exceeded the 1 MiB protocol line limit",
            }
            # The fallback is still an answer to this dispatch.
            if result.get("dispatchId") is not None:
                minimal["dispatchId"] = result.get("dispatchId")
            minimal["sig"] = canonical.hmac_sign(self.key, canonical.strip_sig(minimal))
            self._emit(minimal)

    def _emit_progress(self, job_id: str, phase: str, detail: str) -> None:
        self._emit(
            {
                "protocol": PROTOCOL,
                "kind": "progress",
                "jobId": job_id,
                "seq": self._next_seq(),
                "phase": phase,
                "detail": detail,
                "at": utc_now_iso(),
            }
        )

    def _emit_heartbeat(self) -> None:
        # Capability advertisement (issue #17, plan §5.2): the worker
        # tells the engine what THIS build implements, derived directly
        # from CAPABILITIES_BY_PLATFORM (single source of truth — no
        # second table to drift). The engine validates the payload
        # (known platforms/capabilities, size cap) and scopes it to
        # this launch; a stale or mismatched advertisement can only
        # cause a submit-time refusal, never an unsupported job (the
        # worker-side envelope check 5 stays authoritative per job).
        self._emit(
            {
                "protocol": PROTOCOL,
                "kind": "heartbeat",
                "at": utc_now_iso(),
                "workerVersion": WORKER_VERSION,
                "capabilities": {
                    platform: sorted(caps)
                    for platform, caps in sorted(CAPABILITIES_BY_PLATFORM.items())
                },
            }
        )

    # ------------------------------------------------------------- results
    def _new_result(self, job_id: str, started_at: str) -> dict[str, Any]:
        result: dict[str, Any] = {
            "protocol": PROTOCOL,
            "kind": "result",
            "jobId": job_id,
            "seq": 0,  # assigned at emit time (see _emit_result)
            "status": "failed",
            "failureKind": None,
            "failureCode": None,
            "capabilityResults": [],
            "evidenceRefs": [],
            "redactionLog": [],
            "startedAt": started_at,
            "finishedAt": utc_now_iso(),
        }
        # Issue #16: echo the per-attempt dispatchId from the
        # inbound envelope into every emitted result (completed,
        # failed, rejected) so the engine can correlate the answer
        # with the dispatch it awaits. Absent inbound, absent here
        # — the worker never invents a dispatchId.
        if self._current_dispatch_id is not None:
            result["dispatchId"] = self._current_dispatch_id
        return result

    def _rejected(self, job_id: str, started_at: str, reason: str, notes: dict[str, Any]) -> dict[str, Any]:
        result = self._new_result(job_id, started_at)
        result["status"] = "rejected"
        result["reason"] = reason
        result["details"] = notes
        return result

    def _failed(self, job_id: str, started_at: str, kind: str, code: str, summary: str,
                ci_id: Optional[str] = None) -> dict[str, Any]:
        result = self._new_result(job_id, started_at)
        result["status"] = "failed"
        result["failureKind"] = kind
        result["failureCode"] = code
        result["summary"] = summary
        if ci_id:
            # Attribute to the target: a failed result with no
            # capabilityResults entry is reported by the engine as
            # MISSING_TARGET_RESULT, losing the real cause (e.g. a
            # malformed config.apply op refused pre-contact).
            result["capabilityResults"] = [{
                "ciId": ci_id, "status": "failed", "failureKind": kind,
                "failureCode": code, "summary": summary,
                "evidenceRefs": [], "facts": None,
            }]
        return result

    def _scan_result(self, result: dict[str, Any], secrets: Optional[list[str]] = None) -> dict[str, Any]:
        """Secret-scan the result JSON before emitting (§8.1).

        A hit replaces the span with [REDACTED] and is recorded in
        ``redactionLog``. The scan walks the result STRUCTURE
        (never the serialized JSON — a pattern's trailing ``\\S+``
        could eat a closing quote and corrupt the JSON). ``secrets``
        is the job credential (exact-match); the scan must run while
        the credential is still known, i.e. before the worker drops
        it at job end.
        """
        scanned, hits = scrub_value(result, secrets if secrets is not None else [])
        for pattern in hits:
            scanned.setdefault("redactionLog", []).append(
                {"artifact": "result", "pattern": pattern, "at": utc_now_iso()}
            )
        return scanned

    # ------------------------------------------------------------ job flow
    def handle_job(self, msg: dict[str, Any]) -> dict[str, Any]:
        """Handle one job message end to end; returns the result dict."""
        started_at = utc_now_iso()
        job_started = time.monotonic()
        envelope = msg.get("envelope")
        job_id = envelope.get("jobId") if isinstance(envelope, dict) else msg.get("jobId")
        if not isinstance(job_id, str) or not job_id:
            job_id = "unknown"
        # Issue #16: remember this dispatch's correlation id for
        # the result echo (cleared in _finish_result — every
        # handle_job return path goes through it).
        dispatch_id = envelope.get("dispatchId") if isinstance(envelope, dict) else None
        self._current_dispatch_id = dispatch_id if isinstance(dispatch_id, str) and dispatch_id else None
        self._seq = 1  # per-job seq: the job was seq 1, ours start at 2
        self._current_job_id = job_id

        # 0. Job-message fields (missing field -> protocol-response).
        ok, reason, details = validate_job_message(msg)
        if not ok:
            target = envelope.get("target") if isinstance(envelope, dict) else None
            ci_hint = target.get("ciId") if isinstance(target, dict) else None
            result = self._failed(job_id, started_at, "protocol-response", "WORKER_ERROR",
                                  "job rejected: %s" % reason,
                                  ci_id=ci_hint if isinstance(ci_hint, str) and ci_hint else None)
            result["details"] = details
            return self._finish_result(result)
        endpoint = msg["endpoint"]
        platform = str(endpoint.get("platform"))
        limits = details["limits"]
        ci_id = details["ciId"]

        # 1-6. Envelope checks, in order, before any device contact.
        ok, reason, notes = self.validator.validate(envelope, platform)
        if not ok:
            rejected_cred = msg.get("credential")
            rejected_secrets = (
                [str(rejected_cred.get("password", ""))] if isinstance(rejected_cred, dict) else []
            )
            return self._finish_result(
                self._rejected(job_id, started_at, reason or "rejected", notes),
                rejected_secrets,
            )

        # Issue #23: acknowledge acceptance (fake worker always
        # did; real worker never did, so engine ack-timeout could
        # re-dispatch work already running).
        self._emit({"protocol": PROTOCOL, "kind": "acknowledged",
                    "jobId": job_id, "seq": self._next_seq(), "at": utc_now_iso()})
        capability = str(envelope["capability"])
        credential = msg["credential"]
        REGISTRY.set_secrets([str(credential.get("password", ""))])
        self._log.info("job %s capability %s target %s accepted", job_id, capability, ci_id)
        evidence = EvidenceBuffer(str(msg["evidenceDir"]), job_id, secrets=[str(credential.get("password", ""))])
        self._emit_progress(job_id, "connecting", "host 1 of 1")
        try:
            result = self._run_capability(
                job_id=job_id,
                started_at=started_at,
                job_started=job_started,
                capability=capability,
                endpoint=endpoint,
                credential=credential,
                expected_host_key={**msg["expectedHostKey"], "trusted": msg.get("expectedHostKeys") or [msg["expectedHostKey"]]},
                limits=limits,
                ci_id=ci_id,
                platform=platform,
                evidence=evidence,
                previous_backup=msg.get("previousBackup"),
                # Step 17 precheck.run / verify-loop verify.run only
                # (validated by validate_job_message; absent for
                # Step 16 jobs). parseDebug is Test Lab only (V6).
                checks=msg.get("checks"),
                templates=msg.get("templates"),
                parameters=msg.get("parameters"),
                parse_debug=msg.get("parseDebug") is True,
                apply=msg.get("apply"),
            )
        finally:
            REGISTRY.clear()
            self._current_job_id = None
        # Evidence-ack tracking: retain until ack or expiry.
        expires_epoch = _parse_expiry(envelope.get("expiresAt"))
        self._pending_ack[job_id] = (evidence, time.time() + EVIDENCE_ACK_GRACE_SECONDS, expires_epoch)
        # Scan the result with the credential still known (the
        # registry was cleared above, so pass the secret explicitly).
        return self._finish_result(result, [str(credential.get("password", ""))])

    def _run_capability(
        self,
        job_id: str,
        started_at: str,
        job_started: float,
        capability: str,
        endpoint: dict[str, Any],
        credential: dict[str, Any],
        expected_host_key: dict[str, Any],
        limits: dict[str, Any],
        ci_id: str,
        platform: str,
        evidence: EvidenceBuffer,
        previous_backup: Optional[dict[str, Any]],
        checks: Optional[list[dict[str, Any]]] = None,
        templates: Optional[list[dict[str, Any]]] = None,
        parameters: Optional[dict[str, Any]] = None,
        parse_debug: bool = False,
        apply: Optional[dict[str, Any]] = None,
    ) -> dict[str, Any]:
        result = self._new_result(job_id, started_at)
        work_dir = evidence.dir
        driver: Optional[Driver] = None
        try:
            driver = self.driver_factory(
                endpoint=endpoint,
                credential=credential,
                expected_host_key=expected_host_key,
                connect_timeout=float(limits["connectTimeoutS"]),
                read_timeout=float(limits["perCommandReadTimeoutS"]),
                work_dir=work_dir,
            )
        except BaseException as exc:
            code, kind, detail = map_driver_error(exc, phase="connect", transport=str(endpoint.get("transport")))
            result["status"] = "failed"
            result["failureKind"] = kind
            result["failureCode"] = code
            result["summary"] = "driver setup failed: %s" % detail
            result["details"] = {"phase": "connect", "transport": str(endpoint.get("transport"))}
            # Attribute the failure to the target: without a
            # capabilityResults entry the engine reports the job as
            # MISSING_TARGET_RESULT and the real cause (e.g.
            # HOST_KEY_MISMATCH, raised by the host-key pre-check
            # before any auth) is lost. Found by the #17 live test:
            # a wrong host key closed the job as MISSING_TARGET_RESULT
            # instead of HOST_KEY_MISMATCH. The entry carries no
            # evidence and no facts, so the target still fails
            # closed — only the diagnosis is preserved.
            result["capabilityResults"] = [
                {
                    "ciId": ci_id,
                    "status": "failed",
                    "failureKind": kind,
                    "failureCode": code,
                    "summary": "driver setup failed: %s" % detail,
                    "evidenceRefs": [],
                    "facts": None,
                }
            ]
            return self._complete_result(result, evidence, started_at)
        try:
            if time.monotonic() - job_started > self.wall_clock_seconds:
                result["status"] = "failed"
                result["failureKind"] = "protocol-response"
                result["failureCode"] = "WORKER_ERROR"
                result["summary"] = "job wall-clock limit (%ds) exceeded" % self.wall_clock_seconds
                result["capabilityResults"] = [{"ciId": ci_id, "status": "failed",
                    "failureKind": result["failureKind"], "failureCode": result["failureCode"],
                    "summary": result["summary"], "evidenceRefs": [], "facts": None}]
                return self._complete_result(result, evidence, started_at)
            self._emit_progress(job_id, "running", capability)
            ctx = CapabilityContext(
                ci_id=ci_id,
                platform=platform,
                driver=driver,
                evidence=evidence,
                read_timeout=float(limits["perCommandReadTimeoutS"]),
                previous_backup=previous_backup,
                cancel_check=lambda: job_id in self._cancelled_jobs,
                checks=checks if isinstance(checks, list) else None,
                templates=templates if isinstance(templates, list) else None,
                parameters=parameters if isinstance(parameters, dict) else None,
                parse_debug=parse_debug is True,
                apply=apply,
                transport=str(endpoint.get("transport")),
            )
            cap_result = run_capability(capability, ctx)
            self._emit_progress(job_id, "uploading-evidence", "evidence staged")
            result["capabilityResults"] = [cap_result]
            result["evidenceRefs"] = evidence.refs()
            result["redactionLog"] = evidence.redaction_entries()
            if cap_result["status"] == "completed":
                result["status"] = "completed"
            elif cap_result["status"] == "not-supported":
                result["status"] = "failed"
                result["failureKind"] = "protocol-response"
                result["failureCode"] = "WORKER_ERROR"
                result["summary"] = cap_result.get("summary", "capability not supported")
            else:
                result["status"] = "failed"
                result["failureKind"] = cap_result.get("failureKind") or "protocol-response"
                result["failureCode"] = cap_result.get("failureCode") or "WORKER_ERROR"
                result["summary"] = cap_result.get("summary", "capability failed")
            return self._complete_result(result, evidence, started_at)
        except BaseException as exc:  # worker-side bug: protocol-response, never a crash
            code, kind, detail = map_driver_error(exc, phase="command", transport=str(endpoint.get("transport")))
            result["status"] = "failed"
            result["failureKind"] = kind
            result["failureCode"] = code
            result["summary"] = "worker error: %s" % detail
            result["capabilityResults"] = [{"ciId": ci_id, "status": "failed",
                "failureKind": kind, "failureCode": code,
                "summary": result["summary"], "evidenceRefs": [], "facts": None}]
            return self._complete_result(result, evidence, started_at)
        finally:
            try:
                driver.close()
            except Exception:
                pass

    def _complete_result(
        self, result: dict[str, Any], evidence: EvidenceBuffer, started_at: str
    ) -> dict[str, Any]:
        result["evidenceRefs"] = evidence.refs()
        result.setdefault("redactionLog", [])
        result["redactionLog"] = list(result.get("redactionLog") or []) + evidence.redaction_entries()
        result["finishedAt"] = utc_now_iso()
        return result

    def _finish_result(self, result: dict[str, Any], secrets: Optional[list[str]] = None) -> dict[str, Any]:
        result["finishedAt"] = utc_now_iso()
        scanned = self._scan_result(result, secrets)
        # The dispatch is answered: drop its correlation id so a
        # later job can never inherit it.
        self._current_dispatch_id = None
        return scanned

    # ------------------------------------------------------------ #99 sot.fetch
    def handle_sot_fetch(self, msg: dict[str, Any]) -> dict[str, Any]:
        """Signed typed sot.fetch op; fail-closed, no device contact."""
        started_at = utc_now_iso()
        job_id = msg.get("jobId") if isinstance(msg.get("jobId"), str) else "unknown"
        self._current_dispatch_id = msg.get("dispatchId") if isinstance(msg.get("dispatchId"), str) else None
        self._seq = 1
        result = self._new_result(job_id, started_at)
        cred = (msg.get("op") or {}).get("credential") if isinstance(msg.get("op"), dict) else None
        secrets = [cred] if isinstance(cred, str) and cred else []
        try:
            if not canonical.hmac_verify(self.key, canonical.strip_sig(msg), msg.get("sig")):
                result.update(status="rejected", reason="bad-signature", details={})
                return self._finish_result(result, secrets)
            nonce = msg.get("nonce")
            if not isinstance(nonce, str) or not nonce or nonce in self._seen_sot_nonces:
                result.update(status="rejected", reason="nonce-replay", details={})
                return self._finish_result(result, secrets)
            self._seen_sot_nonces.add(nonce)
            exp = _parse_expiry(msg.get("expiresAt"))
            if exp is None or exp < time.time():
                result.update(status="rejected", reason="expired", details={})
                return self._finish_result(result, secrets)
            self._emit({"protocol": PROTOCOL, "kind": "acknowledged",
                        "jobId": job_id, "seq": self._next_seq(), "at": utc_now_iso()})
            out = run_sot_fetch(msg.get("op"))
            result.update(status="completed", summary="sot.fetch completed",
                          capabilityResults=[{"ciId": "netsot", "status": "completed",
                              "summary": "sot.fetch", "evidenceRefs": [],
                              "facts": out}])
        except SotFetchError as exc:
            result.update(status="failed", failureKind="protocol-response",
                          failureCode="WORKER_ERROR", summary=str(exc),
                          capabilityResults=[{"ciId": "netsot", "status": "failed",
                              "failureKind": "protocol-response",
                              "failureCode": "WORKER_ERROR", "summary": str(exc),
                              "evidenceRefs": [], "facts": None}])
        return self._finish_result(result, secrets)

    # ------------------------------------------------------------ ack/cancel
    def handle_evidence_ack(self, msg: dict[str, Any]) -> None:
        """Core confirmed receipt: delete the per-job evidence buffer."""
        job_id = msg.get("jobId")
        pending = self._pending_ack.pop(job_id, None)
        if pending is not None:
            pending[0].delete()
            self._log.info("job %s evidence acknowledged; buffer deleted", job_id)

    def handle_cancel(self, msg: dict[str, Any]) -> None:
        job_id = msg.get("jobId")
        if isinstance(job_id, str):
            self._cancelled_jobs.add(job_id)
            self._log.info("job %s cancel requested", job_id)

    def sweep_pending_ack(self, now: Optional[float] = None) -> None:
        """Delete buffers whose ack grace passed and whose job expired.

        No ack within 60 s after job end -> retain until expiry, then
        delete (Relay Design §4.5). Buffers inside their grace window
        are left alone.
        """
        now = time.time() if now is None else now
        for job_id in list(self._pending_ack):
            buffer, _grace_until, expires_at = self._pending_ack[job_id]
            if expires_at is not None and now > expires_at:
                buffer.delete()
                del self._pending_ack[job_id]
                self._log.info("job %s evidence buffer expired; deleted", job_id)

    # ---------------------------------------------------------------- loop
    def handle_line(self, line: str) -> Optional[dict[str, Any]]:
        """Handle one stdin line. Returns a result dict to emit, or None."""
        if len(line.encode("utf-8")) > MAX_LINE_BYTES:
            self._log.warning("over-limit protocol line dropped (%d bytes)", len(line.encode("utf-8")))
            return None
        try:
            msg = json.loads(line)
        except ValueError:
            self._log.warning("malformed protocol line dropped")
            return None
        if not isinstance(msg, dict):
            self._log.warning("non-object protocol line dropped")
            return None
        if msg.get("protocol") != PROTOCOL:
            self._log.warning("wrong-protocol line dropped")
            return None
        kind = msg.get("kind")
        if kind == "job":
            result = self.handle_job(msg)
            self._emit_result(result)
            return result
        if kind == "sot-fetch":
            result = self.handle_sot_fetch(msg)
            self._emit_result(result)
            return result
        if kind == "evidence-ack":
            self.handle_evidence_ack(msg)
            return None
        if kind == "cancel":
            self.handle_cancel(msg)
            return None
        if kind == "heartbeat":
            return None
        self._log.warning("unknown message kind dropped: %r", kind)
        return None

    def run_forever(self) -> int:
        """Read stdin until EOF; heartbeat every 30 s while idle."""
        self._log.info("relay worker started (group %s)", self.relay_group)
        # First heartbeat immediately: the supervisor allows only 5 s
        # for it (Drones live test 2026-12-03 — the worker used to
        # wait out the full 30 s idle interval first). The 30 s
        # interval below is for idle heartbeats after this one.
        self._emit_heartbeat()
        try:
            stdin_fd = self.stdin.fileno()
        except Exception:
            stdin_fd = None
        while True:
            self.sweep_pending_ack()
            if stdin_fd is not None:
                ready, _w, _x = select.select([stdin_fd], [], [], HEARTBEAT_INTERVAL_SECONDS)
                if not ready:
                    self._emit_heartbeat()
                    continue
            line = self.stdin.readline()
            if line == "":
                break
            line = line.rstrip("\n")
            if not line.strip():
                continue
            try:
                self.handle_line(line)
            except Exception as exc:  # a job must never crash the worker
                self._log.error("unhandled error handling line: %s", type(exc).__name__)
        self._log.info("relay worker stdin closed; exiting")
        return 0


def _parse_expiry(value: Any) -> Optional[float]:
    from molecule_relay.envelope import parse_expires_at

    return parse_expires_at(value)


def main(argv: Optional[list[str]] = None) -> int:
    """Entry point: read the fd-3 key, then serve jobs until stdin closes."""
    relay_group = os.environ.get("MOLECULE_RELAY_GROUP", "rg-lab")
    try:
        key = read_launch_key(3)
    except (OSError, ValueError) as exc:
        sys.stderr.write("molecule-relay: cannot read per-launch key from fd 3: %s\n" % exc)
        return 2
    key_holder = bytearray(key)
    try:
        worker = Worker(bytes(key_holder), relay_group)
        return worker.run_forever()
    finally:
        for i in range(len(key_holder)):
            key_holder[i] = 0


if __name__ == "__main__":
    # Direct-script entry point: the engine supervisor spawns the
    # worker as `python worker.py` (see rust/src/relay.rs try_spawn).
    # Without this guard the script defined main() but ran nothing
    # and exited 0 silently (Drones live test 2026-12-03).
    sys.exit(main())
