"""Step 16 capabilities (Relay Design §4.1; Device Model §6).

Step 16 implements the four READ-ONLY capabilities only. No capability
writes to a device, needs a plan, or takes free-form commands: every
command a capability sends is a fixed string from the table below.
A capability the platform does not support is reported as
``not-supported`` with the reason — never simulated.

Seeded platform support (Device Model §6): IOS-XE is the ONLY seeded
row. Any other platform is ``unsupported-capability`` at envelope
validation (§3.4 check 5) and never reaches this module.

- ``inventory.collect`` — facts via ``show version``,
  ``show inventory``, ``show ip interface brief``. Parsed with
  ntc-templates/textfsm where a template exists, else structured
  regex; the raw output is the evidence.
- ``config.fetch`` — ``show running-config`` + ``show startup-config``
  (IOS-XE supports both).
- ``config.backup`` — the same fetch, flagged as the change's backup
  (evidence kind ``backup``, ``backupSha256`` in details).
- ``config.diff`` — NOT the plan diff (Step 16 has no plans): compares
  the fetched running config against the last stored backup the ENGINE
  passes in the job message (``previousBackup``: content inline only
  when <= 256 KiB). Returns added/removed/changed line counts + the
  full diff as evidence. No previous backup -> completed with
  ``differs=null`` and note ``no-baseline``. A baseline is NEVER
  invented.
"""

from __future__ import annotations

import difflib
import hashlib
import re
import time
from typing import Any, Optional

from molecule_relay.drivers import Driver, check_output_rejection, map_driver_error
from molecule_relay.evidence import EvidenceBuffer
from molecule_relay.protocol import MAX_STRUCTURED_RESULT_BYTES

# Step 16 capability set, per platform (Device Model §6 — IOS-XE row
# is the only seeded one).
CAPABILITIES_BY_PLATFORM: dict[str, set[str]] = {
    "ios-xe": {"inventory.collect", "config.fetch", "config.backup", "config.diff"},
}

# Fixed command tables per capability per platform. There is no
# capability that takes arbitrary CLI text.
COMMANDS: dict[str, dict[str, list[str]]] = {
    "ios-xe": {
        "inventory.collect": ["show version", "show inventory", "show ip interface brief"],
        "config.fetch": ["show running-config", "show startup-config"],
        "config.backup": ["show running-config", "show startup-config"],
        "config.diff": ["show running-config"],
    },
}

# How many diff hunks may be summarized inline; the full diff is
# always evidence, never inline.
_DIFF_SUMMARY_MAX_LINES = 20


# ---------------------------------------------------------------- parsing
_VERSION_RE = re.compile(r"Cisco IOS XE Software, Version\s+(\S+)", re.IGNORECASE)
_VERSION_FALLBACK_RE = re.compile(r"Version\s+(\S+)", re.IGNORECASE)
_SERIAL_INVENTORY_RE = re.compile(r"SN:\s*(\S+)", re.IGNORECASE)
_SERIAL_BOARD_RE = re.compile(r"Processor board ID\s+(\S+)", re.IGNORECASE)
_MODEL_RE = re.compile(r"Model Number\s*:\s*(\S+)", re.IGNORECASE)
# Inventory PID line, e.g. `PID: DRN-9300, VID: 1.0, SN: ...` — the
# model fallback when no "Model Number:" line is present (Drones
# routers never emit one; classic Cisco inventory uses PID too).
_MODEL_PID_RE = re.compile(r"PID:\s*(\S+)", re.IGNORECASE)
# show ip interface brief: Interface IP-Address OK? Method Status Protocol
_IP_BRIEF_RE = re.compile(
    r"^(\S+)\s+(\S+)\s+YES\s+\S+\s+(\S+(?:\s+\S+)?)\s+(\S+)\s*$", re.MULTILINE
)


def _try_ntc_parse(platform: str, command: str, output: str) -> Optional[Any]:
    """Parse with ntc-templates/textfsm if installed; None otherwise.

    A missing library or a missing template is NOT an error — the
    caller falls back to structured regex. The raw output is always
    kept as evidence either way.
    """
    try:
        from ntc_templates import parse_output
    except ImportError:
        return None
    try:
        return parse_output(platform=platform, command=command, data=output)
    except Exception:
        return None


def parse_show_version(output: str, device_type: str = "cisco_ios") -> dict[str, Any]:
    """Facts from ``show version``: version (+ platform/model/serial hints).

    Structured regex is the deterministic source for version/serial
    (the ntc-templates row shape varies by template version); the
    ntc-templates parse fills gaps (model) where it returns them.
    """
    facts: dict[str, Any] = {}
    match = _VERSION_RE.search(output) or _VERSION_FALLBACK_RE.search(output)
    if match:
        facts["version"] = match.group(1)
    match = _SERIAL_BOARD_RE.search(output)
    if match:
        facts["serial"] = match.group(1)
    parsed = _try_ntc_parse(device_type, "show version", output)
    if isinstance(parsed, list) and parsed:
        row = parsed[0]
        if isinstance(row, dict):
            if "version" not in facts and row.get("version"):
                facts["version"] = str(row["version"])
            if row.get("hardware"):
                facts["model"] = str(row["hardware"])
            if "serial" not in facts and row.get("serial"):
                serial = row["serial"]
                facts["serial"] = serial[0] if isinstance(serial, list) and serial else str(serial)
    return facts


def parse_show_inventory(output: str) -> dict[str, Any]:
    """Facts from ``show inventory``: serial (+ model)."""
    facts: dict[str, Any] = {}
    match = _SERIAL_INVENTORY_RE.search(output)
    if match:
        facts["serial"] = match.group(1)
    match = _MODEL_RE.search(output)
    if match:
        facts["model"] = match.group(1)
    else:
        # PID carries the model on Drones and classic Cisco output;
        # the trailing comma separates it from the VID field.
        pid = _MODEL_PID_RE.search(output)
        if pid:
            facts["model"] = pid.group(1).rstrip(",")
    return facts


def parse_ip_interface_brief(output: str, device_type: str = "cisco_ios") -> list[dict[str, Any]]:
    """Interfaces from ``show ip interface brief`` (ntc-templates or regex)."""
    parsed = _try_ntc_parse(device_type, "show ip interface brief", output)
    if isinstance(parsed, list) and parsed:
        interfaces = []
        for row in parsed:
            if not isinstance(row, dict):
                continue
            interfaces.append(
                {
                    "name": str(row.get("interface", "")),
                    "ipAddress": str(row.get("ip_address", "")),
                    "status": str(row.get("status", "")),
                    "protocol": str(row.get("proto", "")),
                }
            )
        if interfaces:
            return interfaces
    interfaces = []
    for match in _IP_BRIEF_RE.finditer(output):
        name, ip_address, status, protocol = match.groups()
        interfaces.append(
            {
                "name": name,
                "ipAddress": ip_address,
                "status": status.strip(),
                "protocol": protocol.strip(),
            }
        )
    return interfaces


def count_interfaces_up(interfaces: list[dict[str, Any]]) -> tuple[int, int]:
    up = sum(1 for i in interfaces if i.get("status", "").lower() == "up")
    return up, len(interfaces) - up


# ---------------------------------------------------------------- diffing
def compute_diff_counts(before: str, after: str) -> dict[str, Any]:
    """Line counts between two configs + the unified diff text.

    ``added`` / ``removed`` count added / removed lines; ``changed``
    counts replaced line-pairs (a ``replace`` opcode block contributes
    ``min(len(old), len(new))`` pairs — one old line changed into one
    new line). ``differs`` is True when anything differs.
    """
    before_lines = before.splitlines()
    after_lines = after.splitlines()
    matcher = difflib.SequenceMatcher(a=before_lines, b=after_lines, autojunk=False)
    added = removed = changed = 0
    for tag, i1, i2, j1, j2 in matcher.get_opcodes():
        if tag == "insert":
            added += j2 - j1
        elif tag == "delete":
            removed += i2 - i1
        elif tag == "replace":
            changed += min(i2 - i1, j2 - j1)
            added += (j2 - j1) - min(i2 - i1, j2 - j1)
            removed += (i2 - i1) - min(i2 - i1, j2 - j1)
    diff_text = "".join(
        difflib.unified_diff(
            before_lines,
            after_lines,
            fromfile="previous-backup",
            tofile="running-config",
            lineterm="\n",
        )
    )
    return {
        "added": added,
        "removed": removed,
        "changed": changed,
        "differs": bool(added or removed or changed),
        "diffText": diff_text,
    }


# ---------------------------------------------------------------- running
class CapabilityContext:
    """Everything one capability run needs (no globals, no files)."""

    def __init__(
        self,
        ci_id: str,
        platform: str,
        driver: Driver,
        evidence: EvidenceBuffer,
        read_timeout: float,
        previous_backup: Optional[dict[str, Any]] = None,
        cancel_check: Optional[Any] = None,
    ) -> None:
        self.ci_id = ci_id
        self.platform = platform
        self.driver = driver
        self.evidence = evidence
        self.read_timeout = read_timeout
        self.previous_backup = previous_backup
        self.cancel_check = cancel_check

    def cancelled(self) -> bool:
        return bool(self.cancel_check and self.cancel_check())


def _base_result(ctx: CapabilityContext) -> dict[str, Any]:
    return {
        "ciId": ctx.ci_id,
        "status": "completed",
        "failureKind": None,
        "failureCode": None,
        "evidenceRefs": [],
        "configHashes": {"before": None, "after": None},
        "timing": {"connectMs": None, "runMs": None},
        "summary": "",
        "details": {},
    }


def _check_structured_size(result: dict[str, Any]) -> Optional[dict[str, Any]]:
    """Enforce the 64 KiB per-target structured-result cap (§2.4).

    Returns an error result if the structured result is over the cap;
    the worker refuses to emit an over-limit result and fails the
    target naming the limit instead of truncating structured data.
    """
    import json

    size = len(json.dumps(result, ensure_ascii=False).encode("utf-8"))
    if size <= MAX_STRUCTURED_RESULT_BYTES:
        return None
    failed = dict(result)
    failed["status"] = "failed"
    failed["failureKind"] = "protocol-response"
    failed["failureCode"] = "WORKER_ERROR"
    failed["summary"] = "per-target structured result exceeded 64 KiB"
    failed["details"] = {"limit": "per-target-structured-result-64KiB", "sizeBytes": size}
    failed["evidenceRefs"] = []
    return failed


def run_capability(capability: str, ctx: CapabilityContext) -> dict[str, Any]:
    """Run one Step 16 capability against one target. Returns §4.4 result."""
    started = time.monotonic()
    result = _base_result(ctx)
    commands = COMMANDS.get(ctx.platform, {}).get(capability)
    if commands is None:
        result["status"] = "not-supported"
        result["summary"] = "capability %s is not supported on platform %s" % (capability, ctx.platform)
        result["details"] = {"reason": "unsupported-capability"}
        return result
    cancelled = False
    try:
        outputs: dict[str, str] = {}
        for command in commands:
            if ctx.cancelled():
                cancelled = True
                break
            outputs[command] = ctx.driver.run_command(command, ctx.read_timeout)
            # Inline rejection check, driver-independent: send_command()
            # does not raise on "% Invalid input" — the rejection is in
            # the output. NetmikoDriver checks too; this covers every
            # driver (including test doubles) at the capability layer.
            check_output_rejection(outputs[command])
    except BaseException as exc:  # driver errors map; anything else is a worker error
        code, kind, detail = map_driver_error(exc, phase="command")
        result["status"] = "failed"
        result["failureKind"] = kind
        result["failureCode"] = code
        result["summary"] = "capability %s failed: %s" % (capability, detail)
        result["details"] = {"failureDetail": detail}
        result["timing"]["runMs"] = int((time.monotonic() - started) * 1000)
        connect_ms = getattr(ctx.driver, "connect_ms", None)
        if isinstance(connect_ms, int):
            result["timing"]["connectMs"] = connect_ms
        return result
    if cancelled:
        # A cancel aborts between commands and reports what was done
        # as evidence, never as success — and never falls through to
        # a finish step that would overwrite the outcome.
        result["status"] = "failed"
        result["failureKind"] = "protocol-response"
        result["failureCode"] = "WORKER_ERROR"
        result["summary"] = "job cancelled by Core"
        result["details"] = {"reason": "cancelled"}
        result["timing"]["runMs"] = int((time.monotonic() - started) * 1000)
        return result
    result["timing"]["runMs"] = int((time.monotonic() - started) * 1000)
    connect_ms = getattr(ctx.driver, "connect_ms", None)
    if isinstance(connect_ms, int):
        result["timing"]["connectMs"] = connect_ms

    if capability == "inventory.collect":
        return _finish_guarded(_finish_inventory, ctx, result, outputs)
    if capability in ("config.fetch", "config.backup"):
        return _finish_guarded(_finish_config, ctx, result, outputs, is_backup=(capability == "config.backup"))
    if capability == "config.diff":
        return _finish_guarded(_finish_diff, ctx, result, outputs)
    result["status"] = "not-supported"
    result["summary"] = "capability %s is not implemented in Step 16" % capability
    return result


def _finish_guarded(finish, ctx, result, outputs, **kwargs):
    """Run a finish step; an over-limit evidence body fails the job
    with a named reason instead of escaping as a raw ValueError."""
    try:
        return finish(ctx, result, outputs, **kwargs)
    except ValueError as exc:
        if str(exc) == "evidence-too-large":
            result["status"] = "failed"
            result["failureKind"] = "protocol-response"
            result["failureCode"] = "WORKER_ERROR"
            result["summary"] = "evidence body exceeded the 10 MiB limit"
            result["details"] = {"reason": "evidence-too-large"}
            result["evidenceRefs"] = []
            return result
        raise


def _finish_inventory(ctx: CapabilityContext, result: dict[str, Any], outputs: dict[str, str]) -> dict[str, Any]:
    facts: dict[str, Any] = {"platform": ctx.platform}
    facts.update(parse_show_version(outputs.get("show version", "")))
    facts.update(parse_show_inventory(outputs.get("show inventory", "")))
    interfaces = parse_ip_interface_brief(outputs.get("show ip interface brief", ""))
    facts["interfaces"] = interfaces
    up, down = count_interfaces_up(interfaces)
    for command, output in outputs.items():
        name = command.replace(" ", "_") + ".txt"
        result["evidenceRefs"].append(ctx.evidence.write("output", name, output.encode("utf-8")))
    result["details"] = {"facts": facts}
    result["summary"] = "%d interfaces up, %d down" % (up, down)
    if facts.get("version"):
        result["summary"] += "; version %s" % facts["version"]
    if facts.get("serial"):
        result["summary"] += "; serial present"
    oversize = _check_structured_size(result)
    return oversize if oversize is not None else result


def _finish_config(
    ctx: CapabilityContext, result: dict[str, Any], outputs: dict[str, str], is_backup: bool
) -> dict[str, Any]:
    running = outputs.get("show running-config", "")
    startup = outputs.get("show startup-config", "")
    running_sha = hashlib.sha256(running.encode("utf-8")).hexdigest()
    startup_sha = hashlib.sha256(startup.encode("utf-8")).hexdigest()
    kind = "backup" if is_backup else "config"
    result["evidenceRefs"].append(ctx.evidence.write(kind, "running-config.txt", running.encode("utf-8")))
    if startup:
        result["evidenceRefs"].append(ctx.evidence.write(kind, "startup-config.txt", startup.encode("utf-8")))
    result["details"] = {
        "runningSha256": running_sha,
        "startupSha256": startup_sha if startup else None,
        "isBackup": is_backup,
    }
    if is_backup:
        result["details"]["backupSha256"] = running_sha
    result["summary"] = "running config fetched (%d bytes)" % len(running.encode("utf-8"))
    if startup:
        result["summary"] += "; startup config fetched (%d bytes)" % len(startup.encode("utf-8"))
    if is_backup:
        result["summary"] = "backup stored: " + result["summary"]
    oversize = _check_structured_size(result)
    return oversize if oversize is not None else result


def _finish_diff(ctx: CapabilityContext, result: dict[str, Any], outputs: dict[str, str]) -> dict[str, Any]:
    from molecule_relay.protocol import MAX_INLINE_BACKUP_BYTES

    running = outputs.get("show running-config", "")
    result["evidenceRefs"].append(ctx.evidence.write("config", "running-config.txt", running.encode("utf-8")))
    previous = ctx.previous_backup
    if not previous:
        result["details"] = {"differs": None, "note": "no-baseline"}
        result["summary"] = "no previous backup available; no baseline to compare"
        return result
    content = previous.get("backupContent")
    if content is None:
        result["details"] = {
            "differs": None,
            "note": "baseline-content-unavailable",
            "backupSha256": previous.get("backupSha256"),
        }
        result["summary"] = "previous backup hash known but content not supplied; no comparison"
        return result
    if len(content.encode("utf-8")) > MAX_INLINE_BACKUP_BYTES:
        result["status"] = "not-supported"
        result["details"] = {"reason": "backup-too-large", "backupSha256": previous.get("backupSha256")}
        result["summary"] = "previous backup exceeds the 256 KiB inline limit; comparison not supported"
        return result
    counts = compute_diff_counts(content, running)
    result["evidenceRefs"].append(ctx.evidence.write("diff", "running-vs-backup.diff", counts["diffText"].encode("utf-8")))
    result["details"] = {
        "differs": counts["differs"],
        "added": counts["added"],
        "removed": counts["removed"],
        "changed": counts["changed"],
        "backupSha256": previous.get("backupSha256"),
    }
    if counts["differs"]:
        result["summary"] = "running config differs from backup: +%d/-%d/~%d lines" % (
            counts["added"],
            counts["removed"],
            counts["changed"],
        )
    else:
        result["summary"] = "running config matches the previous backup"
    oversize = _check_structured_size(result)
    return oversize if oversize is not None else result
