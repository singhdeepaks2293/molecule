#!/usr/bin/env python3
"""Flaky worker for #98: dies early on first N spawns (counter file
in RELAY_FLAKY_COUNTER, N in RELAY_FLAKY_DIE_TIMES, default 2),
then execs the healthy fake worker beside this file."""
import os
import sys

counter = os.environ.get("RELAY_FLAKY_COUNTER", "")
die_times = int(os.environ.get("RELAY_FLAKY_DIE_TIMES", "2"))
count = 0
if counter and os.path.exists(counter):
    with open(counter) as f:
        count = int(f.read().strip() or "0")
count += 1
if counter:
    with open(counter, "w") as f:
        f.write(str(count))
if count <= die_times:
    print(f"flaky worker dying early (spawn {count})", file=sys.stderr, flush=True)
    sys.exit(1)
fake = os.path.join(os.path.dirname(os.path.abspath(__file__)), "fake_relay_worker.py")
os.execv(sys.executable, [sys.executable, fake])
