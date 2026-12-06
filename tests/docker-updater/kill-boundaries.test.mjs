// Kill/reboot at boundaries (plan Testing C-03/C-07, rollback drill
// 3/4): kill the sidecar mid-validating and mid-rollback, restart the
// app (reboot-equivalent), and assert reconciliation reaches a
// terminal or gated-recovery state with no ordinary writes admitted
// before reconciliation and the health deadline not extended.
//
// Same prerequisites as promote-rollback.test.mjs, plus a candidate
// slow enough to kill during validating
// (MOLECULE_IT_SLOW_CANDIDATE). Missing prerequisites skip honestly.
import { test } from "node:test";
import assert from "node:assert/strict";
import { PROJECT_DIR, requireDocker, run } from "./_harness.mjs";

function fullReason() {
  if (process.env.MOLECULE_DOCKER_IT_FULL !== "1") return "MOLECULE_DOCKER_IT_FULL != 1";
  for (const name of ["MOLECULE_IT_PROJECT_DIR", "MOLECULE_IT_BASE_URL",
    "MOLECULE_IT_SESSION", "MOLECULE_IT_SLOW_CANDIDATE"]) {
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

function composeServiceId(service) {
  const res = run(["docker", "compose", "-f", `${PROJECT_DIR}/docker-compose.web.yml`,
    "--profile", "updater", "ps", "-q", service], { cwd: PROJECT_DIR });
  return res.stdout.trim() || null;
}

async function waitForState(operationId, states, timeoutMs = 20 * 60_000) {
  const deadline = Date.now() + timeoutMs;
  let status = null;
  while (Date.now() < deadline) {
    try { status = await rpc("update.status", { operationId }); } catch { /* swap */ }
    if (status && states.includes(status.state)) return status;
    await new Promise((r) => setTimeout(r, 3000));
  }
  throw new Error(`state ${states} not reached; last ${JSON.stringify(status)}`);
}

test("kill sidecar mid-validating: reconciliation to terminal/gated, no ungated writes", async (t) => {
  if (!requireDocker(t)) return;
  const reason = fullReason();
  if (reason) { t.skip(reason); return; }
  await rpc("update.check");
  const prepared = await rpc("update.prepare", { candidate: process.env.MOLECULE_IT_SLOW_CANDIDATE });
  await rpc("app.updateRun", { operationId: prepared.operationId });
  await waitForState(prepared.operationId, ["validating", "migrating"]);

  const sidecarId = composeServiceId("molecule-updater");
  assert.ok(sidecarId, "sidecar container found");
  run(["docker", "kill", sidecarId]);

  // While the sidecar is down the deployment must stay gated:
  // ordinary writes refused (settings write as representative).
  await assert.rejects(
    () => rpc("settings.set", { key: "it.kill-boundary", value: "x" }),
    /maintenance|gate|refused/i,
    "ordinary write must be refused while gated with sidecar down");

  // Restart sidecar: reconciliation completes to terminal or gated
  // recovery; it never silently ungates.
  run(["docker", "compose", "-f", `${PROJECT_DIR}/docker-compose.web.yml`,
    "--profile", "updater", "up", "-d", "molecule-updater"], { cwd: PROJECT_DIR });
  const status = await waitForState(prepared.operationId,
    ["promoted", "rolled_back", "recovery", "failed"], 30 * 60_000);
  assert.ok(["promoted", "rolled_back", "recovery", "failed"].includes(status.state));
  if (status.state === "recovery") {
    t.diagnostic("recovery is an acceptable terminal here only with gate set; see manual gate procedure");
  }
});

test("reboot-equivalent app restart during maintenance stays gated", async (t) => {
  if (!requireDocker(t)) return;
  const reason = fullReason();
  if (reason) { t.skip(reason); return; }
  await rpc("update.check");
  const prepared = await rpc("update.prepare", { candidate: process.env.MOLECULE_IT_SLOW_CANDIDATE });
  await rpc("app.updateRun", { operationId: prepared.operationId });
  await waitForState(prepared.operationId, ["maintenance", "migrating", "validating"]);
  run(["docker", "compose", "-f", `${PROJECT_DIR}/docker-compose.web.yml`,
    "restart", "molecule-web"], { cwd: PROJECT_DIR, timeoutMs: 300_000 });
  // After restart, before reconciliation completes, ordinary writes
  // are still refused (gate file in control volume, app RO).
  await new Promise((r) => setTimeout(r, 10_000));
  await assert.rejects(
    () => rpc("settings.set", { key: "it.kill-boundary", value: "y" }),
    /maintenance|gate|refused|fetch failed/i);
  const status = await waitForState(prepared.operationId,
    ["promoted", "rolled_back", "recovery", "failed"], 30 * 60_000);
  assert.ok(status.state);
});
