"""#86 config.apply: typed ops, shadow no-mutate, real canary."""
import socket
import threading

import pytest

from molecule_relay.apply_ops import ApplyOpError, render_ops, validate_apply
from molecule_relay.capabilities import CapabilityContext, run_capability
from molecule_relay.drivers import FakeDriver, TcpCliDriver
from molecule_relay.evidence import EvidenceBuffer
import tempfile

OPS = [{"op": "set_hostname", "name": "demo-eos1"},
       {"op": "set_interface_description", "interface": "Ethernet1", "description": "uplink core"},
       {"op": "set_ntp_server", "address": "10.10.10.10"}]


def ctx(driver, apply):
    return CapabilityContext(ci_id="CI-1", platform="eos", driver=driver,
                             evidence=EvidenceBuffer(tempfile.mkdtemp(), "job1"),
                             read_timeout=5, apply=apply)


def test_shadow_never_mutates():
    d = FakeDriver({"show running-config": "hostname old\n"})
    r = run_capability("config.apply", ctx(d, {"mode": "shadow", "canary": False, "ops": OPS}))
    assert r["status"] == "completed"
    assert r["details"]["applied"] is False
    assert d.config_lines == []
    assert r["configHashes"]["before"].startswith("sha256:")


def test_real_canary_applies_and_postchecks():
    d = FakeDriver({"show running-config": "hostname old\n"})
    r = run_capability("config.apply", ctx(d, {"mode": "real", "canary": True, "ops": OPS}))
    assert r["status"] == "completed", r
    assert r["details"]["applied"] is True
    assert "hostname demo-eos1" in d.config_lines


def test_real_without_canary_refused():
    with pytest.raises(ApplyOpError):
        validate_apply({"mode": "real", "canary": False, "ops": OPS})


def test_arbitrary_cli_refused():
    for bad in ([{"op": "raw", "cmd": "reload"}],
                [{"op": "set_hostname", "name": "x; reload"}],
                [{"op": "set_interface_description", "interface": "Ethernet1",
                  "description": "a | tee"}]):
        with pytest.raises(ApplyOpError):
            render_ops("eos", bad)


def test_tcp_cli_driver_collect_and_apply():
    """Lab TCP console fixture: banner prompt, show + configure."""
    srv = socket.socket(); srv.bind(("127.0.0.1", 0)); srv.listen(1)
    port = srv.getsockname()[1]
    state = {"cfg": "hostname switch1\n"}

    def serve():
        conn, _ = srv.accept()
        f = conn.makefile("rwb", buffering=0)
        f.write(b"Drones EOS switch1\nswitch1>")
        while True:
            line = f.readline()
            if not line:
                break
            cmd = line.decode().strip()
            if cmd == "show running-config":
                f.write(state["cfg"].encode() + b"\nswitch1#")
            elif cmd.startswith("hostname "):
                state["cfg"] += cmd + "\n"; f.write(b"switch1(config)#")
            else:
                f.write(b"switch1#")
        conn.close()

    threading.Thread(target=serve, daemon=True).start()
    d = TcpCliDriver({"address": "127.0.0.1", "port": port, "transport": "tcp-cli"},
                     {"username": "molecule", "password": "x"}, connect_timeout=5)
    r = run_capability("config.apply", ctx(d, {"mode": "real", "canary": True,
                                               "ops": [{"op": "set_hostname", "name": "demo-eos1"}]}))
    d.close(); srv.close()
    assert r["status"] == "completed", r
    assert "hostname demo-eos1" in state["cfg"]

def test_malformed_apply_result_carries_target_not_missing():
    """GUI once sent set_hostname{hostname} (worker wants {name}):
    refused pre-contact, and the failed result must carry the target
    so the engine does not report MISSING_TARGET_RESULT."""
    from helpers import FakeDriverFactory, make_envelope, make_job, make_worker
    factory = FakeDriverFactory({"show running-config": "hostname old\n"})
    worker, _stdin, _stdout, _stderr = make_worker(factory)
    job = make_job(
        envelope=make_envelope(capability="config.apply", planRef="e2e-1",
                               target={"ciId": "CI-100", "managementEndpointRef": "ep_1"}),
        apply={"mode": "shadow", "canary": False,
               "ops": [{"op": "set_hostname", "hostname": "demo-eos1"}]},
    )
    result = worker.handle_job(job)
    assert result["status"] == "failed"
    assert result["capabilityResults"], result
    assert result["capabilityResults"][0]["ciId"] == "CI-100"
    assert result["capabilityResults"][0]["failureCode"] == "WORKER_ERROR"
    assert factory.built == []  # refused before device contact

def test_add_vlan_eos_and_iosxe_render_and_postcheck():
    op = {"op": "add_vlan", "vlanId": 15, "name": "user-vlan-15-ull",
          "gateway": "10.0.15.1"}
    eos = render_ops("eos", [op])
    assert "interface Vlan15" in eos and "ip address 10.0.15.1/24" in eos
    ios = render_ops("ios-xe", [op])
    assert ios[:2] == ["vlan 15", "name user-vlan-15-ull"]
    assert "ip address 10.0.15.1 255.255.255.0" in ios
    d = FakeDriver({"show running-config": "hostname switch01\n"})
    r = run_capability("config.apply", ctx(d, {"mode": "real", "canary": True, "ops": [op]}))
    assert r["status"] == "completed", r
    assert r["details"]["postcheck"] == "passed"

def test_add_vlan_out_of_range_and_metachars_refused():
    for bad in ({"op": "add_vlan", "vlanId": 9, "name": "x", "gateway": "10.0.9.1"},
                {"op": "add_vlan", "vlanId": 21, "name": "x", "gateway": "10.0.21.1"},
                {"op": "add_vlan", "vlanId": 15, "name": "x; reload", "gateway": "10.0.15.1"},
                {"op": "add_vlan", "vlanId": 15, "name": "x", "gateway": "not-an-ip"}):
        with pytest.raises(ApplyOpError):
            render_ops("eos", [bad])

def test_remove_vlan_rollback_render_and_absent_postcheck():
    add = {"op": "add_vlan", "vlanId": 15, "name": "user-vlan-15-ull",
           "gateway": "10.0.15.1"}
    rem = {"op": "remove_vlan", "vlanId": 15, "name": "user-vlan-15-ull",
           "gateway": "10.0.15.1"}
    assert render_ops("eos", [rem]) == ["no interface Vlan15"]
    assert render_ops("ios-xe", [rem]) == ["no interface Vlan15", "no vlan 15"]
    d = FakeDriver({"show running-config": "hostname switch01\n"})
    r = run_capability("config.apply", ctx(d, {"mode": "real", "canary": True, "ops": [add]}))
    assert r["status"] == "completed", r
    r = run_capability("config.apply", ctx(d, {"mode": "real", "canary": True, "ops": [rem]}))
    assert r["status"] == "completed", r
    assert r["details"]["postcheck"] == "passed"
