"""Failure-mapping tests with the REAL netmiko 4.8.0 exception classes.

A fake driver raises the real classes (imported from the installed
netmiko); the worker's mapping must produce the verified codes. If
netmiko is NOT installed these tests SKIP — they must never fake-pass
with stub classes. (The name-based fallback path is covered separately
in test_mapping.py with explicitly labelled stub classes.)
"""

import pytest

netmiko_exceptions = pytest.importorskip("netmiko.exceptions")
paramiko_exc = pytest.importorskip("paramiko.ssh_exception")

from molecule_relay.capabilities import CapabilityContext, run_capability
from molecule_relay.drivers import FakeDriver
from molecule_relay.evidence import EvidenceBuffer
from molecule_relay.failures import map_exception

import tempfile


def _ctx(driver):
    evidence = EvidenceBuffer(tempfile.mkdtemp(prefix="relay-evidence-"), "job_test")
    return CapabilityContext(
        ci_id="CI-100",
        platform="ios-xe",
        driver=driver,
        evidence=evidence,
        read_timeout=60,
    )


def _run_with(exc):
    ctx = _ctx(FakeDriver({"show running-config": exc, "show startup-config": ""}))
    return run_capability("config.fetch", ctx)


def test_real_auth_exception_maps():
    result = _run_with(netmiko_exceptions.NetmikoAuthenticationException("auth failed"))
    assert result["status"] == "failed"
    assert result["failureCode"] == "NETMIKO_AUTH_FAILED"
    assert result["failureKind"] == "authentication"


def test_real_read_timeout_maps_to_protocol_response():
    result = _run_with(netmiko_exceptions.ReadTimeout("pattern not found"))
    assert result["failureCode"] == "NETMIKO_TIMEOUT"
    assert result["failureKind"] == "protocol-response"


def test_real_netmiko_timeout_connect_phase_is_connectivity():
    code, kind, _detail = map_exception(
        netmiko_exceptions.NetmikoTimeoutException("timed out"), phase="connect"
    )
    assert code == "NETMIKO_TIMEOUT"
    assert kind == "connectivity"


def test_real_netmiko_timeout_command_phase_is_protocol_response():
    code, kind, _detail = map_exception(
        netmiko_exceptions.NetmikoTimeoutException("timed out"), phase="command"
    )
    assert code == "NETMIKO_TIMEOUT"
    assert kind == "protocol-response"


def test_real_config_invalid_maps_to_command_rejected():
    result = _run_with(netmiko_exceptions.ConfigInvalidException("Invalid input detected"))
    assert result["failureCode"] == "COMMAND_REJECTED"
    assert result["failureKind"] == "command-acceptance"


def test_real_connection_exception_maps_to_ssh_failed():
    result = _run_with(netmiko_exceptions.ConnectionException("connection failed"))
    assert result["failureCode"] == "NETMIKO_SSH_FAILED"
    assert result["failureKind"] == "connectivity"


def test_real_paramiko_ssh_exception_maps_to_ssh_failed():
    result = _run_with(paramiko_exc.SSHException("no existing session"))
    assert result["failureCode"] == "NETMIKO_SSH_FAILED"
    assert result["failureKind"] == "connectivity"


def test_real_enable_value_error_maps_to_state_mismatch():
    # enable() raises plain ValueError in netmiko 4.8.0 — no dedicated class.
    result = _run_with(ValueError("Failed to enter enable mode. Please ensure you pass the 'secret' argument."))
    assert result["failureCode"] == "STATE_MISMATCH"
    assert result["failureKind"] == "resulting-state"


def test_real_classes_exist_with_expected_names():
    # Guards against an upstream rename silently changing the mapping:
    # these names were verified against the 4.8.0 sdist.
    for name in (
        "NetmikoAuthenticationException",
        "NetmikoTimeoutException",
        "ReadTimeout",
        "ConfigInvalidException",
        "ConnectionException",
        "NetmikoParsingException",
    ):
        assert hasattr(netmiko_exceptions, name), "netmiko 4.8.0 lost %s" % name
    # And the class the design doc implied does NOT exist:
    assert not hasattr(netmiko_exceptions, "NetmikoReadTimeoutException")
