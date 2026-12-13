# Automation — lightweight AWX (#83 T6)

Read-only v1. Two spine drivers: `ansible-local` (lightweight
AWX) and `awx-remote` (external AWX). Migration **v47**,
permissions `automation:read|write|admin` (85 → 88; only
`automation:read` is token-grantable), events
`automation.plan.created`, `automation.attempt.recorded`.

## Honest runner story

There is **no EE sandbox runner wired** in the engine (no
container-runtime invocation; the production image ships no
ansible). `ansible-local` therefore executes through a clearly
labelled **`lab-simulated`** runner: plan, scan, inventory
freeze, typed vars, EE digest and redacted artifact are real
and enforced; per-device task execution is simulated
(`changed=0`) and every record/evidence/GUI row says
`simulated:true`. The sandbox contract the real runner must
enforce is recorded on every plan (`sandboxPlan`): digest-pinned
EE, forced check mode, read-only rootfs, targets-only network,
cpu/memory/time caps. `automation.status` reports
`eeSandboxWired:false` and whether an `ansible-playbook` binary
happens to be on PATH — presence alone never enables real runs.

`awx-remote` is real: job-template **launch + poll** through
the configured AWX adapter connection (T3 SSRF policy +
vault-ref credential resolved in memory only). Launch HTTP
refusal = `failed/AWX_LAUNCH_REFUSED` (nothing launched);
transport ambiguity after the launch POST, poll errors,
unrecognized job status, or poll-budget exhaustion =
`unknown` (lease retained, human reconcile, never blind
retry). Terminal `successful` → succeeded;
`failed|error|canceled` → failed. AWX stdout is not fetched in
T6; the redacted artifact is the launch/poll summary.

## Plans (`automation.plan.*`)

A plan is immutable and hash-bound (`planHash`). Creation
requires:

- **Git-pinned playbook**: repo + full 40-hex commit + path
  (`git::read_pinned`); content hash recorded; re-read and
  re-scanned at execution (hash drift or scan failure refuses).
- **Read-only scan**: only allowlisted modules pass
  (`debug, assert, set_fact, ping, setup, gather_facts, fail,
  stat, wait_for_connection, *_facts` for ios/eos/nxos/junos/
  vyos/iosxr/fortios/panos; FQCN prefixes stripped). Denied:
  `shell/command/raw/script` and every mutating module
  (`copy/template/file/service/package/uri/*_config/*_command/
  slurp/...`), `roles:`/`include_tasks`/`import_tasks`/
  `include_role` (unscanned code), `become: true`,
  `delegate_to:`, `lookup(`/`query(` plugins, `!vault`,
  `check_mode: false`. At least one task module and a `hosts:`
  play are required. This is a static allowlist scan, not a
  proof of safety against a hostile playbook author — the EE
  sandbox (when wired) is the second layer.
- **EE digest required**: `eeDigest = sha256:<64 lowercase
  hex>` for both drivers, bound into `planHash`; optional
  `eeImage` must not carry a conflicting `@digest`.
- **Typed vars**: `varsSchema` (`{name:{type,required?,enum?}}`,
  types string/number/integer/boolean/array/object) + `vars`
  validated against it — unknown, missing-required, mistyped
  or out-of-enum vars refused; secret-looking var names
  refused (secrets are never plan vars in T6).
- **Frozen inventory**: `deviceIds` snapshot (id/name/role/
  site/status) + `inventoryHash`; retired/unknown/duplicate
  devices refused. Execution refuses any target outside the
  frozen set.
- `awx-remote` additionally requires `adapterId` (enabled
  adapter of type `awx`) + `jobTemplateId`; poll budget
  `pollAttempts` 1..=120, `pollIntervalMs` 10..=30000.
  `ansible-local` refuses adapter fields.

RPC: `automation.status`, `automation.plan.create|list|get`,
`automation.record.list` (5). REST (read-only,
`automation:read`): `GET /api/v1/automation/plans|records|status`.

## Execution (spine drivers)

Changesets use driver `ansible-local` or `awx-remote`,
`maxFailPercent` forced **0** (first failure/unknown aborts
the rest), target payload `{planId, planHash}` (+ optional
`transport`, which must match the driver; `labFault:
timeout|task-failed` is an ansible-local drill input only).
Spine approval binds the manifest (hence the plan envelope);
lease + write-ahead intent precede execution; unknown retains
the lease. Per-target execution is scoped to that one frozen
device (AWX extra-vars carry `molecule_device_id/name`,
`molecule_plan_hash`, `molecule_read_only:true` plus the typed
vars). Envelope verification at execution: plan exists,
`planHash` matches, plan driver == changeset driver, device ∈
frozen inventory, pinned playbook hash + re-scan pass.

**Redacted artifacts**: var values never appear in artifacts,
records, evidence or GUI (names only); artifact text is stored
with its SHA-256. `changed` is always 0 in v1 (read-only; AWX
changed counts are not claimed from the job summary).

GUI: `/app/config` → **Automation** tab (status honesty,
plans, records, plan-create form; `automation:write` to
create). Run plans via Changesets.

## Gaps

No real local execution until the EE sandbox runner is wired;
no AWX cancel/stdout fetch; no mutating playbooks (by design
in v1 — config change goes through T5 config-push); no secret
vars; synchronous execution inherited from the spine.

Demo fixture: `examples/playbooks/demo-readonly.yml` (hosts + ping/debug) passes read-only scan; use as pinned playbook path for DemoCorp.
