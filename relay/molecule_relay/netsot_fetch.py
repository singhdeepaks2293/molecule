"""#99 typed Relay op ``sot.fetch``: Relay-mediated netsot transport.

One fixed operation only: GET /health or GET /entities/<kind> on a
configured netsot canonical API. No arbitrary method/path/headers.
Fail-closed SSRF policy mirrors the engine adapter policy: metadata/
link-local/multicast/unspecified always refused; private/loopback
need allowPrivateNetwork; plaintext http to non-loopback needs
allowInsecureHttp; redirects never followed; body capped; credential
is per-job injected, never logged/persisted/returned.
"""
from __future__ import annotations

import ipaddress
import json
import socket
import urllib.error
import urllib.request
from typing import Any
from urllib.parse import urlparse

KINDS = ("site", "vlan", "device", "interface", "prefix", "ipaddress")
MAX_BODY = 5 * 1024 * 1024


class SotFetchError(ValueError):
    pass


def _ip_refused(ip: ipaddress._BaseAddress, allow_private: bool) -> bool:
    if ip.is_unspecified or ip.is_multicast or ip.is_link_local:
        return True
    if isinstance(ip, ipaddress.IPv6Address) and ip.ipv4_mapped:
        return _ip_refused(ip.ipv4_mapped, allow_private)
    if ip.is_private or ip.is_loopback or ip.is_reserved:
        return not allow_private
    return False


def validate_op(op: Any) -> dict[str, Any]:
    if not isinstance(op, dict):
        raise SotFetchError("sot.fetch op must be an object")
    allowed = {"op", "baseUrl", "path", "authScheme", "credential",
               "allowPrivateNetwork", "allowInsecureHttp", "timeoutS"}
    unknown = set(op) - allowed
    if unknown:
        raise SotFetchError(f"unknown sot.fetch fields: {sorted(unknown)}")
    if op.get("op") != "sot.fetch":
        raise SotFetchError("op must be sot.fetch")
    path = op.get("path")
    ok_path = path == "/health" or (
        isinstance(path, str) and path.startswith("/entities/")
        and path.split("?", 1)[0].removeprefix("/entities/") in KINDS
        and path.split("?", 1)[1:] in ([], ["limit=1000"]))
    if not ok_path:
        raise SotFetchError("path must be /health or /entities/<kind>?limit=1000")
    base = op.get("baseUrl")
    if not isinstance(base, str):
        raise SotFetchError("baseUrl required")
    u = urlparse(base)
    if u.scheme not in ("http", "https") or not u.hostname or u.username or u.password:
        raise SotFetchError("baseUrl must be http(s) without credentials")
    if u.query or u.fragment or ".." in u.path:
        raise SotFetchError("baseUrl query/fragment/dotdot refused")
    scheme = op.get("authScheme", "none")
    if scheme not in ("none", "bearer", "api-key", "basic"):
        raise SotFetchError("authScheme must be none|bearer|api-key|basic")
    cred = op.get("credential")
    if scheme != "none" and not (isinstance(cred, str) and cred):
        raise SotFetchError("credential required for authScheme")
    if scheme == "none" and cred:
        raise SotFetchError("credential refused with authScheme none")
    allow_private = op.get("allowPrivateNetwork") is True
    allow_insecure = op.get("allowInsecureHttp") is True
    host = u.hostname
    is_loop = host == "localhost"
    try:
        ips = [ipaddress.ip_address(host)]
        is_loop = is_loop or ips[0].is_loopback
    except ValueError:
        try:
            infos = socket.getaddrinfo(host, u.port or (443 if u.scheme == "https" else 80),
                                       proto=socket.IPPROTO_TCP)
        except OSError as exc:
            raise SotFetchError(f"host does not resolve: {host}") from exc
        ips = [ipaddress.ip_address(i[4][0]) for i in infos]
        if not ips:
            raise SotFetchError(f"host does not resolve: {host}")
    if any(_ip_refused(ip, allow_private) for ip in ips):
        raise SotFetchError("target address refused by SSRF policy")
    if u.scheme == "http" and not is_loop and not allow_insecure:
        raise SotFetchError("plaintext http to non-loopback refused")
    timeout = op.get("timeoutS", 30)
    if not isinstance(timeout, (int, float)) or not (1 <= timeout <= 60):
        raise SotFetchError("timeoutS must be 1..60")
    return {"url": base.rstrip("/") + path, "authScheme": scheme,
            "credential": cred, "timeoutS": float(timeout)}


class _NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *a, **k):  # noqa: ANN002, ANN003
        return None


def run_sot_fetch(op: Any, opener=None) -> dict[str, Any]:
    """Execute validated op. Returns {status, body}; raises SotFetchError."""
    v = validate_op(op)
    headers = {"Accept": "application/json"}
    if v["authScheme"] == "bearer":
        headers["Authorization"] = f"Bearer {v['credential']}"
    elif v["authScheme"] == "api-key":
        headers["X-API-Key"] = v["credential"]
    elif v["authScheme"] == "basic":
        import base64
        headers["Authorization"] = "Basic " + base64.b64encode(
            v["credential"].encode()).decode()
    req = urllib.request.Request(v["url"], headers=headers, method="GET")
    open_fn = opener or urllib.request.build_opener(_NoRedirect).open
    try:
        with open_fn(req, timeout=v["timeoutS"]) as res:
            status = int(res.status)
            raw = res.read(MAX_BODY + 1)
    except urllib.error.HTTPError as exc:  # non-2xx is data, not transport failure
        status = int(exc.code)
        raw = exc.read(MAX_BODY + 1) if hasattr(exc, "read") else b""
    except Exception as exc:  # transport ambiguity: fail closed, no detail leak
        raise SotFetchError(f"sot.fetch transport failed: {type(exc).__name__}") from exc
    if len(raw) > MAX_BODY:
        raise SotFetchError("sot.fetch response over 5MiB cap")
    try:
        body = json.loads(raw) if raw else None
    except ValueError:
        body = None
    return {"status": status, "body": body}
