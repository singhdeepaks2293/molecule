# Transport packet-capture log (#86 phase 3)

Per standing rule: symptom/goal, capture evidence (decoded
summary + saved pcap path), root-cause reasoning, fix,
verification capture. Lab only; shadow before canary.
Capture needs CAP_NET_RAW on the lab host (tcpdump in the web
container lacks it — capture on the host/lab bridge).

## Template (copy per transport test)
- Date/device/transport/mode (shadow|canary):
- Goal/symptom:
- Capture: `tcpdump -i <lab-if> -w /tmp/<transport>-<date>.pcap host <device> and port <22|161|443>`
- Decoded summary (flows, auth exchange shape — never secrets,
  fixed command/OID set, response, post-check):
- Root cause / reasoning from packets:
- Fix:
- Verification capture:

## Fixture verification (no live device)
- SSH: russh server fixture (pin match/mismatch-before-auth,
  auth cap 2, only `show version`) — transport.rs tests.
- SNMPv3: in-process UDP agent fixture (discovery Report,
  wrong-secret Report, authPriv GetResponse, HMAC verify,
  AES-CFB decrypt, typed facts) — snmp.rs tests; HMAC
  RFC 4231 + AES-CFB NIST SP 800-38A vectors.
- eAPI: stubbed JSON-RPC (TLS verify default on, lab opt-out
  explicit, error/result-count refusal) — relay/tests.
- NetBox: ETag proof-or-cut is exercised live by
  `writeback.probe` (304 + stale-If-Match 412) against the
  deployed NetBox before any write; record result here.

## Owed live captures
- SSH discovery shadow then canary (real SSH device).
- SNMPv3 authPriv shadow then canary (udp/161, authPriv flags
  visible, payload encrypted).
- EOS eAPI shadow then canary (tcp/443, TLS handshake +
  encrypted runCmds; hostname post-check fetch).
- NetBox writeback canary (HTTP: GET 304 probe, stale PATCH
  412, approved PATCH 200 + read-back GET).
