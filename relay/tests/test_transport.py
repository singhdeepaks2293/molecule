"""Endpoint transport honored for every job; never ssh fallback."""
import socket
import tempfile
import threading

import pytest

from molecule_relay.capabilities import CapabilityContext, run_capability
from molecule_relay.drivers import (DriverUnavailable, EapiDriver, TcpCliDriver,
                                   build_driver, map_driver_error,
                                   normalize_transport)
from molecule_relay.envelope import validate_job_message
from molecule_relay.evidence import EvidenceBuffer

CRED = {"username": "molecule", "password": "x"}
HK = {"algorithm": "none", "fingerprint": "none"}


def test_normalize_and_no_ssh_fallback():
    assert normalize_transport(" TCP_CLI ") == "tcp-cli"
    assert normalize_transport("eapi") == "eapi"
    assert normalize_transport(None) is None
    for ep in ({"address": "127.0.0.1", "port": 2200, "platform": "eos"},
               {"address": "127.0.0.1", "port": 2200, "platform": "eos",
                "transport": "telnet"}):
        with pytest.raises(DriverUnavailable):
            build_driver(ep, CRED, HK, 1, 1, tempfile.mkdtemp())


def test_eapi_selected_not_netmiko():
    d = build_driver({"address": "127.0.0.1", "port": 443, "platform": "eos",
                      "transport": "eapi"}, CRED, HK, 1, 1, tempfile.mkdtemp())
    assert isinstance(d, EapiDriver)


def test_non_ssh_connect_error_not_netmiko():
    for t in ("tcp-cli", "eapi"):
        code, kind, detail = map_driver_error(
            ConnectionRefusedError("refused"), phase="connect", transport=t)
        assert (code, kind) == ("TRANSPORT_FAILED", "connectivity")
        assert detail.startswith(t)


def test_envelope_rejects_unknown_transport():
    msg = {"endpoint": {"address": "1.2.3.4", "port": 2200,
                        "transport": "telnet", "platform": "eos"},
           "credential": CRED, "expectedHostKey": HK,
           "allowedTargets": ["CI-1"], "evidenceDir": "/tmp",
           "envelope": {"target": {"ciId": "CI-1"}, "capability": "inventory.collect"}}
    # required-fields gate may fire first; either way not ok
    ok, _reason, _d = validate_job_message(msg)
    assert not ok


def _tcp_cli_server():
    srv = socket.socket(); srv.bind(("127.0.0.1", 0)); srv.listen(5)
    port = srv.getsockname()[1]
    cfg = {"text": "hostname switch1\n"}

    def serve():
        while True:
            try:
                conn, _ = srv.accept()
            except OSError:
                return
            f = conn.makefile("rwb", buffering=0)
            f.write(b"Drones EOS switch1\nswitch1>")
            while True:
                line = f.readline()
                if not line:
                    break
                cmd = line.decode().strip()
                if cmd == "show version":
                    f.write(b"Arista DCS-7050\nEOS 4.28\nswitch1>")
                elif cmd == "show running-config":
                    f.write(cfg["text"].encode() + b"\nswitch1#")
                elif cmd.startswith("hostname "):
                    cfg["text"] += cmd + "\n"; f.write(b"switch1(config)#")
                else:
                    f.write(b"switch1#")
            conn.close()

    threading.Thread(target=serve, daemon=True).start()
    return srv, port, cfg


@pytest.mark.parametrize("capability,extra", [
    ("inventory.collect", {}),
    ("config.fetch", {}),
    ("config.apply", {"apply": {"mode": "shadow", "canary": False,
                                 "ops": [{"op": "set_hostname", "name": "demo-eos1"}]}}),
])
def test_all_jobs_use_tcp_cli(capability, extra):
    srv, port, _cfg = _tcp_cli_server()
    try:
        d = build_driver({"address": "127.0.0.1", "port": port, "platform": "eos",
                          "transport": "tcp-cli"}, CRED, HK, 5, 5, tempfile.mkdtemp())
        assert isinstance(d, TcpCliDriver)
        ctx = CapabilityContext(
            ci_id="CI-1", platform="eos", driver=d, transport="tcp-cli",
            evidence=EvidenceBuffer(tempfile.mkdtemp(), "job1"),
            read_timeout=5, **extra)
        r = run_capability(capability, ctx)
        d.close()
        assert r["status"] == "completed", r
        assert r.get("failureCode") != "NETMIKO_SSH_FAILED"
    finally:
        srv.close()


def test_eapi_jsonrpc_shadow_and_tls_default(monkeypatch):
    """eAPI: Basic auth from vault credential, TLS verify on by
    default, result-count enforced, error -> CommandRejected."""
    import json as _json
    import ssl as _ssl
    import urllib.request as _u
    from molecule_relay.drivers import CommandRejected
    seen = {}

    class Resp:
        def __enter__(self): return self
        def __exit__(self, *a): return False
        def read(self, n=-1):
            return _json.dumps({"result": [{"output": "hostname switch1\n"}]}).encode()

    def fake_urlopen(req, timeout=None, context=None):
        seen["url"] = req.full_url
        seen["auth"] = req.get_header("Authorization")
        seen["body"] = _json.loads(req.data.decode())
        seen["verify"] = context.verify_mode
        seen["check_hostname"] = context.check_hostname
        return Resp()

    monkeypatch.setattr(_u, "urlopen", fake_urlopen)
    d = EapiDriver({"address": "10.0.0.1", "port": 443, "platform": "eos",
                    "transport": "eapi"}, CRED)
    assert d.run_command("show running-config", 5) == "hostname switch1\n"
    assert seen["url"] == "https://10.0.0.1:443/command-api"
    assert seen["body"]["method"] == "runCmds"
    assert seen["body"]["params"]["cmds"] == ["show running-config"]
    assert seen["verify"] == _ssl.CERT_REQUIRED and seen["check_hostname"] is True
    assert seen["auth"].startswith("Basic ")

    # explicit lab opt-out only
    d2 = EapiDriver({"address": "10.0.0.1", "port": 443, "platform": "eos",
                     "transport": "eapi", "tlsVerify": False}, CRED)
    d2.run_command("show version", 5)
    assert seen["verify"] == _ssl.CERT_NONE

    # JSON-RPC error and result-count mismatch refuse
    class ErrResp(Resp):
        def read(self, n=-1):
            return _json.dumps({"error": {"code": -1}}).encode()
    monkeypatch.setattr(_u, "urlopen", lambda *a, **k: ErrResp())
    with pytest.raises(CommandRejected):
        d.run_command("show version", 5)
    monkeypatch.setattr(_u, "urlopen", lambda *a, **k: Resp())
    with pytest.raises(DriverUnavailable):
        d.run_config(["hostname x"], 5)  # 3 cmds, 1 result
