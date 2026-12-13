# Config — bulk Jinja render + drift (#83 T4)

Lightweight desired-config rendering over the SoT (T1), the
changeset spine (T2) and the Git module (#78). T4 renders and
detects drift; it never pushes to a device (config-push driver
is T5).

## Tables (migration v45)

`config_var_sets`, `config_renders`, `config_artifacts`,
`config_drift_reports`, `config_drift_items`.
Permissions `config:read/write/admin` (79 → 82; Admin all,
Operator read+write, Read-Only/Approver read; var-set delete is
admin). Only `config:read` is token-grantable.

## Variable precedence (protected)

Layers, lowest → highest: **global → country → site → role →
device**. Tags are selectors, never precedence. One var set per
`(scopeType, scopeKey)`; site/device scope keys match id or
slug/name. A key listed in a set's `protectedKeys` cannot be
overridden by any more-specific layer — the blocked override is
recorded in the artifact provenance. Reserved context keys
(`device`, `site`, `tags`) cannot be set by var sets; they are
injected from SoT (including custom-field values as
`device.custom` / `site.custom`). Secret-looking keys/values are
refused: secrets resolve at execution time, never in artifacts.

## Render

`config.render.create {name, repo, commit, path, selector}`.
The template is read from the Git module at a **pinned full
40-hex commit** only (branch names refused). The selector is
**AND** across every provided criterion
(`siteIds`/`countries`/`roles`/`tagsAll`/`deviceIds`/`statuses`,
default status `active`); at least one criterion is required.
The resolved device ids, SoT snapshot hash and var-sets hash are
**frozen** on the render row.

Rendering is strict + sandboxed (minijinja): Strict undefined,
no loader (include/extends/import fail), default globals
removed, fuel + recursion caps, 256 KiB template / 1 MiB output
caps. Any device failing strict render fails the whole batch —
no partial artifact set is stored. Each artifact stores the
resolved vars, vars hash, per-key provenance, content and
artifact hash.

## Drift

`config.drift.create {renderId, observed: {deviceId: text}}`
compares each artifact against caller-supplied observed running
config (normalized line diff; `-` missing on device, `+` extra
on device). Observed text is hashed and diffed, **never
persisted**; secret-looking diff lines are redacted. A device
with no observed input is `unknown`, never clean. Overall:
`drifted` > `unknown` > `clean`.

## Proposal

`config.propose {driftId, title?}` creates a governed spine
changeset (draft, noop driver until the T5 config-push driver)
targeting the drifted/unknown devices with the frozen artifact
hashes. One proposal per drift report. Approval/execution stay
on the spine; T4 itself pushes nothing.

## RPC / REST / GUI

RPC: `config.varSet.list/create/update/delete`,
`config.render.create/list/get`, `config.drift.create/list/get`,
`config.propose` (11 methods).
REST: `GET /api/v1/config/renders[/{id}]` under `config:read`.
GUI: `/app/config` (Var Sets / Renders / Drift tabs).

Drift propose templateRef format `repo @ commit : path` (spaced, #90 — unspaced tripped secret scan).
