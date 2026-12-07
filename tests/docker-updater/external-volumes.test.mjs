// Adoption-seeded volumes (repo/keys/journal/control) are created
// by adoption before Compose runs, so they must be declared
// external with explicit project-prefixed names — a plain
// declaration warned "already exists but was not created by Docker
// Compose" on every up (live #35). Compose-created volumes
// (data/backups/build/rpc) stay plain so fresh installs still get
// them created automatically; the external four are created once
// by adoption, or manually per the compose header on a fresh
// non-adoption install.
import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import {
  EXTERNAL_VOLUMES, VOLUMES, transformCompose, volumeDeclarationLines,
} from "../../scripts/adopt/lib.mjs";

const EXTERNAL = [
  "molecule-repo",
  "molecule-updater-keys",
  "molecule-updater-journal",
  "molecule-updater-control",
];
const PLAIN = [
  "molecule-data",
  "molecule-updater-backups",
  "molecule-updater-build",
  "molecule-updater-rpc",
];

function declaration(text, name) {
  const lines = text.split("\n");
  const i = lines.findIndex((l) => l === `  ${name}:`);
  assert.notEqual(i, -1, `${name} declared at top level`);
  const body = [];
  for (let j = i + 1; j < lines.length && /^ {4}\S/.test(lines[j]); j++) {
    body.push(lines[j].trim());
  }
  return body;
}

function assertExternalDeclarations(text) {
  for (const name of EXTERNAL) {
    assert.deepEqual(declaration(text, name), [
      "external: true",
      `name: "\${COMPOSE_PROJECT_NAME:-molecule}_${name}"`,
    ], name);
  }
  for (const name of PLAIN) {
    assert.deepEqual(declaration(text, name), [], `${name} stays plain`);
  }
}

test("external volume set is exactly the adoption-seeded four", () => {
  assert.deepEqual([...EXTERNAL_VOLUMES].sort(), [...EXTERNAL].sort());
  assert.deepEqual(volumeDeclarationLines(VOLUMES.data), ["  molecule-data:"]);
});

test("shipped docker-compose.web.yml declares them external", () => {
  const compose = readFileSync(
    new URL("../../docker-compose.web.yml", import.meta.url), "utf8");
  assertExternalDeclarations(compose);
  // Fresh-install contract is documented where the operator runs it.
  assert.match(compose, /docker volume create "molecule_\$v"/);
  assert.match(compose, /Adoption \(docs\/docker-updater-adoption\.md\) creates and seeds/);
});

const ORIGINAL_COMPOSE = `services:
  molecule-web:
    build:
      context: .
      dockerfile: Dockerfile.web
    image: molecule-web:2026-12-01
    ports:
      - "127.0.0.1:8080:8080"
    volumes:
      - molecule-data:/app/data
    environment:
      MOLECULE_DATA_DIR: "/app/data"

volumes:
  molecule-data:
`;

test("compose transform emits external declarations", () => {
  const r = transformCompose(ORIGINAL_COMPOSE, {
    projectDir: "/srv/molecule", sentinelDir: "/var/lib/docker/sentinel",
  });
  assert.deepEqual(r.warnings, []);
  assertExternalDeclarations(r.text);
});

test("transform upgrades pre-existing bare declarations, warns on options", () => {
  const bare = ORIGINAL_COMPOSE.replace(
    "volumes:\n  molecule-data:\n",
    "volumes:\n  molecule-data:\n  molecule-repo:\n  molecule-updater-keys:\n");
  const r = transformCompose(bare, {
    projectDir: "/srv/molecule", sentinelDir: "/var/lib/docker/sentinel",
  });
  assert.deepEqual(r.warnings, []);
  assertExternalDeclarations(r.text);
  // No duplicate declarations after the upgrade.
  for (const name of EXTERNAL) {
    assert.equal(r.text.split(`\n  ${name}:\n`).length - 1, 1, name);
  }

  const withOptions = ORIGINAL_COMPOSE.replace(
    "volumes:\n  molecule-data:\n",
    "volumes:\n  molecule-data:\n  molecule-repo:\n    driver: local\n");
  const r2 = transformCompose(withOptions, {
    projectDir: "/srv/molecule", sentinelDir: "/var/lib/docker/sentinel",
  });
  assert.ok(r2.warnings.some((w) => w.includes("molecule-repo")
    && w.includes("external:true")), r2.warnings.join("; "));
  assert.ok(!r2.text.includes("driver: local\n    external: true"));
});
