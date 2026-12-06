// Full promote + rollback drills (plan Testing: Integration,
// Rollback drills). Throwaway Compose project + local bare repo as
// canonical remote via the test-only remote override; never run
// against the operator's real deployment.
//
// Prerequisites on the target host (all explicit; missing any skips):
//   MOLECULE_DOCKER_IT=1
//   MOLECULE_DOCKER_IT_FULL=1
//   MOLECULE_IT_PROJECT_DIR   throwaway project (adopted, sidecar up)
//   MOLECULE_IT_BASE_URL      web base URL, e.g. http://127.0.0.1:18080
//   MOLECULE_IT_SESSION       Admin session token for the throwaway app
//   MOLECULE_IT_CANDIDATE     candidate commit (with a migration)
//   MOLECULE_IT_FAILING_CANDIDATE  candidate that fails health
//   MOLECULE_IT_MIGRATING_FAILING_CANDIDATE candidate that migrates then fails
//
// The update is driven through the same surface the UI uses
// (check -> prepare -> app.updateRun -> update.status polling), so
// approval witnessing and the signed channel are exercised, not
// bypassed.
import { test } from "node:test";
import assert from "node:assert/strict";
import { PROJECT_DIR, inspect, requireDocker, run } from "./_harness.mjs";

function fullReason() {
  if (process.env.MOLECULE_DOCKER_IT_FULL !== "1") return "MOLECULE_DOCKER_IT_FULL != 1";
  for (const name of ["MOLECULE_IT_PROJECT_DIR", "MOLECULE_IT_BASE_URL",
    "MOLECULE_IT_SESSION", "MOLECULE_IT_CANDIDATE"]) {
    if (!process.env[name]) return `${name} not set`;
  }
  return null;
}

async function rpc(method, params = {}) {
  const res = await fetch(`${process.env.MOLECULE_IT_BASE_URL}/api/rpc`, {
    method: "POST",
    headers: {
      "content-type": "application/json",
      authorization: `Bearer ${process.env.MOLECULE_IT_SESSION}`,
    },
    body: JSON.stringify({ jsonrpc: "2.0", id: Date.now(), method, params }),
  });
  const body = await res.json();
  if (body.error) throw new Error(`${method}: ${JSON.stringify(body.error)}`);
  return body.result;
}

async function driveUpdate(candidate, timeoutMs = 45 * 60_000) {
  await rpc("update.check");
  const prepared = await rpc("update.prepare", { candidate });
  assert.equal(prepared.candidate ?? prepared.candidateCommit, candidate,
    "prepare must show the exact candidate hash");
  const accepted = await rpc("app.updateRun", { operationId: prepared.operationId });
  assert.ok(accepted, "updateRun accepted");
  const deadline = Date.now() + timeoutMs;
  let status = null;
  while (Date.now() < deadline) {
    try {
      status = await rpc("update.status", { operationId: prepared.operationId });
    } catch {
      // Container swap: reconnecting is expected during handover.
    }
    if (status && ["promoted", "rolled_back", "recovery", "failed"].includes(status.state)) {
      return { prepared, status };
    }
    await new Promise((r) => setTimeout(r, 5000));
  }
  throw new Error(`update did not reach a terminal state; last status ${JSON.stringify(status)}`);
}

function gatePresent() {
  const project = PROJECT_DIR.split("/").filter(Boolean).pop().toLowerCase().replace(/[^a-z0-9_-]/g, "");
  const res = run(["docker", "run", "--rm", "--network", "none", "--read-only",
    "-v", `${project}_molecule-updater-control:/control:ro`,
    "--entrypoint", "ls", "molecule-updater:current", "-A", "/control"]);
  return res.stdout.split("\n").includes("update-gate.json");
}

test("full promote: check -> prepare -> run -> final promotion", async (t) => {
  if (!requireDocker(t)) return;
  const reason = fullReason();
  if (reason) { t.skip(reason); return; }
  const candidate = process.env.MOLECULE_IT_CANDIDATE;
  const { status } = await driveUpdate(candidate);
  assert.equal(status.state, "promoted");
  // Aliases moved, gate cleared by the two-phase transition.
  const current = inspect("molecule-web:current");
  const candidateImage = inspect(`molecule-web:${candidate.slice(0, 12)}`);
  assert.equal(current.Id, candidateImage.Id);
  assert.equal(gatePresent(), false, "gate must be absent after attestation B");
  const health = await rpc("app.ping");
  assert.ok(health, "app healthy after promotion");
});

test("rollback drill 1: health-failing candidate -> previous serving", async (t) => {
  if (!requireDocker(t)) return;
  const reason = fullReason() ??
    (!process.env.MOLECULE_IT_FAILING_CANDIDATE ? "MOLECULE_IT_FAILING_CANDIDATE not set" : null);
  if (reason) { t.skip(reason); return; }
  const previousBefore = inspect("molecule-web:current")?.Id;
  const { status } = await driveUpdate(process.env.MOLECULE_IT_FAILING_CANDIDATE);
  assert.equal(status.state, "rolled_back");
  assert.equal(inspect("molecule-web:current")?.Id, previousBefore);
  assert.equal(gatePresent(), false);
  assert.ok(await rpc("app.ping"), "previous release serving after rollback");
});

test("rollback drill 2: migrating candidate fails health -> backup restore", async (t) => {
  if (!requireDocker(t)) return;
  const reason = fullReason() ??
    (!process.env.MOLECULE_IT_MIGRATING_FAILING_CANDIDATE
      ? "MOLECULE_IT_MIGRATING_FAILING_CANDIDATE not set" : null);
  if (reason) { t.skip(reason); return; }
  const previousBefore = inspect("molecule-web:current")?.Id;
  const { status } = await driveUpdate(process.env.MOLECULE_IT_MIGRATING_FAILING_CANDIDATE);
  assert.equal(status.state, "rolled_back");
  assert.equal(inspect("molecule-web:current")?.Id, previousBefore);
  assert.equal(gatePresent(), false);
  // Data preserved on the restored backup: first-admin still logs in
  // (auth.me with the IT session) and ping answers.
  assert.ok(await rpc("auth.me"));
});
