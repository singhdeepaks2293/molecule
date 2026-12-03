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

import os
import time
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
        self.closed = False

    def run_command(self, command: str, read_timeout: float) -> str:
        self.commands_run.append(command)
        if command not in self.outputs:
            raise AssertionError("FakeDriver has no canned output for command: %r" % command)
        value = self.outputs[command]
        if isinstance(value, BaseException):
            raise value
        return str(value)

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


def build_driver(
    endpoint: dict[str, Any],
    credential: dict[str, Any],
    expected_host_key: dict[str, Any],
    connect_timeout: float,
    read_timeout: float,
    work_dir: str,
) -> NetmikoDriver:
    """Build the Step 16 driver for one job (single target, no fallback)."""
    return NetmikoDriver(
        endpoint=endpoint,
        credential=credential,
        expected_host_key=expected_host_key,
        connect_timeout=connect_timeout,
        read_timeout=read_timeout,
        work_dir=work_dir,
    )


def map_driver_error(exc: BaseException, phase: str) -> tuple[str, str, str]:
    """Map any error raised on the driver path to (code, kind, detail).

    HostKeyMismatch / HostKeyUnavailable are raised before auth and
    map directly; CommandRejected maps to COMMAND_REJECTED; everything
    else goes through the verified netmiko exception table.
    """
    if isinstance(exc, HostKeyMismatch):
        return ("HOST_KEY_MISMATCH", "connectivity", "host-key-mismatch")
    if isinstance(exc, HostKeyUnavailable):
        return ("NETMIKO_SSH_FAILED", "connectivity", "host-key-check-unavailable")
    if isinstance(exc, CommandRejected):
        return ("COMMAND_REJECTED", "command-acceptance", exc.pattern)
    if isinstance(exc, DriverUnavailable):
        return ("WORKER_ERROR", "protocol-response", "driver-unavailable")
    return map_exception(exc, phase=phase)
