import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";

const read = (p) => readFileSync(new URL(`../${p}`, import.meta.url), "utf8");
const shell = read("src/renderer/pages/Shell.tsx");
const login = read("src/renderer/pages/Login.tsx");
const feedback = read("src/renderer/components/feedback.tsx");
const css = read("src/renderer/styles/components.css");
const doc = read("docs/ui-design-contract.md");

test("nav IA regrouped with Studio separate", () => {
  const titles = [...shell.matchAll(/title: "([^"]+)"/g)].map((m) => m[1]);
  assert.deepEqual(titles, [
    "Operations",
    "Automation Studio",
    "ITSM",
    "Intelligence",
    "Administration",
  ]);
  assert.match(shell, /nav-section-studio/);
});

test("page patterns applied by shell across routes", () => {
  for (const p of ["dashboard", "table-drawer", "split", "config", "studio"]) {
    assert.match(shell, new RegExp(`"${p}"`));
    assert.match(css, new RegExp(`\\.page-pattern-${p}\\b`));
    assert.match(doc, new RegExp(p));
  }
  assert.match(shell, /page-pattern-\$\{patternForRoute\(route\)\}/);
});

test("login two-panel and states taxonomy", () => {
  assert.match(login, /login-two-panel/);
  assert.match(login, /login-panel-brand/);
  assert.match(login, /login-panel-form/);
  for (const s of ["loading", "empty", "error"]) {
    assert.match(feedback, new RegExp(`data-state="${s}"`));
  }
  for (const s of ["unknown", "stale", "disabled", "unavailable", "warning"]) {
    assert.match(css, new RegExp(`data-state="${s}"`));
    assert.match(doc, new RegExp(s));
  }
});
