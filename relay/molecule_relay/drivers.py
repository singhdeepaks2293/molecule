"""Device drivers (Relay Design §4.3).

One driver per job, chosen before connecting, no fallback: a fallback
would mask a real incompatibility and make the result unreproducible.
Step 16 has exactly one driver: Netmiko over SSH via the nornir-netmiko
tasks, driven by Nornir as the task runner with an in-memory per-job
inventory (never file inventory, never credential files).

Driver contract (``run_command``):
- returns the device's output as text, or raises the driver's real
  exception (mapped by ``molecule_relay.failures``);
- detects inline command rejections itself where the driver does not
  raise (Netmiko ``send_command`` returns ``% Invalid input`` in the
  output instead of raising).

``FakeDriver`` is the test double: it serves canned outputs (or raises
canned exceptions) and records every command, so tests can prove no
arbitrary CLI text is ever sent. It is never used on the job path.
"""

from __future__ import annotations

import base64
import json
import os
import socket
import ssl
import time
import urllib.error
import urllib.request
from typing import Any, Optional

from molecule_relay.failures import detect_command_rejection, map_exception
from molecule_relay.hostkey import HostKeyMismatch, HostKeyUnavailable, precheck_host_key

# Netmiko device_type per Molecule platform (Step 16: ios-xe only;
# Step 17 adds eos). NOTE (verified 2026-12-03 probe): netmiko's
# arista_eos session_preparation sends ``terminal width 511`` and
# waits for ``Width set to`` — the current Drones EOS build answers
# ``% Invalid input`` (it implements ``terminal length`` only), so
# the connect raises ReadTimeout before any command runs. The mapping
# above is the correct vendor mapping; the live EOS connect needs the
# Drones-side terminal-width response (or a netmiko change) first.
DEVICE_TYPE_BY_PLATFORM = {
    "ios-xe": "cisco_ios",
    "eos": "arista_eos",
    # FortiOS (issue #17, v0, EXPERIMENTAL — Drones emulator only):
    # Netmiko device_type "fortinet". Session preparation (netmiko
    # 4.8.0 fortinet_ssh.session_preparation) sends only read commands
    # against DRN-FGT (verified empirically 2026-12-04, session log
    # mol-f17/session-prep.log): `get system status | grep Virtual`,
    # `get system status | grep Version`, `get system console`, then
    # disable_paging() is a NO-OP because the Drones target defaults
    # console output to "standard" — no `config system console` /
    # `set output standard` / `end` is sent. No driver override in v0.
    # On a real device whose output mode is "more", Netmiko WOULD send
    # `config system console` / `set output standard` / `end` (and
    # restore it on cleanup) — a config change the v0 read-only
    # boundary does not cover; re-validate session prep on hardware
    # before lifting EXPERIMENTAL (plan §13 criterion 7).
    # Design note (verified in the Drones FortiGate work): a future
    # FortiOS apply path must use send_config_set, never
    # send_command("config …") — plain send_command times out on the
    # FortiOS prompt change in config mode. No apply path exists in v0.
    "fortios": "fortinet",
}

# nornir-netmiko platform map (1.1.0, connections/netmiko.py) maps
# "ios" -> "cisco_ios"; "cisco_ios" passes through unmodified, so the
# inventory host platform is the netmiko device_type itself.
CONNECTION_NAME = "netmiko"


class DriverUnavailable(Exception):
    """The driver libraries are not installed (relay-runtime gap)."""


def ensure_netmiko_registered() -> None:
    """Register the nornir-netmiko connection plugin with Nornir.

    Importing ``nornir_netmiko`` does NOT register it: Nornir 3.6.1
    loads connection plugins from entry points only when
    ``ConnectionPluginRegister.auto_register()`` runs, which normally
    happens inside ``InitNornir`` — and this driver constructs
    ``Nornir(...)`` directly. Without this call every job failed at
    ``run_command`` with ``PluginNotRegistered: plugin 'netmiko' is
    not registered``, surfaced as WORKER_ERROR (Drones live test
    2026-12-03). Re-registering the same plugin under the same name
    is a no-op, so this is safe to call per driver construction.
    """
    from nornir.core.plugins.connections import ConnectionPluginRegister

    ConnectionPluginRegister.auto_register()


class CommandRejected(Exception):
    """The device rejected a command inline (output contained % ...)."""

    def __init__(self, pattern: str) -> None:
        super().__init__("command rejected: %s" % pattern)
        self.pattern = pattern


class Driver:
    """Minimal driver interface used by the capabilities."""

    def run_command(self, command: str, read_timeout: float) -> str:
        raise NotImplementedError

    def run_config(self, lines: list[str], read_timeout: float) -> str:
        raise DriverUnavailable("driver has no config-apply path")

    def close(self) -> None:
        raise NotImplementedError


class FakeDriver(Driver):
    """Test double: canned command -> output or exception.

    ``outputs`` maps a command string to either a text output or an
    exception instance to raise. Unknown commands raise AssertionError
    — a test that sends a command the double does not know is a test
    bug, and it must fail loudly, never silently succeed.
    """

    def __init__(self, outputs: dict[str, Any]) -> None:
        self.outputs = dict(outputs)
        self.commands_run: list[str] = []
        self.config_lines: list[str] = []
        self.closed = False

    def run_command(self, command: str, read_timeout: float) -> str:
        self.commands_run.append(command)
        if command not in self.outputs:
            raise AssertionError("FakeDriver has no canned output for command: %r" % command)
        value = self.outputs[command]
        if isinstance(value, BaseException):
            raise value
        return str(value)

    def run_config(self, lines: list[str], read_timeout: float) -> str:
        self.config_lines.extend(lines)
        # Simulate device state: subsequent show running-config
        # returns prior canned config plus applied lines.
        prior = str(self.outputs.get("show running-config", ""))
        for line in lines:
            if line.startswith("no interface "):
                target = line[len("no interface "):]
                kept, skipping = [], False
                for existing in prior.splitlines():
                    if existing.strip() == f"interface {target}":
                        skipping = True
                        continue
                    if skipping and existing.strip() in ("exit",) :
                        skipping = False
                        continue
                    if skipping and (existing.startswith(("description", "ip address", "no shutdown"))
                                     or existing.startswith(" ")):
                        continue
                    skipping = False
                    kept.append(existing)
                prior = "\n".join(kept) + "\n"
            elif line.startswith("no vlan "):
                vid = line[len("no vlan "):]
                prior = "\n".join(
                    l for l in prior.splitlines()
                    if l.strip() not in (f"vlan {vid}",)) + "\n"
            else:
                prior = prior + line + "\n"
        self.outputs["show running-config"] = prior
        return "configured"

    def close(self) -> None:
        self.closed = True


def check_output_rejection(output: str) -> str:
    """Raise CommandRejected if the device rejected the command inline."""
    pattern = detect_command_rejection(output)
    if pattern is not None:
        raise CommandRejected(pattern)
    return output


class NetmikoDriver(Driver):
    """Netmiko via nornir-netmiko tasks, Nornir in-memory inventory.

    Construction performs, in order: (1) the host-key pre-check
    (paramiko Transport, no auth — a mismatch raises HostKeyMismatch
    and NEVER reaches auth); (2) the per-job known-hosts file for
    Netmiko's ``ssh_strict=True`` RejectPolicy path; (3) the Nornir
    inventory, built in memory from the resolved endpoint + the
    job-scoped credential. All imports are lazy so the module imports
    cleanly when the driver libraries are absent; in that case
    construction raises DriverUnavailable.
    """

    def __init__(
        self,
        endpoint: dict[str, Any],
        credential: dict[str, Any],
        expected_host_key: dict[str, Any],
        connect_timeout: float = 15,
        read_timeout: float = 60,
        work_dir: Optional[str] = None,
        max_targets: int = 5,
    ) -> None:
        self.endpoint = endpoint
        self.credential = credential
        self.expected_host_key = expected_host_key
        self.connect_timeout = connect_timeout
        self.read_timeout = read_timeout
        self.max_targets = max_targets
        self._work_dir = work_dir
        self._known_hosts_file: Optional[str] = None
        self._nornir: Any = None
        self._closed = False
        self._connect_ms: Optional[int] = None
        self._build()

    def _build(self) -> None:
        try:
            import nornir  # noqa: F401
            from nornir.core import Nornir
            from nornir.plugins.runners import ThreadedRunner
        except ImportError as exc:
            raise DriverUnavailable("nornir is not installed: %s" % exc) from exc
        try:
            import nornir_netmiko  # noqa: F401
        except ImportError as exc:
            raise DriverUnavailable("nornir-netmiko is not installed: %s" % exc) from exc
        # Importing the package does NOT register the connection
        # plugin: Nornir 3.6.1 only loads entry points when
        # ConnectionPluginRegister.auto_register() runs, which
        # normally happens inside InitNornir — and this driver
        # constructs Nornir(...) directly, so 'netmiko' was never
        # registered and every job failed at run_command with
        # PluginNotRegistered, surfaced as WORKER_ERROR (Drones
        # live test 2026-12-03). Register explicitly; re-registering
        # the same plugin under the same name is a no-op.
        ensure_netmiko_registered()
        platform = self.endpoint.get("platform")
        device_type = DEVICE_TYPE_BY_PLATFORM.get(str(platform))
        if device_type is None:
            raise DriverUnavailable("no Netmiko device_type for platform %r" % (platform,))
        # (1) Host-key pre-check BEFORE auth. Raises HostKeyMismatch
        # (job fails, code HOST_KEY_MISMATCH) or HostKeyUnavailable.
        if self._work_dir is None:
            raise DriverUnavailable("no work dir for the known-hosts file")
        self._known_hosts_file = precheck_host_key(
            str(self.endpoint["address"]),
            int(self.endpoint["port"]),
            self.expected_host_key,
            timeout_seconds=self.connect_timeout,
            work_dir=self._work_dir,
        )
        # (2) In-memory per-job inventory. Extras go straight to
        # ConnectHandler (nornir-netmiko 1.0.1 connections/netmiko.py):
        # ssh_strict=True selects RejectPolicy (never AutoAddPolicy);
        # alt_host_keys points at the verified-key file; conn_timeout
        # is the TCP connect timeout; use_keys/allow_agent are off so
        # no ambient key material is offered.
        extras = {
            "ssh_strict": True,
            "system_host_keys": False,
            "alt_host_keys": True,
            "alt_key_file": self._known_hosts_file,
            "conn_timeout": self.connect_timeout,
            "use_keys": False,
            "allow_agent": False,
        }
        from molecule_relay.inventory import build_inventory

        inventory = build_inventory(
            self.endpoint,
            self.credential,
            device_type,
            extras,
            str(self.endpoint.get("ciId", "target")),
        )
        self._nornir = Nornir(inventory=inventory, runner=ThreadedRunner(num_workers=1))
        self._host_name = str(self.endpoint.get("ciId", "target"))

    def run_command(self, command: str, read_timeout: float) -> str:
        from nornir_netmiko.tasks import netmiko_send_command

        if self._nornir is None:
            raise DriverUnavailable("driver was closed")
        started = time.monotonic()
        result = self._nornir.run(
            task=netmiko_send_command,
            command_string=command,
            read_timeout=read_timeout,
        )
        host_result = result[self._host_name]
        if self._connect_ms is None:
            self._connect_ms = int((time.monotonic() - started) * 1000)
        if host_result.failed:
            exc = host_result.exception
            if exc is None:
                raise RuntimeError("nornir task failed with no exception")
            raise exc
        output = host_result.result
        if not isinstance(output, str):
            output = str(output)
        return check_output_rejection(output)

    def run_config(self, lines: list[str], read_timeout: float) -> str:
        from nornir_netmiko.tasks import netmiko_send_config

        if self._nornir is None:
            raise DriverUnavailable("driver was closed")
        result = self._nornir.run(
            task=netmiko_send_config, config_commands=lines, read_timeout=read_timeout)
        host_result = result[self._host_name]
        if host_result.failed:
            exc = host_result.exception
            raise exc if exc is not None else RuntimeError("nornir config task failed")
        return check_output_rejection(str(host_result.result))

    @property
    def connect_ms(self) -> Optional[int]:
        return self._connect_ms

    def close(self) -> None:
        if self._closed:
            return
        self._closed = True
        if self._nornir is not None:
            try:
                self._nornir.close_connections()
            except Exception:
                pass
            try:
                from molecule_relay.inventory import drop_inventory_credentials

                drop_inventory_credentials(self._nornir.inventory)
            except Exception:
                pass
            self._nornir = None
        # Drop the job-scoped credential (best-effort zeroization in
        # Python — strings are immutable; see the residual-risk note
        # in the Threat Model doc, T5).
        self.credential = {}
        # Delete the per-job known-hosts file (never retained).
        if self._known_hosts_file:
            try:
                os.remove(self._known_hosts_file)
            except OSError:
                pass
            self._known_hosts_file = None


class TcpCliDriver(Driver):
    """Lab TCP-CLI console (Drones, transport=tcp-cli).

    Plaintext lab console only — the engine restricts it to
    lab-only relay groups. If the device prompts Username/Password
    the vault credential is used; an unauthenticated lab console
    is reported as-is in evidence, never claimed authenticated.
    """

    def __init__(self, endpoint, credential, connect_timeout=15):
        self.endpoint = endpoint
        self.credential = credential
        self._connect_ms = None
        started = time.monotonic()
        self._sock = socket.create_connection(
            (str(endpoint["address"]), int(endpoint["port"])), timeout=connect_timeout)
        self._sock.settimeout(connect_timeout)
        self._buf = b""
        banner = self._read_until_prompt(connect_timeout)
        if "sername" in banner:
            self._send(str(credential.get("username", "")))
            self._read_until_prompt(connect_timeout)
            self._send(str(credential.get("password", "")))
            self._read_until_prompt(connect_timeout)
        self._connect_ms = int((time.monotonic() - started) * 1000)

    @property
    def connect_ms(self):
        return self._connect_ms

    def _send(self, line: str) -> None:
        self._sock.sendall((line + "\n").encode())

    def _read_until_prompt(self, timeout: float) -> str:
        self._sock.settimeout(timeout)
        deadline = time.monotonic() + timeout
        data = self._buf
        self._buf = b""
        while time.monotonic() < deadline:
            text = data.decode("utf-8", "replace")
            tail = text.rstrip()
            if tail.endswith((">", "#", ":", "Password:", "Username:")):
                return text
            try:
                chunk = self._sock.recv(65536)
            except socket.timeout:
                break
            if not chunk:
                break
            data += chunk
            if len(data) > 1024 * 1024:
                raise DriverUnavailable("tcp-cli output exceeded 1 MiB cap")
        return data.decode("utf-8", "replace")

    def run_command(self, command: str, read_timeout: float) -> str:
        self._send(command)
        return check_output_rejection(self._read_until_prompt(read_timeout))

    def run_config(self, lines: list[str], read_timeout: float) -> str:
        out = [self.run_command("enable", read_timeout),
               self.run_command("configure terminal", read_timeout)]
        for line in lines:
            out.append(self.run_command(line, read_timeout))
        out.append(self.run_command("end", read_timeout))
        return "\n".join(out)

    def close(self) -> None:
        try:
            self._sock.close()
        except Exception:
            pass
        self.credential = {}


class EapiDriver(Driver):
    """EOS eAPI HTTPS JSON-RPC (transport=eapi).

    Vault credential as HTTP Basic auth; TLS verification on by
    default (endpoint.tlsVerify=false is an explicit lab opt-out
    recorded by the engine). Commands arrive only from fixed
    tables / typed-op rendering — never user text.
    """

    def __init__(self, endpoint, credential, connect_timeout=15):
        self.endpoint = endpoint
        self.credential = credential
        self.timeout = connect_timeout
        self._connect_ms = None

    @property
    def connect_ms(self):
        return self._connect_ms

    def _run_cmds(self, cmds: list[str], read_timeout: float) -> list[str]:
        body = json.dumps({"jsonrpc": "2.0", "method": "runCmds",
                           "params": {"version": 1, "cmds": cmds, "format": "text"},
                           "id": "molecule-relay"}).encode()
        url = "https://%s:%d/command-api" % (self.endpoint["address"], int(self.endpoint["port"]))
        req = urllib.request.Request(url, data=body, headers={"Content-Type": "application/json"})
        token = base64.b64encode(("%s:%s" % (self.credential.get("username", ""),
                                              self.credential.get("password", ""))).encode()).decode()
        req.add_header("Authorization", "Basic " + token)
        ctx = ssl.create_default_context()
        if self.endpoint.get("tlsVerify") is False:
            ctx.check_hostname = False
            ctx.verify_mode = ssl.CERT_NONE
        started = time.monotonic()
        try:
            with urllib.request.urlopen(req, timeout=read_timeout, context=ctx) as resp:
                raw = resp.read(1024 * 1024 + 1)
        except urllib.error.HTTPError as exc:
            # 401/403 = credential refused; other HTTP = transport.
            if exc.code in (401, 403):
                raise CommandRejected("eapi-auth-refused") from exc
            raise
        if len(raw) > 1024 * 1024:
            raise DriverUnavailable("eapi response exceeded 1 MiB cap")
        payload = json.loads(raw.decode())
        if self._connect_ms is None:
            self._connect_ms = int((time.monotonic() - started) * 1000)
        if "error" in payload:
            raise CommandRejected("eapi-error")
        result = payload.get("result", [])
        if len(result) != len(cmds):
            raise DriverUnavailable(
                "eapi result count %d != command count %d" % (len(result), len(cmds)))
        return [str(r.get("output", "")) for r in result]

    def run_command(self, command: str, read_timeout: float) -> str:
        return check_output_rejection(self._run_cmds([command], read_timeout)[0])

    def run_config(self, lines: list[str], read_timeout: float) -> str:
        outs = self._run_cmds(["enable", "configure"] + lines, read_timeout)
        return check_output_rejection("\n".join(outs))

    def close(self) -> None:
        self.credential = {}


TRANSPORTS = ("ssh", "tcp-cli", "eapi")


def normalize_transport(value: Any) -> Optional[str]:
    """Canonical endpoint transport, or None if unknown/missing.

    Never defaults to ssh: a missing/unknown transport must fail
    closed, not silently dispatch Netmiko SSH at a tcp-cli/eapi
    endpoint (live E2E: tcp-cli collect reported NETMIKO_SSH_FAILED).
    """
    if not isinstance(value, str):
        return None
    t = value.strip().lower().replace("_", "-")
    if t in ("tcpcli", "tcp"):
        t = "tcp-cli"
    return t if t in TRANSPORTS else None


def build_driver(
    endpoint: dict[str, Any],
    credential: dict[str, Any],
    expected_host_key: dict[str, Any],
    connect_timeout: float,
    read_timeout: float,
    work_dir: str,
) -> Driver:
    """Build the driver for one job (single target, no fallback).

    Transport is explicit on the endpoint: ssh (Netmiko, pinned
    host key), tcp-cli (lab console), eapi (EOS HTTPS). No silent
    fallback between them.
    """
    transport = normalize_transport(endpoint.get("transport"))
    if transport is None:
        raise DriverUnavailable(
            "unknown/missing endpoint transport %r (expected ssh|tcp-cli|eapi; no ssh fallback)"
            % (endpoint.get("transport"),))
    endpoint = {**endpoint, "transport": transport}
    if transport == "tcp-cli":
        return TcpCliDriver(endpoint, credential, connect_timeout)
    if transport == "eapi":
        return EapiDriver(endpoint, credential, connect_timeout)
    return NetmikoDriver(
        endpoint=endpoint,
        credential=credential,
        expected_host_key=expected_host_key,
        connect_timeout=connect_timeout,
        read_timeout=read_timeout,
        work_dir=work_dir,
    )


def map_driver_error(exc: BaseException, phase: str,
                     transport: Optional[str] = None) -> tuple[str, str, str]:
    """Map any error raised on the driver path to (code, kind, detail).

    HostKeyMismatch / HostKeyUnavailable are raised before auth and
    map directly; CommandRejected maps to COMMAND_REJECTED; everything
    else goes through the verified netmiko exception table.
    """
    if isinstance(exc, HostKeyMismatch):
        return ("HOST_KEY_MISMATCH", "connectivity", str(exc) or "host-key-mismatch")
    if isinstance(exc, HostKeyUnavailable):
        return ("NETMIKO_SSH_FAILED", "connectivity", "host-key-check-unavailable")
    if isinstance(exc, CommandRejected):
        return ("COMMAND_REJECTED", "command-acceptance", exc.pattern)
    if isinstance(exc, DriverUnavailable):
        return ("WORKER_ERROR", "protocol-response", "driver-unavailable")
    t = normalize_transport(transport)
    if t in ("tcp-cli", "eapi") and isinstance(exc, OSError):
        # Socket/HTTP failure on a non-SSH transport is connectivity
        # for THAT transport — never NETMIKO_SSH_FAILED.
        return ("TRANSPORT_FAILED", "connectivity", "%s-%s-error" % (t, phase))
    return map_exception(exc, phase=phase)
