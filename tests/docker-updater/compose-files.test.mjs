// Operator override must reach every sidecar compose invocation:
// explicit -f disables Compose's automatic override loading.
import { test } from "node:test";
import assert from "node:assert/strict";
import { discoverComposeFiles } from "../../scripts/updater/lib/config.mjs";
import { ComposeDriver } from "../../scripts/updater/lib/compose.mjs";

test("recorded MOLECULE_COMPOSE_FILES wins verbatim", () => {
  const env = {
    MOLECULE_COMPOSE_FILES: "/home/end/molecule/docker-compose.web.yml:/home/end/molecule/docker-compose.override.yml",
    MOLECULE_PROJECT_DIR: "/home/end/molecule",
  };
  assert.deepEqual(discoverComposeFiles(env, () => false), [
    "/home/end/molecule/docker-compose.web.yml",
    "/home/end/molecule/docker-compose.override.yml",
  ]);
});

test("discovery fallback finds base + override in project dir", () => {
  const env = { MOLECULE_PROJECT_DIR: "/home/end/molecule" };
  assert.deepEqual(discoverComposeFiles(env, () => true), [
    "/home/end/molecule/docker-compose.web.yml",
    "/home/end/molecule/docker-compose.override.yml",
  ]);
  assert.deepEqual(
    discoverComposeFiles(env, (p) => p.endsWith("docker-compose.web.yml")),
    ["/home/end/molecule/docker-compose.web.yml"]);
  assert.deepEqual(discoverComposeFiles({}, () => true), []);
});

test("driver argv lists base then override -f in order", () => {
  const d = new ComposeDriver({
    projectName: "molecule", projectDirectory: "/home/end/molecule",
    composeFiles: [
      "/home/end/molecule/docker-compose.web.yml",
      "/home/end/molecule/docker-compose.override.yml",
    ],
    profiles: ["updater"],
  });
  const argv = d.baseArgv();
  const fIdx = argv.map((a, i) => (a === "-f" ? argv[i + 1] : null)).filter(Boolean);
  assert.deepEqual(fIdx, [
    "/home/end/molecule/docker-compose.web.yml",
    "/home/end/molecule/docker-compose.override.yml",
  ]);
});
