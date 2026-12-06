#!/usr/bin/env python3
"""Peer-credential-verifying Unix-socket RPC proxy (plan D2, B-02).

Node stdlib exposes no SO_PEERCRED, so the sidecar spawns this helper
per RPC: it connects to the engine's internal socket, reads
SO_PEERCRED, refuses unless the peer UID equals --expected-uid (the
engine UID as mapped in the sidecar's user namespace, proven at
adoption), then forwards one JSON line from stdin and prints the one
JSON response line to stdout.

Exit codes: 0 ok, 2 peer-uid mismatch, 3 connect/io error, 4 timeout.
The sidecar image bundles python3 for exactly this helper.
"""
import argparse
import socket
import struct
import sys


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--socket", required=True)
    ap.add_argument("--expected-uid", required=True, type=int)
    ap.add_argument("--timeout", type=float, default=30.0)
    args = ap.parse_args()

    request = sys.stdin.buffer.readline()
    if not request:
        print("peercred: empty request", file=sys.stderr)
        return 3

    sock = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
    sock.settimeout(args.timeout)
    try:
        sock.connect(args.socket)
    except OSError as e:
        print(f"peercred: connect failed: {e}", file=sys.stderr)
        return 3

    # struct ucred { pid_t pid; uid_t uid; gid_t gid; }
    creds = sock.getsockopt(socket.SOL_SOCKET, socket.SO_PEERCRED,
                            struct.calcsize("iII"))
    _pid, uid, _gid = struct.unpack("iII", creds)
    if uid != args.expected_uid:
        print(f"peercred: peer uid {uid} != expected engine uid "
              f"{args.expected_uid}; refusing", file=sys.stderr)
        sock.close()
        return 2

    try:
        sock.sendall(request if request.endswith(b"\n") else request + b"\n")
        buf = b""
        while not buf.endswith(b"\n"):
            chunk = sock.recv(65536)
            if not chunk:
                break
            buf += chunk
            if len(buf) > 16 * 1024 * 1024:
                print("peercred: response too large", file=sys.stderr)
                return 3
    except socket.timeout:
        print("peercred: timed out", file=sys.stderr)
        return 4
    except OSError as e:
        print(f"peercred: io error: {e}", file=sys.stderr)
        return 3
    finally:
        sock.close()

    if not buf:
        print("peercred: empty response", file=sys.stderr)
        return 3
    sys.stdout.buffer.write(buf if buf.endswith(b"\n") else buf + b"\n")
    return 0


if __name__ == "__main__":
    sys.exit(main())
