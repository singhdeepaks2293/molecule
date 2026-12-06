// Privilege-boundary + UID/GID mapping acceptance (plan Testing
// corrections 2, 3, 8; D10 step 8). Adoption acceptance, not deferred:
// entrypoint PID 1, engine UID 10002, web UID 10001, web cannot reach
// the internal socket or read db/dek, sidecar peer verification,
// fake-listener rejection — all live against the actual deployment.
//
// Run on the target host after adoption + recreate:
//   MOLECULE_DOCKER_IT=1 MOLECULE_IT_PROJECT_DIR=/path/to/project \
//   node --test tests/docker-updater/privilege-boundary.test.mjs
import { test } from "node:test";
import assert from "node:assert/strict";
import { PROJECT_DIR, requireDocker, run } from "./_harness.mjs";

test("adopt.mjs verify: full privilege-boundary acceptance passes live", async (t) => {
  if (!requireDocker(t)) return;
  if (!PROJECT_DIR) {
    t.skip("MOLECULE_IT_PROJECT_DIR not set (adopted deployment project directory required)");
    return;
  }
  const args = ["node", "scripts/adopt/adopt.mjs", "verify", "--project-dir", PROJECT_DIR];
  if (process.env.MOLECULE_IT_RECORD) args.push("--record", process.env.MOLECULE_IT_RECORD);
  if (process.env.MOLECULE_IT_HEALTH_URL) args.push("--health-url", process.env.MOLECULE_IT_HEALTH_URL);
  const res = run(args, { timeoutMs: 300_000 });
  t.diagnostic(res.stdout);
  assert.equal(res.status, 0,
    `privilege-boundary acceptance failed; adapter must stay unavailable.\n${res.stdout}\n${res.stderr}`);
  const report = JSON.parse(res.stdout);
  assert.equal(report.assessment.ok, true);
  for (const check of report.assessment.checks) {
    assert.equal(check.ok, true, `${check.name}: ${check.detail}`);
  }
});

test("app container holds no update secret and no socket credential", async (t) => {
  if (!requireDocker(t)) return;
  if (!PROJECT_DIR) { t.skip("MOLECULE_IT_PROJECT_DIR not set"); return; }
  const ps = run(["docker", "compose", "-f", `${PROJECT_DIR}/docker-compose.web.yml`,
    "ps", "-q", "molecule-web"], { cwd: PROJECT_DIR });
  const appId = ps.stdout.trim();
  if (!appId) { t.skip("app container not running in the IT project"); return; }
  const env = run(["docker", "inspect", "--format", "{{json .Config.Env}}", appId]);
  assert.ok(!/MOLECULE_UPDATE_SECRET|PRIVATE_KEY|SIGNING/.test(env.stdout),
    "no update secret may exist in the app container environment");
  const mounts = run(["docker", "inspect", "--format", "{{json .Mounts}}", appId]);
  assert.ok(!mounts.stdout.includes("docker.sock"), "app must never mount the Docker socket");
  assert.ok(!mounts.stdout.includes("molecule-updater-keys"), "app must never mount the keys volume");
  assert.ok(!mounts.stdout.includes("molecule-updater-journal"), "app must never mount the journal volume");
});
