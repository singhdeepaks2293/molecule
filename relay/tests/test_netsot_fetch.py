"""#99 sot.fetch typed op: validation, SSRF, worker sig/replay."""
import io
import json
import time
from datetime import datetime, timedelta, timezone

import pytest

from molecule_relay import canonical
from molecule_relay.netsot_fetch import SotFetchError, run_sot_fetch, validate_op
from molecule_relay.worker import Worker

KEY = b"k" * 32
BASE = {"op": "sot.fetch", "baseUrl": "http://127.0.0.1:30501",
        "path": "/entities/device?limit=1000", "authScheme": "none",
        "allowPrivateNetwork": True}


def test_validate_ok_and_refusals():
    assert validate_op(BASE)["url"].endswith("/entities/device?limit=1000")
    for bad in [
        {**BASE, "path": "/entities/device?limit=5"},
        {**BASE, "path": "/admin"},
        {**BASE, "method": "POST"},
        {**BASE, "baseUrl": "http://169.254.169.254", "allowPrivateNetwork": True},
        {**BASE, "baseUrl": "http://192.168.1.18:30501", "allowPrivateNetwork": False,
         "allowInsecureHttp": True},
        {**BASE, "baseUrl": "http://example.com", "allowInsecureHttp": False},
        {**BASE, "authScheme": "bearer"},  # credential missing
        {**BASE, "credential": "x"},  # cred with none
    ]:
        with pytest.raises(SotFetchError):
            validate_op(bad)


class _Res:
    status = 200
    def read(self, n=-1): return json.dumps({"items": [], "completeness": "complete"}).encode()
    def __enter__(self): return self
    def __exit__(self, *a): return False


def test_run_fetch_bearer_header_not_returned():
    seen = {}
    def opener(req, timeout=None):
        seen["auth"] = req.headers.get("Authorization")
        return _Res()
    out = run_sot_fetch({**BASE, "authScheme": "bearer", "credential": "tok123"}, opener=opener)
    assert out == {"status": 200, "body": {"items": [], "completeness": "complete"}}
    assert seen["auth"] == "Bearer tok123"
    assert "tok123" not in json.dumps(out)


def _msg(op, nonce="n1", sig_key=KEY):
    exp = (datetime.now(timezone.utc) + timedelta(seconds=60)).isoformat().replace("+00:00", "Z")
    m = {"protocol": "molecule.relay/1", "kind": "sot-fetch", "jobId": "j1",
         "dispatchId": "d1", "nonce": nonce, "expiresAt": exp, "op": op}
    m["sig"] = canonical.hmac_sign(sig_key, m)
    return m


def test_worker_sig_replay_and_success(monkeypatch):
    monkeypatch.setattr("molecule_relay.worker.run_sot_fetch",
                        lambda op: {"status": 200, "body": {"ok": True}})
    w = Worker(KEY, "rg-lab", stdin=io.StringIO(), stdout=io.StringIO(), stderr=io.StringIO())
    bad = w.handle_sot_fetch(_msg(BASE, sig_key=b"x" * 32))
    assert bad["status"] == "rejected" and bad["reason"] == "bad-signature"
    ok = w.handle_sot_fetch(_msg(BASE))
    assert ok["status"] == "completed"
    assert ok["capabilityResults"][0]["facts"] == {"status": 200, "body": {"ok": True}}
    replay = w.handle_sot_fetch(_msg(BASE))
    assert replay["status"] == "rejected" and replay["reason"] == "nonce-replay"


def test_run_fetch_basic_header():
    seen = {}
    def opener(req, timeout=None):
        seen["auth"] = req.headers.get("Authorization")
        return _Res()
    out = run_sot_fetch({**BASE, "authScheme": "basic", "credential": "u:p"}, opener=opener)
    assert seen["auth"] == "Basic dTpw"
    assert "u:p" not in json.dumps(out)
