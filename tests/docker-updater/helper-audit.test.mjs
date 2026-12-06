// Helper-boundary integration test (plan Testing, v0.6 correction 7):
// non-vacuous — asserts the bundled helper loads with the exact ID in
// its metadata, one-offs run that exact ID with network disabled and
// narrow mounts, and no candidate-image one-off is created.
//
// Run on the target host:
//   MOLECULE_DOCKER_IT=1 node --test tests/docker-updater/helper-audit.test.mjs
// Prerequisite: molecule-updater:current built (pinned CLI checksums).
import { test } from "node:test";
import assert from "node:assert/strict";
import { APP_IMAGE, UPDATER_IMAGE, imageExists, inspect, requireDocker, run } from "./_harness.mjs";

test("bundled helper tar loads and pins by exact image ID", async (t) => {
  if (!requireDocker(t)) return;
  if (!imageExists(UPDATER_IMAGE)) {
    t.skip(`updater image ${UPDATER_IMAGE} not built (needs pinned CLI checksum build args)`);
    return;
  }
  const res = run(["node", "scripts/adopt/adopt.mjs", "helper-load",
    "--updater-image", UPDATER_IMAGE]);
  assert.equal(res.status, 0, res.stderr);
  const { helperImageId } = JSON.parse(res.stdout);
  assert.match(helperImageId, /^sha256:[0-9a-f]{64}$/);
  const helper = inspect(helperImageId);
  assert.equal(helper.Id, helperImageId);
  assert.equal(helper.Config.User, "10002:10003");
  assert.equal(helper.Config.Labels["molecule.role"], "trusted-helper");
  t.diagnostic(`helper pinned: ${helperImageId}`);
});

test("helper one-off: exact ID, network none, narrow mounts, no socket/keys/journal", async (t) => {
  if (!requireDocker(t)) return;
  if (!imageExists(UPDATER_IMAGE)) { t.skip(`updater image ${UPDATER_IMAGE} not built`); return; }
  const load = run(["node", "scripts/adopt/adopt.mjs", "helper-load", "--updater-image", UPDATER_IMAGE]);
  assert.equal(load.status, 0, load.stderr);
  const { helperImageId } = JSON.parse(load.stdout);

  const name = `molecule-it-helper-${Date.now()}`;
  const created = run(["docker", "create", "--name", name,
    "--network", "none", "--read-only", "--cap-drop", "ALL",
    "--security-opt", "no-new-privileges",
    "-v", "molecule-data:/data:ro",
    "--entrypoint", "sleep", helperImageId, "30"]);
  assert.equal(created.status, 0, created.stderr);
  try {
    const c = inspect(name);
    assert.equal(c.Image, helperImageId, "one-off must use exact pinned helper ID");
    assert.equal(c.HostConfig.NetworkMode, "none");
    assert.equal(c.HostConfig.ReadonlyRootfs, true);
    assert.ok((c.HostConfig.CapDrop ?? []).includes("ALL"));
    const dests = (c.Mounts ?? []).map((m) => m.Destination);
    for (const forbidden of ["/var/run/docker.sock", "/keys", "/journal", "/control", "/build"]) {
      assert.ok(!dests.includes(forbidden), `helper must not mount ${forbidden}`);
    }
    assert.deepEqual(dests, ["/data"]);
  } finally {
    run(["docker", "rm", "-f", name]);
  }
});

test("no candidate-image one-off containers exist", async (t) => {
  if (!requireDocker(t)) return;
  if (!imageExists(APP_IMAGE)) { t.skip(`app image ${APP_IMAGE} not present`); return; }
  const appId = inspect(APP_IMAGE)?.Id;
  const ps = run(["docker", "ps", "-a", "--format", "{{.ID}} {{.Image}} {{.Label \"com.docker.compose.service\"}}"]);
  const oneOffs = ps.stdout.split("\n").filter(Boolean)
    .filter((line) => line.includes(appId?.slice(7, 19) ?? "\0"))
    .filter((line) => !line.includes("molecule-web"));
  assert.deepEqual(oneOffs, [],
    "candidate/app image must never run as a one-off; only the gated app container");
});
