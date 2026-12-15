"""#86 typed config.apply operations.

No arbitrary CLI ever crosses the Relay boundary. The engine sends
typed ops; this module validates every field against a strict
grammar and renders the fixed CLI lines for the platform. Any
unknown op/field, shell metacharacter, or over-limit payload is
refused before device contact.
"""
from __future__ import annotations

import ipaddress
import re
from typing import Any

MAX_OPS = 20
_HOSTNAME = re.compile(r"^[A-Za-z0-9][A-Za-z0-9-]{0,62}$")
_INTERFACE = re.compile(r"^(Ethernet|GigabitEthernet|TenGigabitEthernet|Loopback|Vlan|Management)\d+([./]\d+){0,2}$")
_DESCRIPTION = re.compile(r"^[A-Za-z0-9][A-Za-z0-9 _.\-]{0,79}$")

OPS = ("set_hostname", "set_interface_description", "set_ntp_server", "add_vlan", "remove_vlan")
_VLAN_NAME = re.compile(r"^[A-Za-z0-9][A-Za-z0-9_-]{0,31}$")


class ApplyOpError(ValueError):
    pass


def validate_apply(apply: Any) -> dict[str, Any]:
    if not isinstance(apply, dict):
        raise ApplyOpError("apply must be an object")
    if set(apply) - {"mode", "canary", "ops"}:
        raise ApplyOpError("apply has unknown fields")
    mode = apply.get("mode")
    if mode not in ("shadow", "real"):
        raise ApplyOpError("apply.mode must be shadow|real")
    canary = apply.get("canary")
    if not isinstance(canary, bool):
        raise ApplyOpError("apply.canary must be boolean")
    if mode == "real" and not canary:
        raise ApplyOpError("real apply requires canary:true (bounded single-device cohort)")
    ops = apply.get("ops")
    if not isinstance(ops, list) or not (1 <= len(ops) <= MAX_OPS):
        raise ApplyOpError(f"apply.ops must be 1..{MAX_OPS} typed ops")
    for op in ops:
        _validate_op(op)
    return {"mode": mode, "canary": canary, "ops": ops}


def _validate_op(op: Any) -> None:
    if not isinstance(op, dict):
        raise ApplyOpError("op must be an object")
    kind = op.get("op")
    if kind == "set_hostname":
        if set(op) != {"op", "name"} or not _HOSTNAME.match(str(op.get("name", ""))):
            raise ApplyOpError("set_hostname needs a valid name only")
    elif kind == "set_interface_description":
        if set(op) != {"op", "interface", "description"}:
            raise ApplyOpError("set_interface_description fields invalid")
        if not _INTERFACE.match(str(op.get("interface", ""))):
            raise ApplyOpError("interface name invalid")
        if not _DESCRIPTION.match(str(op.get("description", ""))):
            raise ApplyOpError("description invalid (no metacharacters)")
    elif kind == "set_ntp_server":
        if set(op) != {"op", "address"}:
            raise ApplyOpError("set_ntp_server fields invalid")
        try:
            ipaddress.ip_address(str(op.get("address", "")))
        except ValueError:
            raise ApplyOpError("ntp address must be an IP literal") from None
    elif kind in ("add_vlan", "remove_vlan"):
        if set(op) != {"op", "vlanId", "name", "gateway"}:
            raise ApplyOpError(f"{kind} needs exactly vlanId, name, gateway")
        vid = op.get("vlanId")
        # User-VLAN policy range (#82 Part 3): 10-20 only at the
        # Relay boundary too, so a compromised/buggy engine cannot
        # create arbitrary VLANs through this op.
        if not isinstance(vid, int) or isinstance(vid, bool) or not (10 <= vid <= 20):
            raise ApplyOpError(f"{kind} vlanId must be an integer in user-VLAN range 10-20")
        if not _VLAN_NAME.match(str(op.get("name", ""))):
            raise ApplyOpError(f"{kind} name invalid (no metacharacters)")
        try:
            gw = ipaddress.ip_address(str(op.get("gateway", "")))
        except ValueError:
            raise ApplyOpError(f"{kind} gateway must be an IP literal") from None
        if gw.version != 4:
            raise ApplyOpError(f"{kind} gateway must be IPv4")
    else:
        raise ApplyOpError(f"unknown typed op {kind!r}; allowed: {', '.join(OPS)}")


def render_ops(platform: str, ops: list[dict[str, Any]]) -> list[str]:
    """Fixed CLI lines rendered from validated typed ops only."""
    if platform not in ("eos", "ios-xe"):
        raise ApplyOpError(f"config.apply not supported on platform {platform}")
    lines: list[str] = []
    for op in ops:
        _validate_op(op)
        if op["op"] == "set_hostname":
            lines.append(f"hostname {op['name']}")
        elif op["op"] == "set_interface_description":
            lines += [f"interface {op['interface']}", f"description {op['description']}", "exit"]
        elif op["op"] == "set_ntp_server":
            lines.append(f"ntp server {op['address']}")
        elif op["op"] == "add_vlan":
            vid, name, gw = op["vlanId"], op["name"], op["gateway"]
            if platform == "eos":
                # EOS SVI form (lab device supports interface Vlan<n>
                # + ip address; no global vlan block assumed).
                lines += [f"interface Vlan{vid}", f"description {name}",
                          f"ip address {gw}/24", "no shutdown", "exit"]
            else:  # ios-xe (Cisco Catalyst form)
                lines += [f"vlan {vid}", f"name {name}", "exit",
                          f"interface Vlan{vid}", f"description {name}",
                          f"ip address {gw} 255.255.255.0", "no shutdown", "exit"]
        elif op["op"] == "remove_vlan":
            # Bounded inverse of add_vlan (#82 auto-rollback): only
            # the SVI/VLAN this scenario created, range-checked.
            vid = op["vlanId"]
            if platform == "eos":
                lines += [f"no interface Vlan{vid}"]
            else:
                lines += [f"no interface Vlan{vid}", f"no vlan {vid}"]
    return lines


def expected_lines(platform: str, ops: list[dict[str, Any]]) -> list[str]:
    """Lines that must appear in running-config after a real apply."""
    out = []
    for op in ops:
        if op["op"] == "set_hostname":
            out.append(f"hostname {op['name']}")
        elif op["op"] == "set_interface_description":
            out.append(f"description {op['description']}")
        elif op["op"] == "set_ntp_server":
            out.append(f"ntp server {op['address']}")
        elif op["op"] == "add_vlan":
            out.append(f"interface Vlan{op['vlanId']}")
            if platform == "eos":
                out.append(f"ip address {op['gateway']}/24")
            else:
                out.append(f"ip address {op['gateway']} 255.255.255.0")
    return out


def absent_lines(platform: str, ops: list[dict[str, Any]]) -> list[str]:
    """Lines that must NOT appear after a real apply (remove_vlan)."""
    out = []
    for op in ops:
        if op["op"] == "remove_vlan":
            out.append(f"interface Vlan{op['vlanId']}")
            out.append(f"ip address {op['gateway']}/24")
            out.append(f"ip address {op['gateway']} 255.255.255.0")
    return out
