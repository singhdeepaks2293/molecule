"""Name-based mapping tests (runs WITHOUT netmiko installed).

The worker maps by exception class NAME (MRO walk), so the mapping
logic itself is testable with same-named stub classes. These tests
cover the fallback path only — they do NOT prove the real netmiko
classes exist. That proof is test_failures.py, which SKIPS when
netmiko is absent. Do not confuse the two files.
"""

from molecule_relay.failures import detect_command_rejection, map_exception
from molecule_relay.drivers import CommandRejected, map_driver_error
from molecule_relay.hostkey import HostKeyMismatch, HostKeyUnavailable


class NetmikoAuthenticationException(Exception):
    pass


class NetmikoTimeoutException(Exception):
    pass


class ReadTimeout(Exception):
    pass


class ConfigInvalidException(Exception):
    pass


class SSHException(Exception):
    pass


class UnknownDriverError(Exception):
    pass


def test_stub_auth_maps():
    code, kind, _d = map_exception(NetmikoAuthenticationException("x"))
    assert (code, kind) == ("NETMIKO_AUTH_FAILED", "authentication")


def test_stub_read_timeout_maps():
    code, kind, _d = map_exception(ReadTimeout("x"))
    assert (code, kind) == ("NETMIKO_TIMEOUT", "protocol-response")


def test_stub_config_invalid_maps():
    code, kind, _d = map_exception(ConfigInvalidException("x"))
    assert (code, kind) == ("COMMAND_REJECTED", "command-acceptance")


def test_stub_ssh_exception_maps():
    code, kind, _d = map_exception(SSHException("x"))
    assert (code, kind) == ("NETMIKO_SSH_FAILED", "connectivity")


def test_unmapped_exception_is_worker_error_not_connectivity():
    code, kind, _d = map_exception(UnknownDriverError("x"))
    assert (code, kind) == ("WORKER_ERROR", "protocol-response")


def test_subclass_maps_through_parent_name():
    class MyAuth(NetmikoAuthenticationException):
        pass

    code, kind, _d = map_exception(MyAuth("x"))
    assert (code, kind) == ("NETMIKO_AUTH_FAILED", "authentication")


def test_inline_command_rejection_detected():
    assert detect_command_rejection("show run\n% Invalid input detected at '^' marker.\n") == "invalid-input"
    assert detect_command_rejection("% Unknown command") == "unknown-command"
    assert detect_command_rejection("% Incomplete command") == "incomplete-command"
    assert detect_command_rejection("GigabitEthernet0/0 is up") is None


def test_command_rejected_error_maps():
    code, kind, detail = map_driver_error(CommandRejected("invalid-input"), phase="command")
    assert (code, kind, detail) == ("COMMAND_REJECTED", "command-acceptance", "invalid-input")


def test_host_key_mismatch_maps_before_auth():
    code, kind, detail = map_driver_error(HostKeyMismatch("mismatch"), phase="connect")
    assert (code, kind) == ("HOST_KEY_MISMATCH", "connectivity")


def test_host_key_unavailable_maps_to_ssh_failed():
    code, kind, _d = map_driver_error(HostKeyUnavailable("no paramiko"), phase="connect")
    assert (code, kind) == ("NETMIKO_SSH_FAILED", "connectivity")
