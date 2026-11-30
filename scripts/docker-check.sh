#!/usr/bin/env bash
# Molecule MVP check: engine smoke test + headless Electron start.
# Run by `docker compose up --build` (or directly in a fresh extract).
# Exits 0 only when both checks pass. Fresh throwaway state every run.
set -u
export ELECTRON_DISABLE_SANDBOX=1

PASS=0
FAIL=0

echo "== Molecule MVP check =="

echo "-- 1/2 engine smoke test (stdio JSON-RPC, fresh data dir) --"
if node scripts/engine-smoke.mjs; then
  PASS=$((PASS + 1))
  echo "CHECK engine-smoke: PASS"
else
  FAIL=$((FAIL + 1))
  echo "CHECK engine-smoke: FAIL"
fi

echo "-- 2/2 headless Electron start (Xvfb, fresh home + data dir) --"
export HOME="$(mktemp -d)"
export MOLECULE_DATA_DIR="$(mktemp -d)"
xvfb-run -a timeout 25 npm start > /tmp/molecule-electron.log 2>&1 &
ELECTRON_JOB=$!
sleep 18
if kill -0 "$ELECTRON_JOB" 2>/dev/null; then
  PASS=$((PASS + 1))
  echo "CHECK electron-start: PASS (app still running after 18s under Xvfb)"
  kill "$ELECTRON_JOB" 2>/dev/null || true
  wait "$ELECTRON_JOB" 2>/dev/null || true
else
  wait "$ELECTRON_JOB"
  CODE=$?
  FAIL=$((FAIL + 1))
  echo "CHECK electron-start: FAIL (exited with code ${CODE})"
  tail -n 30 /tmp/molecule-electron.log
fi

echo "== RESULT: ${PASS} passed, ${FAIL} failed =="
[ "$FAIL" -eq 0 ]
