# Relay config.apply packet-capture log (#86)
Per standing rule: symptom, capture evidence, how root cause was
found, root cause, fix, verification capture. Lab only.

## Template (copy per test)
- Date/device/transport:
- Goal/symptom:
- Capture: `tcpdump -i <lab-if> -w /tmp/relay-apply-<date>.pcap host <device> and port <2200|443|22>`
- Decoded summary (flows, prompts, apply lines, post-check fetch):
- Root cause / reasoning from packets:
- Fix:
- Verification capture (shadow diff, then canary apply + post-check):

## 2026-12-13 fixture verification (no live device)
- Goal: prove typed-op apply path before live lab.
- Evidence: relay/tests/test_config_apply.py TCP-CLI socket fixture
  (banner prompt, show running-config, configure, hostname apply,
  post-check) 5/5 PASS; shadow mutates nothing; arbitrary CLI refused.
- Live Drones switch1 capture still owed before real-mode enable:
  shadow collect/apply on 172.24.23.4:2200 with pcap saved + logged here.
