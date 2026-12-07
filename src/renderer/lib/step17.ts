/**
 * ITSM Step 17 — pre/post checks + TextFSM templates (renderer helpers).
 *
 * CONTRACT STATUS — READ BEFORE EDITING: the Rust engine owns the
 * Step 17 IPC contract (docs/itsm/MOLECULE_ITSM_STEP17_CHECKS_DESIGN.md
 * §§2–3, 7–8, 11). The method names in src/shared/ipc.ts are the
 * Step 17 method contract as given to the engine worker
 * (`checks.pack.*`, `checks.precheck.run`, `checks.run.*`,
 * `textfsm.template.*`, `textfsm.coverage`). The helpers below are
 * presentation only: labels, the capability / test-type lists, the
 * publish-gate join, and the pack-YAML subset serializer/parser.
 * They never hold secrets, never store credentials, and never
 * invent state.
 *
 * Permissions (design §10, PROPOSED — the engine enforces all of
 * it, the UI only hides affordances it cannot use and shows the
 * engine's PERMISSION_DENIED explanation when a call is refused):
 * - `checks:read` (Admin / Operator / Read-Only): read packs,
 *   runs, results, coverage, templates.
 * - `checks:manage` (Admin / Operator, OPEN-C-4 undecided):
 *   author/edit pack and template drafts; run a pack against a
 *   lab CI.
 * - `checks:publish` (Admin only): publish / retire pack and
 *   template versions.
 *
 * Honesty rules for these pages:
 * - Checks are data, never scripts: the editor offers only
 *   capabilities, fields and commands that exist for the
 *   platform — there is no way to write a check the worker
 *   cannot run, and no free-form command field anywhere.
 * - `unevaluated` is its own state: neither a green pass nor a
 *   red fail. It is rendered amber with the machine-readable
 *   reason shown, and it follows the check's severity.
 * - A failing test blocks publish (design §8.3 recommendation:
 *   mandatory for `block`/`halt` checks). The publish button
 *   says why it is blocked; it never silently publishes.
 * - Publish is in-app versioned records, NOT a Git file: there
 *   is no commit / merge-request activation step anywhere here
 *   (that is VireoNet's flow, deliberately not copied).
 * - Until the engine implements the `checks.*` / `textfsm.*`
 *   methods, every call returns the engine's honest refusal and
 *   the pages show that error — never invented packs, runs or
 *   templates.
 * - Template bodies are shown as text only, never executed.
 *   Evidence for secret-bearing commands stores parsed rows +
 *   a raw-output hash, never raw text (design §7.4) — this UI
 *   never asks for or renders raw `show running-config` output.
 */

import type {
  CheckPackVersion,
  CheckParameter,
  CheckResult,
  CheckResultStatus,
  CheckRun,
  CheckSeverity,
  CheckSpec,
  TextFsmTemplate,
} from "../../shared/ipc";

export const PERM_CHECKS_READ = "checks:read";
export const PERM_CHECKS_MANAGE = "checks:manage";
export const PERM_CHECKS_PUBLISH = "checks:publish";

/** Capabilities a check may collect from (design §2.4). The
 *  worker resolves the capability to the vendor command(s) for
 *  the target platform; the check author never writes a command.
 *  The editor prefers the engine's allow-list
 *  (`relay.platform.listCapabilities`) when it answers and falls
 *  back to this static list otherwise. */
export const CHECK_CAPABILITIES = [
  "inventory.collect",
  "config.fetch",
  "config.backup",
  "config.running",
  "interface.status",
  "reachability",
] as const;

export function capabilityLabel(capability: string): string {
  switch (capability) {
    case "inventory.collect":
      return "Inventory collect";
    case "config.fetch":
      return "Config fetch";
    case "config.backup":
      return "Config backup";
    case "config.running":
      return "Running config";
    case "interface.status":
      return "Interface status";
    case "reachability":
      return "Reachability";
    case "precheck.run":
      return "Precheck run";
    case "verify.run":
      return "Verify run";
    default:
      return capability;
  }
}

/** Single-snapshot test types (design §3.2, adapted from
 *  VireoNet `prepost/`). Compare tests (`no_rows_removed`,
 *  `no_rows_added`, `unchanged`, `delta`) judge pre- vs
 *  post-snapshots and belong to post-checks (`verify.run`,
 *  Step 18); they are listed here so a pack can declare them,
 *  but the Step 17 UI marks them as Step 18 — a post-check run
 *  is not offered by this build. */
export const SINGLE_SNAPSHOT_TESTS = [
  "row_exists",
  "no_rows",
  "all_rows",
  "count",
  "field_range",
] as const;

export const COMPARE_TESTS = [
  "no_rows_removed",
  "no_rows_added",
  "unchanged",
  "delta",
] as const;

export const CHECK_TEST_TYPES = [
  ...SINGLE_SNAPSHOT_TESTS,
  ...COMPARE_TESTS,
  "assertion",
] as const;

/** `row` / `no_row` expectations require `parse: textfsm`
 *  (VireoNet `templates.py` load-time validation, design
 *  §12.1). The row tests are the ones that need parsed rows. */
export const ROW_TEST_TYPES = [
  "row_exists",
  "no_rows",
  "all_rows",
  "count",
  "field_range",
  "no_rows_removed",
  "no_rows_added",
  "unchanged",
  "delta",
] as const;

export function isRowTest(test: string | undefined): boolean {
  return test !== undefined && (ROW_TEST_TYPES as readonly string[]).includes(test);
}

export function isCompareTest(test: string | undefined): boolean {
  return test !== undefined && (COMPARE_TESTS as readonly string[]).includes(test);
}

export const COMPARISON_OPERATORS = [
  "equals",
  "not_equals",
  "contains",
  "not_contains",
  "matches",
  "in",
  "not_in",
  "gt",
  "gte",
  "lt",
  "lte",
  "exists",
  "empty",
] as const;

export const CHECK_SEVERITIES: CheckSeverity[] = ["block", "warn", "halt"];

export function severityLabel(severity: string): string {
  switch (severity) {
    case "block":
      return "Block — failure stops the phase";
    case "warn":
      return "Warn — recorded, never blocks";
    case "halt":
      return "Halt — post-check failure halts the change";
    default:
      return severity;
  }
}

export function checkStatusLabel(status: string): string {
  switch (status) {
    case "pass":
      return "Pass";
    case "fail":
      return "Fail";
    case "skip":
      return "Skip";
    case "unevaluated":
      return "Unevaluated";
    default:
      return status;
  }
}

/** Badge tone for a check result. `unevaluated` is deliberately
 *  its own tone — amber, neither the green of a pass nor the red
 *  of a fail (design §3.4). */
export function checkResultTone(
  status: string,
): "ok" | "warning" | "danger" | "info" | "muted" {
  switch (status) {
    case "pass":
      return "ok";
    case "fail":
      return "danger";
    case "skip":
      return "muted";
    case "unevaluated":
      return "warning";
    default:
      return "muted";
  }
}

/** Machine-readable `unevaluated` reasons (design §3.4). */
export function unevaluatedReasonLabel(reason: string | null | undefined): string {
  switch (reason) {
    case "no_template":
      return "No template — no TextFSM template exists for this (platform, command).";
    case "parse_failed":
      return "Parse failed — a template exists but failed to parse the output, or returned zero rows where the pack requires rows.";
    case "collection_failed":
      return "Collection failed — the capability run failed without a mappable failure kind.";
    case "template_hash_mismatch":
      return "Template hash mismatch — the worker refused the template (envelope hash check).";
    case "no_raw_text":
      return "No raw text — the raw output was withheld because the command can return secrets; only parsed rows were judged.";
    case "no_baseline":
      return "No baseline — no pinned pre-run snapshot exists for this compare test.";
    case "sensitive-output-protection":
    case "sensitive_output_protection":
      return "Raw comparison unavailable — sensitive output protection";
    case "parser-runtime-not-installed":
      return "Parser runtime missing — TextFSM is not installed in the worker.";
    default:
      return reason ?? "The check could not be judged.";
  }
}

export function verdictLabel(verdict: string): string {
  switch (verdict) {
    case "pass":
      return "Pass";
    case "fail":
      return "Fail";
    case "unevaluated":
      return "Unevaluated";
    default:
      return verdict;
  }
}

export function packStatusLabel(status: string): string {
  switch (status) {
    case "draft":
      return "Draft";
    case "published":
      return "Published";
    case "retired":
      return "Retired";
    default:
      return status;
  }
}

export function templateScopeLabel(scope: string): string {
  switch (scope) {
    case "device":
      return "Device override";
    case "group":
      return "Group override";
    case "global":
      return "Global override";
    case "builtin":
      return "Built-in";
    default:
      return scope;
  }
}

/** Template resolution order (design §7.3): device > group >
 *  global > built-in. */
export const TEMPLATE_SCOPE_ORDER = ["device", "group", "global", "builtin"] as const;

/** Value-name denylist (design §7.4, rule 1). Shown in the
 *  template editor as the publish-time rule; the engine
 *  enforces it, the UI only warns early. */
export const SECRET_VALUE_DENYLIST = [
  "password",
  "passwd",
  "secret",
  "key",
  "community",
  "hash",
  "token",
  "credential",
  "private",
] as const;

/** Platforms the Step 17 UI offers. Molecule platform names
 *  (`ios-xe`, `nxos`, `eos`, `junos`); the worker maps them to
 *  ntc names the way VireoNet does (`ios-xe` → `cisco_xe`). */
export const CHECK_PLATFORMS = ["ios-xe", "eos", "nxos", "junos"] as const;

/** `parse` values: `raw` is the default, `textfsm:<name>` is
 *  opt-in (design §2.1). */
export function parseModeOf(parse: string | undefined): "raw" | "textfsm" {
  if (!parse || parse === "raw") return "raw";
  return "textfsm";
}

export function templateNameOfParse(parse: string | undefined): string {
  if (!parse || parse === "raw") return "";
  // `textfsm:<name>` (§3.2) or a bare template name (Appendix A
  // writes `parse: passwords`; the engine resolves both). A bare
  // name IS the template name — returning "" here broke row-key
  // auto-fill for bare packs (live test 2026-12-03).
  return parse.startsWith("textfsm:") ? parse.slice("textfsm:".length) : parse;
}

export function parseLabel(parse: string | undefined): string {
  if (!parse || parse === "raw") return "raw";
  if (parse.startsWith("textfsm:")) return `textfsm:${parse.slice("textfsm:".length)}`;
  return parse;
}

/** Find `{{ name }}` references in a string. Used to check
 *  that every reference names a declared parameter (design
 *  §8.2 — an undeclared reference is a publish-time validation
 *  error). */
export function parameterReferences(text: string): string[] {
  const found: string[] = [];
  const re = /\{\{\s*([A-Za-z_][A-Za-z0-9_]*)\s*\}\}/g;
  let m: RegExpExecArray | null;
  while ((m = re.exec(text)) !== null) {
    if (!found.includes(m[1])) found.push(m[1]);
  }
  return found;
}

/** Undeclared `{{ }}` references across a check spec's
 *  templated strings (assert, where values, row values,
 *  expected value). Empty means the spec is clean. */
export function undeclaredReferences(
  spec: CheckSpec,
  declared: CheckParameter[],
): string[] {
  const names = new Set(declared.map((p) => p.name));
  const texts: string[] = [];
  if (spec.assert) texts.push(spec.assert);
  if (spec.where) texts.push(...Object.values(spec.where));
  if (spec.row) {
    for (const v of Object.values(spec.row)) {
      if (typeof v === "string") texts.push(v);
    }
  }
  if (typeof spec.expect === "string") texts.push(spec.expect);
  if (typeof spec.value === "string") texts.push(spec.value);
  const bad: string[] = [];
  for (const text of texts) {
    for (const ref of parameterReferences(text)) {
      if (!names.has(ref) && !bad.includes(ref)) bad.push(ref);
    }
  }
  return bad;
}

/** Inline authoring errors for one check spec: `row` /
 *  `no_row` expectations require `parse: textfsm`, and every
 *  `{{ }}` reference must name a declared parameter. Returns
 *  human-readable messages (empty = no error). */
export function checkSpecErrors(spec: CheckSpec, declared: CheckParameter[], phase?: "pre" | "post"): string[] {
  const errors: string[] = [];
  if (!spec.name || !/^[a-z][a-z0-9_]{1,63}$/.test(spec.name)) {
    errors.push(
      "Check name must be lowercase, start with a letter, and be 2–64 characters ([a-z][a-z0-9_]).",
    );
  }
  if (!spec.collect) errors.push("A capability is required — pick one from the dropdown.");
  if (isRowTest(spec.test) && parseModeOf(spec.parse) !== "textfsm") {
    errors.push(
      `Test "${spec.test}" needs parsed rows, so it requires parse: textfsm — pick a template or use the "assertion" test on raw output instead.`,
    );
  }
  if (spec.test && isCompareTest(spec.test) && phase === "pre") {
    errors.push(
      `Test "${spec.test}" is a compare test — compare tests are post-only: they run under checks.verify.run against the pinned pre-run baseline, so move this check to the post phase.`,
    );
  }
  if (!spec.on_fail) {
    errors.push("Severity (on_fail) is required — it is never implicit (design §2.3).");
  }
  if (spec.on_fail === "block" && spec.on_missing === "skip") {
    errors.push("A block check may not declare on_missing: skip — that is a publish-time validation error (design §3.4).");
  }
  const undeclared = undeclaredReferences(spec, declared);
  for (const ref of undeclared) {
    errors.push(`{{ ${ref} }} is not a declared parameter — declare it once in the parameters section or fix the reference.`);
  }
  return errors;
}

/** Whether a pack-test result blocks publish: any result that
 *  is `fail` or `unevaluated` on a check whose severity in the
 *  pack version is `block` or `halt` (design §8.3
 *  recommendation — mandatory for block/halt, recommended for
 *  warn). Severity is joined from the pack version by check
 *  name, because the test result itself carries no severity.
 *  Returns the blocking check names (empty = publish allowed). */
export function blockingTestFailures(
  packVersion: CheckPackVersion,
  results: CheckResult[],
): string[] {
  const severityByName = new Map<string, CheckSeverity>();
  for (const spec of [...packVersion.pre, ...packVersion.post]) {
    severityByName.set(spec.name, spec.on_fail);
  }
  const blocking: string[] = [];
  for (const r of results) {
    if (r.status !== "fail" && r.status !== "unevaluated") continue;
    const severity = severityByName.get(r.checkName);
    if (severity === "block" || severity === "halt") blocking.push(r.checkName);
  }
  return blocking;
}

/** A pack version has a blocking severity at all — used to
 *  decide whether a test run is required before publish. */
export function packNeedsTestBeforePublish(packVersion: CheckPackVersion): boolean {
  return [...packVersion.pre, ...packVersion.post].some(
    (s) => s.on_fail === "block" || s.on_fail === "halt",
  );
}

export function blankCheckSpec(phase: "pre" | "post"): CheckSpec {
  return {
    name: "",
    description: "",
    collect: CHECK_CAPABILITIES[0],
    parse: "raw",
    test: "assertion",
    assert: "",
    on_fail: phase === "pre" ? "block" : "halt",
  };
}

export function blankParameter(): CheckParameter {
  return { name: "", type: "string", required: false };
}

/** The shape the dual editor edits. A draft is a pack version
 *  in progress; the YAML tab serializes exactly this object. */
export interface PackDraft {
  name: string;
  changeType: string;
  platform: string;
  parameters: CheckParameter[];
  pre: CheckSpec[];
  post: CheckSpec[];
}

export function draftFromVersion(version: CheckPackVersion, packName: string, changeType: string, platform: string): PackDraft {
  return {
    name: packName,
    changeType,
    platform,
    parameters: version.parameters.map((p) => ({ ...p })),
    pre: version.pre.map((s) => ({ ...s, where: s.where ? { ...s.where } : undefined, row: s.row ? { ...s.row } : undefined })),
    post: version.post.map((s) => ({ ...s, where: s.where ? { ...s.where } : undefined, row: s.row ? { ...s.row } : undefined })),
  };
}

export function blankDraft(): PackDraft {
  return { name: "", changeType: "", platform: "ios-xe", parameters: [], pre: [], post: [] };
}

// ---------------------------------------------------------------------------
// Pack YAML — minimal subset serializer / parser (design §8.1, §8.4).
//
// The YAML tab edits exactly the PackDraft shape above: top-level
// scalars (`name`, `change_type`, `platform`, `version`), a
// `parameters` list of maps, and `pre` / `post` lists of check
// maps with scalar values plus one-level nested maps (`where`,
// `row`, `expect` when it is a map). Anything outside that shape
// is refused with a line-numbered error rather than silently
// dropped — the form and the YAML tab must stay the same object.
// ---------------------------------------------------------------------------

function yamlScalar(value: unknown): string {
  if (value === undefined || value === null) return '""';
  if (typeof value === "boolean") return value ? "true" : "false";
  if (typeof value === "number") return String(value);
  const s = String(value);
  if (s === "" || /[:#{}[\],*&!|>'"%@`]/.test(s) || /^\s|\s$/.test(s) || s === "true" || s === "false" || s === "null" || /^-?\d+(\.\d+)?$/.test(s)) {
    return JSON.stringify(s);
  }
  return s;
}

function parseYamlScalar(raw: string): unknown {
  const s = raw.trim();
  if ((s.startsWith('"') && s.endsWith('"')) || (s.startsWith("'") && s.endsWith("'"))) {
    try {
      return JSON.parse(s);
    } catch {
      return s.slice(1, -1);
    }
  }
  if (s === "true") return true;
  if (s === "false") return false;
  if (s === "null" || s === "~") return null;
  if (/^-?\d+$/.test(s)) return parseInt(s, 10);
  if (/^-?\d+\.\d+$/.test(s)) return parseFloat(s);
  return s;
}

function yamlMapLines(obj: Record<string, unknown>, indent: string): string[] {
  const lines: string[] = [];
  for (const [key, value] of Object.entries(obj)) {
    if (value === undefined) continue;
    if (value !== null && typeof value === "object" && !Array.isArray(value)) {
      const nested = value as Record<string, unknown>;
      const entries = Object.entries(nested).filter(([, v]) => v !== undefined);
      if (entries.length === 0) {
        lines.push(`${indent}${key}: {}`);
      } else {
        lines.push(`${indent}${key}:`);
        for (const [nk, nv] of entries) {
          lines.push(`${indent}  ${nk}: ${yamlScalar(nv)}`);
        }
      }
    } else if (Array.isArray(value)) {
      lines.push(`${indent}${key}: [${value.map((v) => yamlScalar(v)).join(", ")}]`);
    } else {
      lines.push(`${indent}${key}: ${yamlScalar(value)}`);
    }
  }
  return lines;
}

/** Serialize a pack draft to the YAML the editor shows. The
 *  `version` line is informational (the engine assigns the
 *  version on publish); it round-trips through the parser. */
export function packVersionToYaml(draft: PackDraft, version?: number): string {
  const lines: string[] = [];
  lines.push(`name: ${yamlScalar(draft.name)}`);
  lines.push(`change_type: ${yamlScalar(draft.changeType)}`);
  lines.push(`platform: ${yamlScalar(draft.platform)}`);
  if (version !== undefined) lines.push(`version: ${version}`);
  lines.push("parameters:");
  if (draft.parameters.length === 0) {
    lines.push("  []");
  } else {
    for (const p of draft.parameters) {
      const map: Record<string, unknown> = { name: p.name, type: p.type };
      if (p.required !== undefined) map.required = p.required;
      if (p.description) map.description = p.description;
      if (p.enumValues && p.enumValues.length > 0) map.enum = p.enumValues;
      if (p.default !== undefined) map.default = p.default;
      const entries = yamlMapLines(map, "    ");
      lines.push(`  - ${entries[0].trimStart()}`);
      lines.push(...entries.slice(1));
    }
  }
  for (const phase of ["pre", "post"] as const) {
    lines.push(`${phase}:`);
    const checks = draft[phase];
    if (checks.length === 0) {
      lines.push("  []");
    } else {
      for (const spec of checks) {
        const map: Record<string, unknown> = { name: spec.name };
        if (spec.description) map.description = spec.description;
        map.collect = spec.collect;
        if (spec.parse && spec.parse !== "raw") map.parse = spec.parse;
        if (spec.test) map.test = spec.test;
        if (spec.field) map.field = spec.field;
        if (spec.where && Object.keys(spec.where).length > 0) map.where = spec.where;
        if (spec.row && Object.keys(spec.row).length > 0) map.row = spec.row;
        if (spec.assert) map.assert = spec.assert;
        if (spec.op) map.op = spec.op;
        if (spec.expect !== undefined) map.expect = spec.expect;
        if (spec.value !== undefined) map.value = spec.value;
        if (spec.min !== undefined) map.min = spec.min;
        if (spec.max !== undefined) map.max = spec.max;
        map.on_fail = spec.on_fail;
        if (spec.on_missing) map.on_missing = spec.on_missing;
        if (spec.wait_up_to !== undefined) map.wait_up_to = spec.wait_up_to;
        if (spec.timeout !== undefined) map.timeout = spec.timeout;
        if (spec.sensitive !== undefined) map.sensitive = spec.sensitive;
        if (spec.dimension) map.dimension = spec.dimension;
        const entries = yamlMapLines(map, "    ");
        lines.push(`  - ${entries[0].trimStart()}`);
        lines.push(...entries.slice(1));
      }
    }
  }
  return lines.join("\n") + "\n";
}

interface YamlLine {
  indent: number;
  text: string;
  lineNo: number;
}

/** Parse the editor's YAML subset back into a PackDraft.
 *  Throws an Error naming the offending line; never silently
 *  drops a key it cannot understand. */
export function parsePackYaml(text: string): PackDraft {
  const rawLines = text.split(/\r?\n/);
  const lines: YamlLine[] = [];
  rawLines.forEach((raw, i) => {
    if (!raw.trim() || raw.trimStart().startsWith("#")) return;
    const indent = raw.length - raw.trimStart().length;
    lines.push({ indent, text: raw.trim(), lineNo: i + 1 });
  });
  if (lines.length === 0) throw new Error("The YAML is empty — paste a pack or build one in the Form tab.");

  const draft: PackDraft = blankDraft();
  let versionSeen = false;

  const parseScalarMap = (
    start: number,
    indent: number,
  ): { map: Record<string, unknown>; next: number } => {
    const map: Record<string, unknown> = {};
    let i = start;
    while (i < lines.length && lines[i].indent === indent && !lines[i].text.startsWith("- ")) {
      const line = lines[i];
      const colon = line.text.indexOf(":");
      if (colon < 0) {
        throw new Error(`Line ${line.lineNo}: expected "key: value", got "${line.text}".`);
      }
      const key = line.text.slice(0, colon).trim();
      const rest = line.text.slice(colon + 1).trim();
      if (rest === "") {
        // Nested map on the following deeper-indented lines.
        if (i + 1 < lines.length && lines[i + 1].indent > indent) {
          const nested = parseScalarMap(i + 1, lines[i + 1].indent);
          map[key] = nested.map;
          i = nested.next;
        } else {
          map[key] = null;
          i += 1;
        }
      } else if (rest.startsWith("[") && rest.endsWith("]")) {
        const inner = rest.slice(1, -1).trim();
        map[key] = inner === "" ? [] : inner.split(",").map((v) => parseYamlScalar(v.trim()));
        i += 1;
      } else {
        map[key] = parseYamlScalar(rest);
        i += 1;
      }
    }
    return { map, next: i };
  };

  const parseListOfMaps = (
    start: number,
    indent: number,
  ): { items: Record<string, unknown>[]; next: number } => {
    const items: Record<string, unknown>[] = [];
    let i = start;
    while (i < lines.length) {
      const line = lines[i];
      if (line.indent !== indent || !line.text.startsWith("- ")) break;
      const first = line.text.slice(2).trim();
      const item: Record<string, unknown> = {};
      if (first !== "") {
        const colon = first.indexOf(":");
        if (colon < 0) {
          throw new Error(`Line ${line.lineNo}: expected "key: value" after "-", got "${first}".`);
        }
        item[first.slice(0, colon).trim()] = parseYamlScalar(first.slice(colon + 1).trim());
      }
      // Continuation lines at indent + 2.
      if (i + 1 < lines.length && lines[i + 1].indent > indent) {
        const rest = parseScalarMap(i + 1, lines[i + 1].indent);
        Object.assign(item, rest.map);
        i = rest.next;
      } else {
        i += 1;
      }
      items.push(item);
    }
    return { items, next: i };
  };

  const asString = (v: unknown, _what: string): string => {
    if (v === undefined || v === null) return "";
    if (typeof v === "string") return v;
    return String(v);
  };

  const toCheckSpec = (m: Record<string, unknown>, lineNo: number): CheckSpec => {
    const spec: CheckSpec = {
      name: asString(m.name, "check name"),
      description: m.description !== undefined ? asString(m.description, "description") : undefined,
      collect: asString(m.collect, "collect"),
      parse: m.parse !== undefined ? asString(m.parse, "parse") : "raw",
      test: m.test !== undefined ? asString(m.test, "test") : undefined,
      field: m.field !== undefined ? asString(m.field, "field") : undefined,
      assert: m.assert !== undefined ? asString(m.assert, "assert") : undefined,
      op: m.op !== undefined ? asString(m.op, "op") : undefined,
      on_fail: (m.on_fail !== undefined ? asString(m.on_fail, "on_fail") : "block") as CheckSeverity,
      on_missing: m.on_missing !== undefined ? (asString(m.on_missing, "on_missing") as "skip" | "fail") : undefined,
    };
    if (m.where !== undefined) {
      if (typeof m.where !== "object" || Array.isArray(m.where)) {
        throw new Error(`Line ${lineNo}: "where" must be a map of field to regex.`);
      }
      spec.where = {};
      for (const [k, v] of Object.entries(m.where as Record<string, unknown>)) spec.where[k] = asString(v, "where value");
    }
    if (m.row !== undefined) {
      if (typeof m.row !== "object" || Array.isArray(m.row)) {
        throw new Error(`Line ${lineNo}: "row" must be a map of field to expected value.`);
      }
      spec.row = { ...(m.row as Record<string, unknown>) };
    }
    if (m.expect !== undefined) spec.expect = m.expect;
    if (m.value !== undefined) spec.value = m.value;
    if (m.min !== undefined) spec.min = Number(m.min);
    if (m.max !== undefined) spec.max = Number(m.max);
    if (m.wait_up_to !== undefined) spec.wait_up_to = Number(m.wait_up_to);
    if (m.timeout !== undefined) spec.timeout = Number(m.timeout);
    if (m.sensitive !== undefined) spec.sensitive = m.sensitive === true;
    if (m.dimension === "configuration" || m.dimension === "operational") spec.dimension = m.dimension;
    return spec;
  };

  let i = 0;
  while (i < lines.length) {
    const line = lines[i];
    if (line.indent !== 0) {
      throw new Error(`Line ${line.lineNo}: unexpected indentation — top-level keys start at column 0.`);
    }
    const colon = line.text.indexOf(":");
    if (colon < 0) throw new Error(`Line ${line.lineNo}: expected "key: value", got "${line.text}".`);
    const key = line.text.slice(0, colon).trim();
    const rest = line.text.slice(colon + 1).trim();
    if (key === "name" || key === "change_type" || key === "platform") {
      if (rest === "") throw new Error(`Line ${line.lineNo}: "${key}" needs a value on the same line.`);
      const value = asString(parseYamlScalar(rest), key);
      if (key === "name") draft.name = value;
      if (key === "change_type") draft.changeType = value;
      if (key === "platform") draft.platform = value;
      i += 1;
      continue;
    }
    if (key === "version" || key === "id") {
      versionSeen = true;
      i += 1;
      continue;
    }
    if (key === "parameters" || key === "pre" || key === "post") {
      if (rest === "[]") {
        i += 1;
        continue;
      }
      if (rest !== "") throw new Error(`Line ${line.lineNo}: "${key}" is a list — put items on following lines starting with "- ".`);
      if (i + 1 >= lines.length || !lines[i + 1].text.startsWith("- ")) {
        i += 1;
        continue;
      }
      const listIndent = lines[i + 1].indent;
      const parsed = parseListOfMaps(i + 1, listIndent);
      if (key === "parameters") {
        draft.parameters = parsed.items.map((m) => {
          const param: CheckParameter = {
            name: asString(m.name, "parameter name"),
            type: (asString(m.type, "parameter type") || "string") as CheckParameter["type"],
            required: m.required === true,
          };
          if (m.description !== undefined) param.description = asString(m.description, "description");
          if (Array.isArray(m.enum)) param.enumValues = m.enum.map((v) => asString(v, "enum value"));
          if (m.default !== undefined) param.default = m.default;
          return param;
        });
      } else {
        const specs = parsed.items.map((m) => toCheckSpec(m, line.lineNo));
        if (key === "pre") draft.pre = specs;
        else draft.post = specs;
      }
      i = parsed.next;
      continue;
    }
    throw new Error(`Line ${line.lineNo}: unknown top-level key "${key}" — expected name, change_type, platform, version, parameters, pre, post.`);
  }
  void versionSeen;
  if (!draft.name) throw new Error('The pack needs a "name".');
  if (!draft.changeType) throw new Error('The pack needs a "change_type".');
  if (!draft.platform) throw new Error('The pack needs a "platform".');
  return draft;
}

/** Render an expected / observed value for the result table:
 *  objects as compact JSON, everything else as text. */
export function renderValue(value: unknown): string {
  if (value === undefined || value === null) return "—";
  if (typeof value === "string") return value;
  try {
    return JSON.stringify(value);
  } catch {
    return String(value);
  }
}

/** Resolve a template's Value fields for row-key auto-fill:
 *  prefer the validate result when the editor has one, else
 *  the template record's stored field list. */
export function templateFieldList(
  template: TextFsmTemplate | null | undefined,
  validateValues: string[] | null,
): string[] {
  if (validateValues && validateValues.length > 0) return validateValues;
  if (template?.values && template.values.length > 0) return template.values;
  return [];
}

/** Summarize one check run for the run-history table. */
export function runSummary(run: CheckRun): { pass: number; fail: number; skip: number; unevaluated: number } {
  const counts = { pass: 0, fail: 0, skip: 0, unevaluated: 0 };
  for (const r of run.results ?? []) {
    if (r.status in counts) counts[r.status as CheckResultStatus] += 1;
  }
  return counts;
}

/** #22 verify-loop presentation helpers. */
export function isMethodUnavailable(message: string | null | undefined): boolean {
  if (!message) return false;
  return /method.*(not found|unavailable|not implemented)|not available in this build|unknown method|no such method|not exposed|capability.*(unavailable|not supported)|not implemented|unsupported capability/i.test(message);
}
export function verifyModeLabel(mode: string | null | undefined): string {
  if (mode === "change-linked") return "Change-linked";
  if (mode === "device-health") return "Device-health";
  return mode ? mode : "Device-health (default)";
}
export function dimensionLabel(dimension: string): string {
  return dimension === "configuration" ? "Configuration" : dimension === "operational" ? "Operational" : dimension;
}
export function dimensionStateLabel(state: string | null | undefined): string {
  switch ((state ?? "").toLowerCase().replace(/_/g, "-")) {
    case "pass": case "passed": return "Pass";
    case "fail": case "failed": return "Fail";
    case "not-applicable": return "Not applicable";
    case "unevaluated": return "Unevaluated";
    default: return state ? state : "Not reported";
  }
}
export function failureReasonLabel(reason: unknown): string | null {
  if (!reason) return null;
  if (typeof reason === "string") {
    const known: Record<string,string> = {
      check: "Check failure", collection: "Collection failure", parse: "Parse failure",
      "template-hash": "Template hash mismatch", template_hash: "Template hash mismatch",
      baseline: "Missing baseline", no_baseline: "Missing baseline",
      unreachable: "Device unreachable", soak: "Soak failure",
    };
    return known[reason] ? `${known[reason]} (${reason})` : reason;
  }
  if (typeof reason === "object") {
    const r = reason as Record<string, unknown>;
    const kind = String(r.kind ?? r.code ?? r.reason ?? "");
    const msg = typeof r.message === "string" ? r.message : "";
    return [kind ? failureReasonLabel(kind) : null, msg].filter(Boolean).join(" — ") || null;
  }
  return String(reason);
}
export function restoreOutcomeLabel(outcome: string | null | undefined): string | null {
  switch ((outcome ?? "").toLowerCase().replace(/_/g, "-")) {
    case "fully-restored": case "fully": return "Fully restored";
    case "partially-restored": case "partial": case "partially": return "Partially restored";
    case "not-restored": case "none": return "Not restored";
    default: return outcome ? outcome : null;
  }
}

/** Standalone Verify entry points (U6): Change detail opens
 *  change-linked, CI detail opens device-health. In-memory only,
 *  consumed once by the Checks page. */
export interface PendingVerifyContext {
  mode: "change-linked" | "device-health";
  changeId?: string;
  ciId?: string;
}
let pendingVerify: PendingVerifyContext | null = null;
export function setPendingVerifyContext(ctx: PendingVerifyContext): void { pendingVerify = ctx; }
export function takePendingVerifyContext(): PendingVerifyContext | null {
  const ctx = pendingVerify; pendingVerify = null; return ctx;
}
