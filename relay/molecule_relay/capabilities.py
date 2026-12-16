"""Step 16 capabilities (Relay Design §4.1; Device Model §6) + Step 17
``precheck.run`` (Checks Design §6).

Step 16 implements the four READ-ONLY capabilities only. No capability
writes to a device, needs a plan, or takes free-form commands: every
command a capability sends is a fixed string from the table below.
A capability the platform does not support is reported as
``not-supported`` with the reason — never simulated.

Step 17 adds ``precheck.run``: it runs a check pack's ``pre`` phase
(read-only) — collecting each check's ``collect`` capability and
parsing it with the engine-resolved TextFSM template — and returns
per-check collections. The worker NEVER evaluates assertions;
evaluation is engine-side.

Verify loop (#1, D-V4/V6) adds ``verify.run``: the same collect +
parse path for a pack's ``post`` phase. The worker still never
evaluates, never compares against the pinned pre-run snapshots, and
never soaks — compare, verdict, and soak scheduling are engine-side.
A redacted parse-debug payload is attached to a failed/empty parse
ONLY when the job message explicitly requests it (``parseDebug:
true``, the Test Lab / authoring flow); production check runs never
carry it.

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

from molecule_relay.drivers import (
    DEVICE_TYPE_BY_PLATFORM,
    CommandRejected,
    Driver,
    check_output_rejection,
    map_driver_error,
)
from molecule_relay.evidence import EvidenceBuffer
from molecule_relay.failures import detect_command_rejection
from molecule_relay.redaction import scrub_text
from molecule_relay.protocol import MAX_STRUCTURED_RESULT_BYTES
from molecule_relay.textfsm_parse import (
    TEMPLATE_HASH_MISMATCH,
    ParserRuntimeNotInstalled,
    TemplateHashMismatch,
    parse_with_template,
    sha256_hex,
    verify_template_hash,
)

# Step 16 capability set, per platform (Device Model §6 — IOS-XE row
# is the only seeded one), plus Step 17 ``precheck.run`` (Checks
# Design §6.1) on both seeded platforms, plus FortiOS (issue #17, v0,
# EXPERIMENTAL — Drones emulator only, NOT verified against a physical
# FortiGate; see EXPERIMENTAL_PLATFORMS below and plan §13).
CAPABILITIES_BY_PLATFORM: dict[str, set[str]] = {
    "ios-xe": {"inventory.collect", "config.fetch", "config.backup", "config.diff", "precheck.run", "verify.run", "config.apply"},
    "eos": {"inventory.collect", "config.fetch", "config.backup", "config.diff", "precheck.run", "verify.run", "config.apply"},
    # FortiOS v0: the same read-only lab set as ios-xe/eos.
    # `config.diff` is in the worker set (as for ios-xe/eos) but the
    # engine's submit gate excludes it from dispatch in Step 17 (it
    # needs a plan — Step 18); that asymmetry is pre-existing.
    "fortios": {"inventory.collect", "config.fetch", "config.backup", "config.diff", "precheck.run", "verify.run"},
}

# Check-run capabilities sharing the collect + parse path
# (`_run_precheck`): Step 17 `precheck.run` (pack `pre` phase) and
# verify-loop `verify.run` (pack `post` phase, D-V4). Both are
# read-only; neither evaluates assertions in the worker.
CHECK_RUN_CAPABILITIES: frozenset[str] = frozenset({"precheck.run", "verify.run"})

# Platforms whose support is EXPERIMENTAL: lab-verified only, never
# production evidence. The marking is informational — it does not
# block lab jobs — but the verification report and the
# device_platform_capabilities row must state it plainly (plan §13).
EXPERIMENTAL_PLATFORMS: set[str] = {"fortios"}

# FortiOS backup: `execute backup config flash <file>` writes a file
# to device flash — the backup itself, but under the "no
# configuration-changing commands" boundary it is an explicit,
# recorded exception (review-approved 2026-12-04), not a
# classification. Fixed filename: one file per device flash,
# overwritten per backup (the FortiOS-native behaviour for a fixed
# name); the content evidence + sha are what the engine stores and
# compares, so the fixed name does not affect correctness. The
# filename argument is MANDATORY — the bare command is a parse error
# on FortiOS (verified live against DRN-FGT).
FORTIOS_BACKUP_FILENAME = "molecule-backup.conf"
FORTIOS_BACKUP_COMMAND = "execute backup config flash " + FORTIOS_BACKUP_FILENAME

# Fixed command tables per capability per platform. There is no
# capability that takes arbitrary CLI text.
COMMANDS: dict[str, dict[str, list[str]]] = {
    "ios-xe": {
        "inventory.collect": ["show version", "show inventory", "show ip interface brief"],
        "config.fetch": ["show running-config", "show startup-config"],
        "config.backup": ["show running-config", "show startup-config"],
        "config.diff": ["show running-config"],
    },
    "eos": {
        "inventory.collect": ["show version", "show inventory", "show ip interface brief"],
        "config.fetch": ["show running-config", "show startup-config"],
        "config.backup": ["show running-config", "show startup-config"],
        "config.diff": ["show running-config"],
    },
    # FortiOS (issue #17, v0): `get system status` + `get system
    # interface` are the inventory pair (FortiOS has no `show
    # inventory` / `show version`); `show full-configuration` is the
    # running-config equivalent (no `show startup-config` on FortiOS).
    # config.backup runs the device-side snapshot FIRST (the
    # recorded flash-write exception, see FORTIOS_BACKUP_COMMAND),
    # then fetches the content for the evidence + sha.
    "fortios": {
        "inventory.collect": ["get system status", "get system interface"],
        "config.fetch": ["show full-configuration"],
        "config.backup": [FORTIOS_BACKUP_COMMAND, "show full-configuration"],
        "config.diff": ["show full-configuration"],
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
# EOS show version (verified against real Drones EOS output,
# relay/tests/fixtures/drones_eos_show_version.txt):
#   Drones DRN-7050X
#   Hardware version:    01.01
#   Serial number:       DRN7050X738138
#   Software image version: Drones EOS-flavour 1.0.0
# The ntc-templates arista_eos show-version template does NOT parse
# this output (TextFSMError on the first line), so the EOS facts come
# from these regexes alone.
_EOS_VERSION_RE = re.compile(r"Software image version:\s+(?:.*\s)?(\S+)\s*$", re.MULTILINE)
_EOS_SERIAL_RE = re.compile(r"Serial number:\s*(\S+)", re.IGNORECASE)
_EOS_MODEL_RE = re.compile(r"^Drones\s+(DRN-\S+)\s*$", re.MULTILINE)
# Drones IOS-XE model line: "Drones DRN-9300 (revision 1.0) with ...".
# Classic Cisco has no equivalent single line; ntc ``hardware`` covers
# it there (empty for Drones output).
_MODEL_DRONES_RE = re.compile(r"^Drones\s+(DRN-\S+)\s+\(revision", re.MULTILINE)
# EOS show ip interface brief (verified against real Drones EOS output,
# relay/tests/fixtures/drones_eos_show_ip_interface_brief.txt):
#   Address
#   Interface   IP Address  Status  Protocol   MTU    Owner
#   ----------- ----------- ------- --------- ------- -------
#   Ethernet1   unassigned  up      up        9214
#   Loopback0   unassigned  up      up        65535   Lo0
# The IP token is the raw device token (``unassigned`` or CIDR form
# such as ``10.0.0.1/24``); the Owner column is optional. The header
# and dashes rows cannot match: the MTU group requires digits.
_IP_BRIEF_EOS_RE = re.compile(
    r"^(\S+)\s+(\S+)\s+(\S+)\s+(\S+)\s+(\d+)(?:\s+(\S+))?\s*$", re.MULTILINE
)


# ---------------------------------------------------------------- FortiOS
# (issue #17, v0). Verified against the real Drones DRN-FGT output
# (relay/tests/fixtures/drones_fortios_get_system_status.txt and
# drones_fortios_get_system_interface.txt, captured live 2026-12-04):
#   Version: DRN-FGT v7.4.1,build2463,230830 (GA.F)
#   Serial-Number: DRN-FGT-000001
#   Hostname: DRN-FGT
#   Operation Mode: NAT
#   Current virtual domain: root
#   Max number of virtual domains: 10
#   Virtual domains status: 1 in NAT mode, 0 in TP mode
#   Virtual domain configuration: disable
#   FIPS-CC mode: disable
#   Current HA mode: standalone          (clustered: "a-a, master" / "a-p, backup")
#   Branch point: 2463
#   Release Version Information: 7.4.1
#   BIOS version: 05000000
# Volatile lines (System time, Uptime, Firewall policies, Last reboot
# reason) are NEVER parsed into facts — they would report drift on
# every re-run. They remain in the raw evidence text only.
_FORTIOS_VERSION_RE = re.compile(r"^Version:\s+(\S+)\s+(.+?)\s*$", re.MULTILINE)
_FORTIOS_VERSION_SINGLE_RE = re.compile(r"^Version:\s+(\S+)\s*$", re.MULTILINE)
_FORTIOS_SERIAL_RE = re.compile(r"^Serial-Number:\s+(\S+)", re.MULTILINE)
_FORTIOS_HOSTNAME_RE = re.compile(r"^Hostname:\s+(\S+)", re.MULTILINE)
_FORTIOS_OPERATION_MODE_RE = re.compile(r"^Operation Mode:\s+(\S+)", re.MULTILINE)
_FORTIOS_VDOM_CURRENT_RE = re.compile(r"^Current virtual domain:\s+(\S+)", re.MULTILINE)
_FORTIOS_VDOM_MAX_RE = re.compile(r"^Max number of virtual domains:\s+(\d+)", re.MULTILINE)
_FORTIOS_VDOM_STATUS_RE = re.compile(r"^Virtual domains status:\s+(.+?)\s*$", re.MULTILINE)
_FORTIOS_VDOM_CONFIG_RE = re.compile(r"^Virtual domain configuration:\s+(\S+)", re.MULTILINE)
_FORTIOS_FIPS_RE = re.compile(r"^FIPS-CC mode:\s+(\S+)", re.MULTILINE)
# HA mode: the raw field carries a ", <role>" suffix on clustered
# units ("a-a, master"); the MODE token only is the parsed value
# (the pack's ha-mode-known assert domain applies to it); the role
# is captured separately. "standalone" has no suffix.
_FORTIOS_HA_MODE_RE = re.compile(r"^Current HA mode:\s+([a-z-]+)(?:,\s+(\w+))?\s*$", re.MULTILINE)
_FORTIOS_BRANCH_RE = re.compile(r"^Branch point:\s+(\d+)", re.MULTILINE)
_FORTIOS_RELEASE_RE = re.compile(r"^Release Version Information:\s+(\S+)", re.MULTILINE)
_FORTIOS_BIOS_RE = re.compile(r"^BIOS version:\s+(\S+)", re.MULTILINE)
# get system interface: one "== [ <name> ]" header line, then a single
# long "name: … mode: … ip: … status: …" line per interface.
# `allowaccess` may be ABSENT (port3 has none) — the field is
# optional. `speed` is the CONFIGURED speed (FortiOS `set speed` is a
# config setting; the negotiated speed lives in `get system interface
# physical` / `get hardware nic`, which v0 never collects — so it
# cannot become false drift on link renegotiation).
_FORTIOS_IFACE_BLOCK_RE = re.compile(r"^== \[\s*(\S+)\s*\]\s*\n(name:.*)$", re.MULTILINE)
_FORTIOS_IFACE_FIELD_RES = {
    "name": re.compile(r"(?:^|\s)name:\s+(\S+)"),
    "mode": re.compile(r"(?:^|\s)mode:\s+(\S+)"),
    "ip": re.compile(r"(?:^|\s)ip:\s+(\S+)\s+(\S+)"),
    "status": re.compile(r"(?:^|\s)status:\s+(\S+)"),
    "type": re.compile(r"(?:^|\s)type:\s+(\S+)"),
    "mtu": re.compile(r"(?:^|\s)mtu:\s+(\d+)"),
    "speed": re.compile(r"(?:^|\s)speed:\s+(\S+)"),
    "allowaccess": re.compile(r"(?:^|\s)allowaccess:\s+(.+?)(?:\s+role:|\s*$)"),
    "role": re.compile(r"(?:^|\s)role:\s+(\S+)"),
}


def parse_get_system_status(output: str) -> dict[str, Any]:
    """Facts from FortiOS ``get system status`` (issue #17).

    Identity decision (plan §3.1, review-confirmed): the model is the
    FIRST token of the ``Version:`` line (FortiOS renders
    ``<model> v<version>,build<build>`` by vendor format); ``os_version``
    is the remainder of the line after the model token, so a firmware
    upgrade shows up as facts drift. The serial comes only from
    ``Serial-Number:``. A field the device did not report is ABSENT
    (partial collection) — never invented; the engine refuses a facts
    object without identity fail-closed (FACTS_INVALID). If the
    Version line is absent or unparseable, model and os_version are
    both omitted.
    """
    facts: dict[str, Any] = {}
    match = _FORTIOS_VERSION_RE.search(output)
    if match:
        first, rest = match.group(1), match.group(2)
        if re.match(r"^v\d", first):
            # No model token — the line starts with the version itself.
            facts["version"] = first
        else:
            facts["model"] = first
            facts["version"] = rest
    else:
        single = _FORTIOS_VERSION_SINGLE_RE.search(output)
        if single:
            facts["version"] = single.group(1)
    for key, pattern in (
        ("serial", _FORTIOS_SERIAL_RE),
        ("hostname", _FORTIOS_HOSTNAME_RE),
        ("operation_mode", _FORTIOS_OPERATION_MODE_RE),
        ("current_virtual_domain", _FORTIOS_VDOM_CURRENT_RE),
        ("max_virtual_domains", _FORTIOS_VDOM_MAX_RE),
        ("virtual_domains_status", _FORTIOS_VDOM_STATUS_RE),
        ("virtual_domain_configuration", _FORTIOS_VDOM_CONFIG_RE),
        ("fips_cc_mode", _FORTIOS_FIPS_RE),
        ("branch_point", _FORTIOS_BRANCH_RE),
        ("release_version", _FORTIOS_RELEASE_RE),
        ("bios_version", _FORTIOS_BIOS_RE),
    ):
        found = pattern.search(output)
        if found:
            facts[key] = found.group(1)
    ha = _FORTIOS_HA_MODE_RE.search(output)
    if ha:
        facts["ha_mode"] = ha.group(1)
        if ha.group(2):
            facts["ha_role"] = ha.group(2)
    return facts


def parse_get_system_interface(output: str) -> list[dict[str, Any]]:
    """Interfaces from FortiOS ``get system interface`` (issue #17).

    One row per interface: name, mode, ip_address (+ netmask),
    status, type, mtu, speed (configured), role, allowaccess ("" when
    the device reports none — port3 has no allowaccess field).
    """
    interfaces: list[dict[str, Any]] = []
    for block in _FORTIOS_IFACE_BLOCK_RE.finditer(output):
        _header_name, line = block.groups()
        row: dict[str, Any] = {"name": "", "ip_address": "", "netmask": "", "status": ""}

        def _field(key: str) -> Optional[str]:
            found = _FORTIOS_IFACE_FIELD_RES[key].search(line)
            return found.group(1) if found else None

        name = _field("name")
        if name:
            row["name"] = name
        ip = _FORTIOS_IFACE_FIELD_RES["ip"].search(line)
        if ip:
            row["ip_address"] = ip.group(1)
            row["netmask"] = ip.group(2)
        for key in ("mode", "status", "type", "mtu", "speed", "role"):
            value = _field(key)
            row[key] = value if value is not None else ""
        row["allowaccess"] = _field("allowaccess") or ""
        interfaces.append(row)
    return interfaces


def _try_ntc_parse(platform: str, command: str, output: str) -> Optional[Any]:
    """Parse with ntc-templates/textfsm if installed; None otherwise.

    A missing library or a missing template is NOT an error — the
    caller falls back to structured regex. The raw output is always
    kept as evidence either way.

    NOTE (Step 17): the import is ``ntc_templates.parse.parse_output``.
    ``ntc_templates`` exports no ``parse_output`` at package top level
    (its ``__init__`` exposes only ``__version__``), so the Step 16
    spelling ``from ntc_templates import parse_output`` raised
    ImportError on every call and this function ALWAYS returned None —
    all Step 16 parsing was regex-only. Fixed here and verified
    against real Drones output (arista_eos ``show ip interface brief``
    parses; arista_eos ``show version`` raises TextFSMError, so the
    EOS version facts stay regex-only).
    """
    try:
        from ntc_templates.parse import parse_output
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
    EOS (``arista_eos``) has its own regex variant against the real
    Drones EOS output — the ntc arista_eos show-version template
    cannot parse it — and returns model + serial as facts.
    """
    facts: dict[str, Any] = {}
    if device_type == "arista_eos":
        match = _EOS_VERSION_RE.search(output)
        if match:
            facts["version"] = match.group(1)
        match = _EOS_SERIAL_RE.search(output)
        if match:
            facts["serial"] = match.group(1)
        match = _EOS_MODEL_RE.search(output)
        if match:
            facts["model"] = match.group(1)
    else:
        match = _VERSION_RE.search(output) or _VERSION_FALLBACK_RE.search(output)
        if match:
            facts["version"] = match.group(1)
        match = _SERIAL_BOARD_RE.search(output)
        if match:
            facts["serial"] = match.group(1)
        match = _MODEL_DRONES_RE.search(output)
        if match:
            facts["model"] = match.group(1)
    parsed = _try_ntc_parse(device_type, "show version", output)
    if isinstance(parsed, list) and parsed:
        row = parsed[0]
        if isinstance(row, dict):
            if "version" not in facts and row.get("version"):
                facts["version"] = str(row["version"])
            if "model" not in facts and row.get("hardware"):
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


def _parse_ip_brief_eos_regex(output: str) -> list[dict[str, Any]]:
    """EOS regex fallback for the Drones ``show ip interface brief`` shape.

    Only used when the ntc-templates arista_eos parse returns nothing
    (missing library, missing template, or an output variant the
    template rejects). Header, separator, and the leading ``Address``
    line cannot match (the MTU group requires digits).
    """
    interfaces = []
    for match in _IP_BRIEF_EOS_RE.finditer(output):
        name, ip_address, status, protocol, _mtu, _owner = match.groups()
        interfaces.append(
            {
                "name": name,
                "ipAddress": ip_address,
                "status": status.strip(),
                "protocol": protocol.strip(),
            }
        )
    return interfaces


def parse_ip_interface_brief(output: str, device_type: str = "cisco_ios") -> list[dict[str, Any]]:
    """Interfaces from ``show ip interface brief`` (ntc-templates or regex).

    EOS (``arista_eos``): the ntc arista_eos template parses the real
    Drones EOS output (verified live); the EOS regex is the fallback
    for the same table shape.
    """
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
                    # ntc names the column "proto" (cisco_ios) or
                    # "protocol" (arista_eos).
                    "protocol": str(row.get("proto") or row.get("protocol") or ""),
                }
            )
        if interfaces:
            return interfaces
    if device_type == "arista_eos":
        return _parse_ip_brief_eos_regex(output)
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
        checks: Optional[list[dict[str, Any]]] = None,
        templates: Optional[list[dict[str, Any]]] = None,
        parameters: Optional[dict[str, Any]] = None,
        parse_debug: bool = False,
        apply: Optional[dict[str, Any]] = None,
        transport: Optional[str] = None,
    ) -> None:
        self.ci_id = ci_id
        self.platform = platform
        self.driver = driver
        self.evidence = evidence
        self.read_timeout = read_timeout
        self.previous_backup = previous_backup
        self.cancel_check = cancel_check
        # Step 17 precheck.run only: the check specs, the engine-resolved
        # templates, and the (already parameter-substituted) parameters.
        # The worker never guesses these — the job message must carry
        # them (envelope.validate_job_message enforces it).
        self.checks = list(checks) if checks else []
        self.templates = list(templates) if templates else []
        self.parameters = dict(parameters) if isinstance(parameters, dict) else {}
        # Verify loop V6: redacted parse-debug payloads are Test Lab
        # only. The engine sets this (job message `parseDebug: true`)
        # solely for checks.pack.test / authoring runs; it defaults
        # off so a production precheck/verify run can never carry a
        # debug excerpt.
        self.parse_debug = parse_debug is True
        self.apply = apply
        # Endpoint transport for THIS job (ssh|tcp-cli|eapi); error
        # mapping is transport-aware for every capability.
        self.transport = transport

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
    """Run one capability against one target. Returns §4.4 result.

    ``precheck.run`` (Step 17) and ``verify.run`` (verify loop D-V4)
    do not use the fixed COMMANDS table: their commands come from the
    checks' ``collect`` values, so they are dispatched before the
    table lookup below, to the one shared collect + parse path.
    """
    started = time.monotonic()
    result = _base_result(ctx)
    if capability in CHECK_RUN_CAPABILITIES:
        try:
            return _run_precheck(ctx, result, started, capability=capability)
        except TemplateHashMismatch as exc:
            # Fail-closed: a template whose body does not match its
            # envelope hash refuses the whole job (Design §7.5). No
            # partial collections are returned.
            result["status"] = "failed"
            result["failureKind"] = "protocol-response"
            result["failureCode"] = TEMPLATE_HASH_MISMATCH
            result["summary"] = "template hash mismatch: %s" % exc.template_id
            result["details"] = {"templateId": exc.template_id}
            result["timing"]["runMs"] = int((time.monotonic() - started) * 1000)
            connect_ms = getattr(ctx.driver, "connect_ms", None)
            if isinstance(connect_ms, int):
                result["timing"]["connectMs"] = connect_ms
            return result
        except BaseException as exc:  # connect/auth/transport failure mid-run
            code, kind, detail = map_driver_error(exc, phase="command", transport=ctx.transport)
            result["status"] = "failed"
            result["failureKind"] = kind
            result["failureCode"] = code
            result["summary"] = "%s failed: %s" % (capability, detail)
            result["details"] = {"failureDetail": detail}
            result["timing"]["runMs"] = int((time.monotonic() - started) * 1000)
            connect_ms = getattr(ctx.driver, "connect_ms", None)
            if isinstance(connect_ms, int):
                result["timing"]["connectMs"] = connect_ms
            return result
    if capability == "config.apply":
        return _run_apply(ctx, result, started)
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
        code, kind, detail = map_driver_error(exc, phase="command", transport=ctx.transport)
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


def _run_apply(ctx: CapabilityContext, result: dict[str, Any], started: float) -> dict[str, Any]:
    """#86 config.apply: typed ops only, shadow never mutates.

    Shadow: fetch running, render typed ops, return diff + backup
    hash, applied=false. Real (canary only, engine-gated flag):
    backup hash -> run_config(rendered lines) -> re-fetch ->
    post-check expected lines; mismatch is failed/unknown, never
    success, never blind rollback.
    """
    from molecule_relay.apply_ops import ApplyOpError, absent_lines, expected_lines, render_ops, validate_apply

    def done(status, summary, details, code=None):
        result["status"] = status
        result["summary"] = summary
        result["details"] = details
        if code:
            result["failureKind"] = "command-acceptance"
            result["failureCode"] = code
        result["timing"]["runMs"] = int((time.monotonic() - started) * 1000)
        return result

    try:
        spec = validate_apply(ctx.apply)
        lines = render_ops(ctx.platform, spec["ops"])
    except ApplyOpError as exc:
        return done("failed", f"config.apply refused: {exc}", {"reason": "typed-op-validation"}, "COMMAND_REJECTED")
    try:
        before = ctx.driver.run_command("show running-config", ctx.read_timeout)
        check_output_rejection(before)
    except BaseException as exc:
        code, kind, detail = map_driver_error(exc, phase="command", transport=ctx.transport)
        result["failureKind"] = kind
        return done("failed", f"config.apply backup fetch failed: {detail}",
                    {"failureDetail": detail}, code)
    backup_hash = hashlib.sha256(before.encode()).hexdigest()
    result["configHashes"]["before"] = "sha256:" + backup_hash
    missing = [l for l in expected_lines(ctx.platform, spec["ops"]) if l not in before]
    details = {"mode": spec["mode"], "canary": spec["canary"], "ops": spec["ops"],
               "renderedLines": lines, "backupSha256": backup_hash,
               "diffLines": missing, "applied": False}
    if spec["mode"] == "shadow":
        return done("completed",
                    f"shadow apply: {len(missing)} line(s) would change; nothing mutated",
                    details)
    if ctx.cancelled():
        return done("failed", "job cancelled before apply; nothing mutated",
                    {**details, "reason": "cancelled"}, "WORKER_ERROR")
    try:
        ctx.driver.run_config(lines, ctx.read_timeout)
        after = ctx.driver.run_command("show running-config", ctx.read_timeout)
    except BaseException as exc:
        code, kind, detail = map_driver_error(exc, phase="command", transport=ctx.transport)
        result["failureKind"] = kind
        return done("failed",
                    f"config.apply outcome unknown after dispatch: {detail}; reconcile, never blind retry",
                    {**details, "outcome": "unknown", "failureDetail": detail}, code)
    result["configHashes"]["after"] = "sha256:" + hashlib.sha256(after.encode()).hexdigest()
    still = [l for l in expected_lines(ctx.platform, spec["ops"]) if l not in after]
    still += [f"still present: {l}" for l in absent_lines(ctx.platform, spec["ops"]) if l in after]
    if still:
        return done("failed",
                    "post-check failed: expected lines absent after apply; outcome unknown, reconcile",
                    {**details, "applied": True, "outcome": "unknown", "missingAfter": still},
                    "POSTCHECK_FAILED")
    return done("completed", "applied via Relay typed ops; backup hash recorded, post-check passed",
                {**details, "applied": True, "postcheck": "passed"})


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


# ---------------------------------------------------------------------------
# Three-layer inventory facts (Relay Design §4.4, issue #13).
# The facts object is a versioned envelope plus three layers:
#   common — normalized fields with genuinely cross-vendor semantics
#     (hostname, model, serial_number, os_version, interfaces and
#     state, management addresses, hardware + software inventory);
#   vendor_specific — fields that only exist on particular
#     vendors/platforms, namespaced by vendor and platform
#     (cisco.ios-xe, arista.eos; future juniper.junos, nokia.srlinux,
#     fortinet.fortios), never forced into artificial common fields;
#   source — the original collected data (per-command parser outputs)
#     plus collection provenance, so nothing is lost when new
#     platforms or parser capabilities arrive. Raw command TEXT stays
#     in evidence, never in facts.
# Stages are separate: collection (the ``outputs`` dict, gathered by
# run_capability) -> parsing (regex + ntc rows per command) ->
# normalization (common) -> namespacing (vendor_specific leftovers)
# -> retention (source.raw_inventory). Nothing is invented: a field
# the device did not report is absent (partial collection), and the
# engine — not the worker — validates the result (a facts object
# without identity is refused there, fail-closed).
# ---------------------------------------------------------------------------
FACTS_SCHEMA_VERSION = 1
VENDOR_BY_PLATFORM = {"ios-xe": "cisco", "eos": "arista", "fortios": "fortinet"}
# Per-platform inventory commands (issue #17: FortiOS collects
# `get system status` + `get system interface` — FortiOS has no
# `show version` / `show inventory` / `show ip interface brief`).
FACTS_COMMANDS_BY_PLATFORM: dict[str, list[str]] = {
    "ios-xe": ["show version", "show inventory", "show ip interface brief"],
    "eos": ["show version", "show inventory", "show ip interface brief"],
    "fortios": ["get system status", "get system interface"],
}


def _as_str(value: Any) -> Optional[str]:
    """A parser value as a non-empty string (ntc rows sometimes wrap
    a scalar in a one-element list); None when absent/empty."""
    if isinstance(value, list):
        value = value[0] if value else None
    if isinstance(value, str) and value.strip():
        return value
    return None


def _leftover_fields(row: dict[str, Any], consumed: set[str]) -> dict[str, Any]:
    """Fields of a parser row that were NOT normalized into common:
    preserved verbatim under vendor_specific (unknown-field
    preservation). Empty strings/lists carry no information and are
    dropped."""
    out: dict[str, Any] = {}
    for key, val in row.items():
        if key in consumed:
            continue
        if isinstance(val, str) and not val.strip():
            continue
        if isinstance(val, list) and not val:
            continue
        out[key] = val
    return out


def build_inventory_facts(platform: str, outputs: dict[str, str], device_type: str) -> dict[str, Any]:
    """Build the three-layer inventory facts object (schema v1) from
    the collected command outputs."""
    if platform == "fortios":
        return _build_inventory_facts_fortios(outputs)
    version_facts = parse_show_version(outputs.get("show version", ""), device_type)
    inventory_facts = parse_show_inventory(outputs.get("show inventory", ""))
    interfaces = parse_ip_interface_brief(outputs.get("show ip interface brief", ""), device_type)
    version_rows = _try_ntc_parse(device_type, "show version", outputs.get("show version", ""))
    inventory_rows = _try_ntc_parse(device_type, "show inventory", outputs.get("show inventory", ""))

    vendor = VENDOR_BY_PLATFORM.get(platform, platform)
    model = inventory_facts.get("model") or version_facts.get("model")
    serial = inventory_facts.get("serial") or version_facts.get("serial")
    os_version = version_facts.get("version")

    common: dict[str, Any] = {}
    if model:
        common["model"] = model
    if serial:
        common["serial_number"] = serial
    if os_version:
        common["os_version"] = os_version
    common["interfaces"] = [
        {
            "name": i.get("name", ""),
            "ip_address": i.get("ipAddress", ""),
            "status": i.get("status", ""),
            "protocol": i.get("protocol", ""),
        }
        for i in interfaces
    ]
    # Management addresses are derived from the interface brief: the
    # device-reported address tokens, excluding "unassigned" and
    # "0.0.0.0" (FortiOS reports 0.0.0.0 for an interface with no
    # address configured; ios-xe/eos briefs never emit that token, so
    # the extension has no effect on them). CIDR form is kept as
    # reported, never stripped.
    common["management_addresses"] = sorted(
        {
            i["ip_address"]
            for i in common["interfaces"]
            if i["ip_address"] and i["ip_address"] not in ("unassigned", "0.0.0.0")
        }
    )
    # Hardware inventory: the ntc inventory rows when available
    # (name/pid/vid/sn/descr), else one entry from the flat facts.
    hardware: list[dict[str, Any]] = []
    if isinstance(inventory_rows, list):
        for row in inventory_rows:
            if not isinstance(row, dict):
                continue
            entry: dict[str, Any] = {}
            if _as_str(row.get("name")):
                entry["name"] = _as_str(row.get("name"))
            if _as_str(row.get("pid")):
                entry["model"] = _as_str(row.get("pid"))
            if _as_str(row.get("sn")):
                entry["serial_number"] = _as_str(row.get("sn"))
            if _as_str(row.get("vid")):
                entry["hardware_revision"] = _as_str(row.get("vid"))
            if _as_str(row.get("descr")):
                entry["description"] = _as_str(row.get("descr"))
            if entry:
                hardware.append(entry)
    if not hardware and (model or serial):
        entry = {}
        if model:
            entry["model"] = model
        if serial:
            entry["serial_number"] = serial
        hardware.append(entry)
    if hardware:
        common["hardware_inventory"] = hardware
    if os_version:
        common["software_inventory"] = [{"name": platform, "version": os_version}]
    # Hostname: the ntc show-version row carries it on classic Cisco
    # output; Drones output has none, so it stays absent (partial
    # collection) rather than invented.
    if isinstance(version_rows, list) and version_rows:
        row0 = version_rows[0]
        if isinstance(row0, dict) and _as_str(row0.get("hostname")):
            common["hostname"] = _as_str(row0.get("hostname"))

    # Vendor-specific: ntc row fields NOT consumed into common,
    # namespaced by vendor + platform. Empty today on platforms
    # whose rows decompose fully into common (e.g. EOS); the
    # namespace is still present so parsers can grow into it
    # without reshaping the contract.
    vendor_ns: dict[str, Any] = {}
    if isinstance(version_rows, list) and version_rows:
        row0 = version_rows[0]
        if isinstance(row0, dict):
            left = _leftover_fields(row0, {"version", "hardware", "serial", "hostname"})
            if left:
                vendor_ns["show_version"] = left
    if isinstance(inventory_rows, list):
        left_rows = [
            _leftover_fields(row, {"name", "pid", "vid", "sn", "descr"})
            for row in inventory_rows
            if isinstance(row, dict)
        ]
        left_rows = [r for r in left_rows if r]
        if left_rows:
            vendor_ns["show_inventory"] = left_rows
    vendor_specific = {vendor: {platform: vendor_ns}}

    return {
        "schema_version": FACTS_SCHEMA_VERSION,
        "vendor": vendor,
        "platform": platform,
        "common": common,
        "vendor_specific": vendor_specific,
        "source": {
            "collection_method": "ssh",
            "commands": list(FACTS_COMMANDS_BY_PLATFORM.get(platform, [])),
            "raw_inventory": {
                "show_version": {"regex_facts": version_facts, "ntc_rows": version_rows},
                "show_inventory": {"regex_facts": inventory_facts, "ntc_rows": inventory_rows},
                "show_ip_interface_brief": interfaces,
            },
        },
    }


def _build_inventory_facts_fortios(outputs: dict[str, str]) -> dict[str, Any]:
    """The FortiOS producer of the three-layer facts contract (issue
    #17, plan §3.2). Same contract, different producer: identity from
    ``get system status`` (first-token model, remainder os_version,
    Serial-Number only), interfaces from ``get system interface``.
    ``common.interfaces[].protocol`` is ``""`` — FortiOS interfaces
    have no protocol concept; role/mode/type/mtu/speed/allowaccess
    live in ``vendor_specific``, never forced into ``common``.
    ``ntc_rows`` is ``None``: there is no ntc-templates fortinet row
    to use and regex is the deterministic source (EOS ``show version``
    precedent). ``source.vdom_scope`` records the §3.3 scope on every
    collection (v0 is root/global VDOM only).
    """
    status = parse_get_system_status(outputs.get("get system status", ""))
    interfaces = parse_get_system_interface(outputs.get("get system interface", ""))
    model = status.get("model")
    serial = status.get("serial")
    os_version = status.get("version")

    common: dict[str, Any] = {}
    if model:
        common["model"] = model
    if serial:
        common["serial_number"] = serial
    if os_version:
        common["os_version"] = os_version
    if status.get("hostname"):
        common["hostname"] = status["hostname"]
    common["interfaces"] = [
        {
            "name": i.get("name", ""),
            "ip_address": i.get("ip_address", ""),
            "status": i.get("status", ""),
            "protocol": "",
        }
        for i in interfaces
    ]
    common["management_addresses"] = sorted(
        {
            i["ip_address"]
            for i in common["interfaces"]
            if i["ip_address"] and i["ip_address"] not in ("unassigned", "0.0.0.0")
        }
    )
    hardware: list[dict[str, Any]] = []
    if model or serial:
        entry: dict[str, Any] = {}
        if model:
            entry["model"] = model
        if serial:
            entry["serial_number"] = serial
        hardware.append(entry)
    if hardware:
        common["hardware_inventory"] = hardware
    if os_version:
        common["software_inventory"] = [{"name": "fortios", "version": os_version}]

    # Vendor-specific: the status fields NOT normalized into common,
    # plus the full per-interface rows (including the configured
    # `speed` — review finding 4: the template and the §3.2 example
    # agree on it). Volatile fields (System time, Uptime, Firewall
    # policies, Last reboot reason) never enter facts.
    status_vs: dict[str, Any] = {}
    for key in (
        "operation_mode",
        "current_virtual_domain",
        "max_virtual_domains",
        "virtual_domains_status",
        "virtual_domain_configuration",
        "fips_cc_mode",
        "ha_mode",
        "ha_role",
        "branch_point",
        "release_version",
        "bios_version",
    ):
        if status.get(key):
            status_vs[key] = status[key]
    iface_vs = [
        {
            "name": i.get("name", ""),
            "mode": i.get("mode", ""),
            "type": i.get("type", ""),
            "mtu": i.get("mtu", ""),
            "speed": i.get("speed", ""),
            "role": i.get("role", ""),
            "allowaccess": i.get("allowaccess", ""),
        }
        for i in interfaces
    ]
    vendor_specific = {"fortinet": {"fortios": {
        "get_system_status": status_vs,
        "get_system_interface": iface_vs,
    }}}

    return {
        "schema_version": FACTS_SCHEMA_VERSION,
        "vendor": "fortinet",
        "platform": "fortios",
        "common": common,
        "vendor_specific": vendor_specific,
        "source": {
            "collection_method": "ssh",
            "commands": list(FACTS_COMMANDS_BY_PLATFORM["fortios"]),
            "vdom_scope": "global-only",
            "raw_inventory": {
                "get_system_status": {"regex_facts": status, "ntc_rows": None},
                "get_system_interface": interfaces,
            },
        },
    }


def _running_config_command(platform: str) -> str:
    """The platform's running-config command (the first command of its
    config.fetch table): ``show running-config`` on ios-xe/eos,
    ``show full-configuration`` on FortiOS."""
    fetch = COMMANDS.get(platform, {}).get("config.fetch") or ["show running-config"]
    return fetch[0]


def _finish_inventory(ctx: CapabilityContext, result: dict[str, Any], outputs: dict[str, str]) -> dict[str, Any]:
    device_type = DEVICE_TYPE_BY_PLATFORM.get(ctx.platform, "cisco_ios")
    facts = build_inventory_facts(ctx.platform, outputs, device_type)
    interfaces = facts["common"].get("interfaces", [])
    up, down = count_interfaces_up(interfaces)
    for command, output in outputs.items():
        name = command.replace(" ", "_") + ".txt"
        result["evidenceRefs"].append(ctx.evidence.write("output", name, output.encode("utf-8")))
    # FortiOS v0 is root/global VDOM only (plan §3.3): if a device
    # reports VDOM configuration ENABLED, the global-context
    # collection still completes, but the limitation is stated on the
    # result — never silently partial. Per-VDOM collection is
    # not-supported in v0.
    if ctx.platform == "fortios":
        vdom_config = (
            facts.get("vendor_specific", {})
            .get("fortinet", {})
            .get("fortios", {})
            .get("get_system_status", {})
            .get("virtual_domain_configuration")
        )
        if vdom_config == "enable":
            result["details"] = {"per_vdom_collection": "unsupported"}
    # The three-layer facts object is the contract (Relay Design
    # §4.4, issue #13): top-level only. The pre-fix shape
    # (details.facts) is NOT emitted — the engine's details fallback
    # exists for old workers, not for this one. Validation lives in
    # the engine: a facts object without identity (model +
    # serial_number) is refused there, fail-closed.
    result["facts"] = facts
    result["summary"] = "%d interfaces up, %d down" % (up, down)
    if facts["common"].get("os_version"):
        result["summary"] += "; version %s" % facts["common"]["os_version"]
    if facts["common"].get("serial_number"):
        result["summary"] += "; serial present"
    oversize = _check_structured_size(result)
    return oversize if oversize is not None else result


def _finish_config(
    ctx: CapabilityContext, result: dict[str, Any], outputs: dict[str, str], is_backup: bool
) -> dict[str, Any]:
    # Platform-aware running-config key: FortiOS has no
    # `show startup-config` — its fetch table is a single command.
    running_cmd = _running_config_command(ctx.platform)
    running = outputs.get(running_cmd, "")
    startup = outputs.get("show startup-config", "") if ctx.platform != "fortios" else ""
    kind = "backup" if is_backup else "config"
    # Evidence file name follows the command actually run, so a
    # FortiOS artifact is recognisably `full-configuration.txt`.
    running_name = "full-configuration.txt" if ctx.platform == "fortios" else "running-config.txt"
    # Issue #20: details hashes are POST-redaction — the evidence
    # ref's sha256 (hash of the scanned/stored bytes), so they
    # match the stored artifact. Pre-redaction hashes matched
    # nothing stored.
    running_ref = ctx.evidence.write(kind, running_name, running.encode("utf-8"))
    result["evidenceRefs"].append(running_ref)
    running_sha = running_ref["sha256"]
    startup_sha = None
    if startup:
        startup_ref = ctx.evidence.write(kind, "startup-config.txt", startup.encode("utf-8"))
        result["evidenceRefs"].append(startup_ref)
        startup_sha = startup_ref["sha256"]
    result["details"] = {
        "runningSha256": running_sha,
        "startupSha256": startup_sha,
        "isBackup": is_backup,
    }
    if is_backup:
        result["details"]["backupSha256"] = running_sha
    if is_backup and ctx.platform == "fortios":
        # The device-side snapshot (plan §4): record the fixed
        # filename and the device's own confirmation in details.
        result["details"]["deviceBackupFile"] = FORTIOS_BACKUP_FILENAME
        result["details"]["deviceBackupConfirmation"] = outputs.get(FORTIOS_BACKUP_COMMAND, "")
    result["summary"] = "running config fetched (%d bytes)" % len(running.encode("utf-8"))
    if startup:
        result["summary"] += "; startup config fetched (%d bytes)" % len(startup.encode("utf-8"))
    if is_backup:
        result["summary"] = "backup stored: " + result["summary"]
    oversize = _check_structured_size(result)
    return oversize if oversize is not None else result


def _finish_diff(ctx: CapabilityContext, result: dict[str, Any], outputs: dict[str, str]) -> dict[str, Any]:
    from molecule_relay.protocol import MAX_INLINE_BACKUP_BYTES

    running = outputs.get(_running_config_command(ctx.platform), "")
    running_name = "full-configuration.txt" if ctx.platform == "fortios" else "running-config.txt"
    result["evidenceRefs"].append(ctx.evidence.write("config", running_name, running.encode("utf-8")))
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


# ------------------------------------------------- precheck.run / verify.run (Step 17 / D-V4)
def _precheck_commands_for_collect(ctx: CapabilityContext, collect: Optional[str]) -> Optional[list[str]]:
    """Fixed driver commands for one precheck ``collect`` value (Design §2.4).

    Returns the command list, or None for an unknown collect value —
    the checks on it report ``collection_failed``; the worker never
    invents a command.
    """
    if collect == "config.running":
        # FortiOS has no `show running-config`; the equivalent is
        # `show full-configuration` (sensitive — rawText withheld).
        return ["show full-configuration"] if ctx.platform == "fortios" else ["show running-config"]
    if collect == "reachability":
        # The driver is already built (connect + auth done at
        # construction); the probe command is the platform's identity
        # command: `show version` on ios-xe/eos, `get system status`
        # on FortiOS.
        return ["get system status"] if ctx.platform == "fortios" else ["show version"]
    if collect == "inventory":
        return list(COMMANDS.get(ctx.platform, {}).get("inventory.collect") or [])
    if collect == "config.backup":
        return list(COMMANDS.get(ctx.platform, {}).get("config.backup") or [])
    return None


def _is_sensitive_command(command: str, template: Optional[dict[str, Any]]) -> bool:
    """True when a command's raw text must never leave the worker.

    Sensitive means the template entry says ``sensitive: true`` OR the
    command is ``show running-config`` (Design §7.4) — or its FortiOS
    equivalent ``show full-configuration`` (issue #17). A sensitive
    collection carries rows + rawSha256 ONLY — never rawText.
    """
    if command in ("show running-config", "show full-configuration"):
        return True
    return bool(template is not None and template.get("sensitive") is True)


def _find_template_for_command(
    templates: list[dict[str, Any]], command: str, parse_name: Optional[str] = None
) -> Optional[dict[str, Any]]:
    """The template entry for ``command`` under the check's parse name.

    The worker matches by (command, templateId == parse name): the
    engine resolved the pack's ``parse: <name>`` to the effective
    template, and the job message carries that template under the same
    name. An entry for the command under a DIFFERENT name belongs to
    another check's parse and must never be applied here — a check
    whose parse name has no entry for the command is ``no_template``.
    (Contract for the engine: send ``templateId`` equal to the pack's
    parse name.)
    """
    for entry in templates:
        if not isinstance(entry, dict):
            continue
        if entry.get("command") != command:
            continue
        if parse_name is None or entry.get("templateId") == parse_name:
            return entry
    return None


def _precheck_record(
    check_name: str,
    command: str,
    status: str,
    raw: str,
    template: Optional[dict[str, Any]] = None,
    rows: Optional[list[dict[str, Any]]] = None,
    error_kind: Optional[str] = None,
    error_code: Optional[str] = None,
    auth: Optional[bool] = None,
    facts: Optional[dict[str, Any]] = None,
    parse_debug: Optional[dict[str, Any]] = None,
) -> dict[str, Any]:
    """One per-(check, command) collection record.

    Shape (Step 17 brief §3): ``checkName, command, status`` (one of
    ``collected | collection_failed | no_template | parse_failed |
    parser_runtime_missing``), ``rows`` (parsed rows, when parsed),
    ``rawSha256`` (always), ``rawText`` (only when the command is not
    sensitive — NEVER for ``show running-config`` or a template marked
    sensitive), ``templateId / templateVersion / templateSha256``
    (when a template was used), ``errorKind / errorCode`` (the mapped
    failure kind + worker code, when the collection failed).
    ``auth`` / ``facts`` are reachability-only extras: ``auth`` is
    true when the driver was built (connect + auth succeeded) and
    ``facts`` carries the ``show version`` facts as a bonus.
    """
    record: dict[str, Any] = {
        "checkName": check_name,
        "command": command,
        "status": status,
        "rawSha256": sha256_hex(raw),
    }
    if rows is not None:
        record["rows"] = rows
    if template is not None:
        record["templateId"] = template.get("templateId")
        record["templateVersion"] = template.get("templateVersion")
        record["templateSha256"] = template.get("templateSha256")
    if error_kind is not None:
        record["errorKind"] = error_kind
    if error_code is not None:
        record["errorCode"] = error_code
    if auth is not None:
        record["auth"] = auth
    if facts is not None:
        record["facts"] = facts
    if not _is_sensitive_command(command, template):
        record["rawText"] = raw
    if parse_debug is not None:
        # Test Lab only (V6): the caller passes this solely when the
        # job explicitly requested parse debug; production records
        # never carry the field.
        record["parseDebug"] = parse_debug
    return record



# Caps for the Test Lab parse-debug payload (V6): enough for a
# template author to see why a parse failed, never a config dump.
PARSE_DEBUG_MAX_EXCERPT_CHARS = 2000
PARSE_DEBUG_MAX_EXCERPT_LINES = 40
PARSE_DEBUG_MAX_UNMATCHED_LINES = 20


def _template_value_names(body: str) -> list[str]:
    """The ``Value NAME (regex)`` field names a template declares."""
    names: list[str] = []
    for line in body.splitlines():
        match = re.match(r"\s*Value\s+(?:Filldown\s+|Required\s+|List\s+|Key\s+)*([A-Za-z_][A-Za-z0-9_]*)\s*\(", line)
        if match and match.group(1) not in names:
            names.append(match.group(1))
    return names


def _template_rule_regexes(body: str) -> list["re.Pattern[str]"]:
    """Best-effort compiled form of a template's ``^...`` rule lines.

    ``${NAME}`` references are substituted with the Value's regex so
    an output line can be tested against the rules the author wrote.
    Rules that do not compile standalone are skipped — this is a
    diagnostic aid, never a second parser, and a skipped rule only
    means its lines may be reported unmatched.
    """
    values: dict[str, str] = {}
    for line in body.splitlines():
        match = re.match(
            r"\s*Value\s+(?:Filldown\s+|Required\s+|List\s+|Key\s+)*([A-Za-z_][A-Za-z0-9_]*)\s*\((.*)\)\s*$",
            line,
        )
        if match:
            values[match.group(1)] = match.group(2)
    regexes: list[re.Pattern[str]] = []
    for line in body.splitlines():
        stripped = line.strip()
        if not stripped.startswith("^"):
            continue
        pattern = stripped.split(" -> ")[0].strip()
        for name, value_regex in values.items():
            pattern = pattern.replace("${%s}" % name, "(?:%s)" % value_regex)
        if "${" in pattern:
            continue
        try:
            regexes.append(re.compile(pattern))
        except re.error:
            continue
    return regexes


def _parse_debug_payload(
    template: Optional[dict[str, Any]],
    command: str,
    raw: str,
    reason: str,
    error: Optional[BaseException] = None,
) -> dict[str, Any]:
    """Redacted parse-debug payload for the Test Lab (V6).

    Names the template + version, the fields it declares, the output
    lines no template rule matched, and a redacted excerpt of the
    output. Every text field passes through the same secret scan the
    worker applies to results (``redaction.scrub_text``) BEFORE it
    leaves this function, so a secret-bearing line is shown as
    ``[REDACTED]``, never raw — including for sensitive commands,
    whose rawText is otherwise withheld entirely. The payload is
    built only when the job explicitly requested parse debug
    (authoring/Test Lab); it is never stored on a production run.
    """
    body = str(template.get("body") or "") if template else ""
    lines = raw.splitlines()
    regexes = _template_rule_regexes(body) if body else []
    unmatched: list[str] = []
    if regexes:
        for line in lines:
            if not line.strip():
                continue
            if not any(regex.search(line) for regex in regexes):
                scrubbed, _hits = scrub_text(line)
                unmatched.append(scrubbed[:300])
                if len(unmatched) >= PARSE_DEBUG_MAX_UNMATCHED_LINES:
                    break
    excerpt_lines = lines[:PARSE_DEBUG_MAX_EXCERPT_LINES]
    excerpt, _hits = scrub_text("\n".join(excerpt_lines))
    payload: dict[str, Any] = {
        "reason": reason,
        "command": command,
        "templateName": (template or {}).get("templateId"),
        "templateVersion": (template or {}).get("templateVersion"),
        "fields": _template_value_names(body) if body else [],
        "unmatchedLines": unmatched,
        "excerpt": excerpt[:PARSE_DEBUG_MAX_EXCERPT_CHARS],
        "excerptTruncated": len(lines) > len(excerpt_lines)
        or len(excerpt) > PARSE_DEBUG_MAX_EXCERPT_CHARS,
        "redacted": True,
    }
    if error is not None:
        message, _hits = scrub_text("%s: %s" % (type(error).__name__, error))
        payload["error"] = message[:500]
    return payload


def _run_precheck(
    ctx: CapabilityContext,
    result: dict[str, Any],
    started: float,
    capability: str = "precheck.run",
) -> dict[str, Any]:
    """Collect + parse for ``precheck.run`` / ``verify.run`` (D-V4).

    The worker NEVER evaluates assertions, compares snapshots, or
    soaks — for either phase. ``capability`` only labels the summary;
    the collection path is identical.

    One record per (check, command). Each distinct command is run once
    and shared across checks. A rejected read command (``% Invalid
    input``) is a per-record ``collection_failed`` — the JOB stays
    completed (evaluation is engine-side). A connect/auth/transport
    failure fails the job with the mapped kind (raised to
    :func:`run_capability`). A template hash mismatch raises
    :class:`TemplateHashMismatch` and refuses the whole job
    fail-closed (also handled in :func:`run_capability`).

    No evidence files are written: the collections ARE the result
    (rows + rawSha256); the engine persists snapshots from them.
    """
    checks = ctx.checks or []
    templates = ctx.templates or []
    device_type = DEVICE_TYPE_BY_PLATFORM.get(ctx.platform, "cisco_ios")

    # Resolve each check's commands (unknown collect -> no commands).
    check_commands: list[tuple[dict[str, Any], list[str]]] = []
    for check in checks:
        collect = check.get("collect") if isinstance(check, dict) else None
        commands = _precheck_commands_for_collect(ctx, collect) if isinstance(collect, str) else None
        check_commands.append((check, commands if commands is not None else []))
    wanted: list[str] = []
    for _check, commands in check_commands:
        for command in commands:
            if command not in wanted:
                wanted.append(command)

    # Run each distinct command once. Values are ("ok", raw, None) or
    # ("rejected", raw, (code, kind)).
    collected: dict[str, tuple[str, str, Optional[tuple[str, str]]]] = {}
    for command in wanted:
        if ctx.cancelled():
            result["status"] = "failed"
            result["failureKind"] = "protocol-response"
            result["failureCode"] = "WORKER_ERROR"
            result["summary"] = "job cancelled by Core"
            result["details"] = {"reason": "cancelled"}
            result["timing"]["runMs"] = int((time.monotonic() - started) * 1000)
            return result
        try:
            raw = ctx.driver.run_command(command, ctx.read_timeout)
        except CommandRejected as exc:
            # NetmikoDriver raises on inline rejection; the rejection
            # text itself was not returned, so there is no raw output.
            code, kind, _detail = map_driver_error(exc, phase="command", transport=ctx.transport)
            collected[command] = ("rejected", "", (code, kind))
            continue
        pattern = detect_command_rejection(raw)
        if pattern is not None:
            collected[command] = ("rejected", raw, ("COMMAND_REJECTED", "command-acceptance"))
        else:
            collected[command] = ("ok", raw, None)

    records: list[dict[str, Any]] = []
    for check, commands in check_commands:
        name = check.get("name") if isinstance(check, dict) else None
        check_name = str(name) if name else "<unnamed>"
        collect = check.get("collect") if isinstance(check, dict) else None
        parse = check.get("parse") if isinstance(check, dict) else None
        if not commands:
            # Unknown collect value: no command exists to run.
            records.append(
                _precheck_record(
                    check_name,
                    "",
                    "collection_failed",
                    "",
                    error_kind="protocol-response",
                    error_code="unknown-collect",
                )
            )
            continue
        for command in commands:
            state, raw, err = collected[command]
            is_reachability = collect == "reachability"
            if state == "rejected":
                code, kind = err or ("COMMAND_REJECTED", "command-acceptance")
                record = _precheck_record(
                    check_name, command, "collection_failed", raw,
                    error_kind=kind, error_code=code,
                )
                if is_reachability:
                    # The probe command failed, but the driver WAS
                    # built — connect + auth succeeded.
                    record["auth"] = True
                records.append(record)
                continue
            # state == "ok"
            if is_reachability and ctx.platform == "fortios":
                # FortiOS reachability facts come from the identity
                # parse, not `show version` (which does not exist).
                facts = parse_get_system_status(raw)
            else:
                facts = parse_show_version(raw, device_type) if is_reachability else None
            auth = True if is_reachability else None
            if isinstance(parse, str) and parse not in ("raw", ""):
                # `textfsm:<name>` (design §3.2) or a bare template
                # name (Appendix A writes `parse: passwords`; the
                # engine resolves both spellings at publish,
                # checks.rs, and the fake worker accepts both). A
                # bare name IS the template name. (Live test
                # 2026-12-03: the previous `startswith("textfsm:")`
                # gate returned parse_failed/unknown-parse for the
                # seeded pack without ever parsing, so the pack was
                # unevaluated against live output.)
                parse_name = (
                    parse[len("textfsm:"):]
                    if parse.startswith("textfsm:")
                    else parse
                )
                template = _find_template_for_command(templates, command, parse_name)
                if template is None:
                    records.append(
                        _precheck_record(
                            check_name, command, "no_template", raw,
                            auth=auth, facts=facts,
                            parse_debug=(
                                _parse_debug_payload(None, command, raw, "no_template")
                                if ctx.parse_debug
                                else None
                            ),
                        )
                    )
                    continue
                # Hash verified BEFORE parsing; a mismatch raises and
                # refuses the whole job fail-closed.
                verify_template_hash(
                    str(template.get("body") or ""),
                    template.get("templateSha256"),
                    template_id=str(template.get("templateId") or "<unknown>"),
                )
                try:
                    parsed = parse_with_template(
                        str(template.get("body") or ""),
                        raw,
                        template_id=str(template.get("templateId") or ""),
                        template_version=str(template.get("templateVersion") or ""),
                        template_sha256=str(template.get("templateSha256") or ""),
                    )
                except ParserRuntimeNotInstalled:
                    records.append(
                        _precheck_record(
                            check_name, command, "parser_runtime_missing", raw,
                            template=template, error_kind="protocol-response",
                            error_code="parser-runtime-not-installed",
                            auth=auth, facts=facts,
                        )
                    )
                    continue
                except Exception as exc:
                    records.append(
                        _precheck_record(
                            check_name, command, "parse_failed", raw,
                            template=template, error_kind="protocol-response",
                            error_code="parse-failed", auth=auth, facts=facts,
                            parse_debug=(
                                _parse_debug_payload(
                                    template, command, raw, "parse_failed", exc
                                )
                                if ctx.parse_debug
                                else None
                            ),
                        )
                    )
                    continue
                records.append(
                    _precheck_record(
                        check_name, command, "collected", raw,
                        template=template, rows=parsed["rows"], auth=auth, facts=facts,
                        # A parse that matched nothing is the common
                        # authoring failure: same debug payload, reason
                        # `no_rows`, Test Lab only.
                        parse_debug=(
                            _parse_debug_payload(template, command, raw, "no_rows")
                            if ctx.parse_debug and not parsed["rows"]
                            else None
                        ),
                    )
                )
            else:
                records.append(
                    _precheck_record(
                        check_name, command, "collected", raw,
                        auth=auth, facts=facts,
                    )
                )

    counts: dict[str, int] = {}
    for record in records:
        counts[record["status"]] = counts.get(record["status"], 0) + 1
    result["details"] = {
        "collections": records,
        "checkCount": len(checks),
        "statusCounts": counts,
    }
    result["summary"] = "%s: %d checks, %d collection records (%s)" % (
        capability,
        len(checks),
        len(records),
        ", ".join("%s=%d" % (k, counts[k]) for k in sorted(counts)) or "none",
    )
    result["timing"]["runMs"] = int((time.monotonic() - started) * 1000)
    connect_ms = getattr(ctx.driver, "connect_ms", None)
    if isinstance(connect_ms, int):
        result["timing"]["connectMs"] = connect_ms
    oversize = _check_structured_size(result)
    return oversize if oversize is not None else result
