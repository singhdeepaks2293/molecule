# Scripts schema & contract (issue #31, migration v34)

Display name is **Scripts**; internal RPC methods, permissions, and
workflow action keep their original `qapp.*` / `qapp:` identifiers.

Scripts are versioned, pure-Python analysis actions: frozen JSON in,
typed JSON out, **propose-only**. There is no Script write path — no
RPC callback, no DB handle, no network, no filesystem state, no
credentials, no apply.

## Tables (v34)

- `qapp_definitions(id, slug UNIQUE, name, description, owner,
  lifecycle draft|published|deprecated, current_version,
  created_at, updated_at)`
- `qapp_definition_versions(definition_id, version, source_text,
  source_sha256, input_schema_json, output_schema_json,
  inventory_reads_json, output_kind analysis|proposedChangeSet,
  timeout_seconds, author, published_at NULL, change_note,
  created_at, PK(definition_id, version))` — a row with
  `published_at` set is immutable; editing mints a new draft.
- `qapp_runs(id, definition_id, version, source_sha256,
  input_sha256, inventory_snapshot_sha256, output_json, status
  completed|failed, error_code, error_message, actor, origin
  rpc|workflow, workflow_instance_id, workflow_step_key,
  started_at, finished_at, duration_ms)` — every run, including
  refused/failed ones, is recorded with audit + event.

## Permissions

`qapp:read` (list/get/runs/schema), `qapp:author`
(create/update/publish own), `qapp:run`, `qapp:admin`
(deprecate, edit/publish/test-run others'). Operator: read+run.
Read-Only: read. Author/admin: Admin by default.

## RPC

`qapp.definition.list|get|create|update|publish|deprecate`,
`qapp.run`, `qapp.run.list|get`, `qapp.schema.describe`.
Execution failures return the failed run record (named
`errorCode`), not an RPC error.

## Definition contract

```jsonc
{
  "slug": "leaf-report",              // ^[a-z][a-z0-9_-]{0,63}$
  "name": "Leaf report",
  "source": "def run(ctx, input):\n    return {...}\n",  // ≤256 KiB, stdlib only
  "inputSchema":  { "type": "object" },   // supported subset (inventory::validate_value)
  "outputSchema": { "type": "object" },
  "inventoryReads": [ { "kind": "device", "fields": ["id","name","declared.role"], "limit": 100 } ],
  "outputKind": "analysis",           // or "proposedChangeSet"
  "timeoutSeconds": 30                // 1–300
}
```

`ctx = {runId, qappId, slug, version, asOf, actor}`; `asOf` is the
frozen run clock. `input.inventory` is reserved: when reads are
declared the engine builds the snapshot and caller-supplied
`input.inventory` is refused.

## Frozen inventory projection (deny-by-default)

Declared fields only, from: `id, kind, name, site, createdAt,
updatedAt`, `observed.<allowlisted>` (the inventory observed
allowlist), `declared.<key>`. Anything else is refused at save.
Snapshot: `{asOf, schemaVersion, reads: [{kind, fields, items,
count, truncated}]}`; limit default 200, max 1000; frozen input
≤256 KiB; SHA-256 of the canonical snapshot JSON is recorded on
the run. Running a Script with declared reads also requires
`itsm.cmdb:read` (snapshot bounded by caller permissions).

## Sandbox (fail-closed)

Python (`MOLECULE_QAPP_PYTHON`, default `/usr/bin/python3`, must
canonicalize under `/usr`) runs via `python3 -I` in a child
process with, established in `pre_exec` before exec:

- user namespace (uid/gid mapped to root-in-namespace),
  mount/network/IPC/UTS namespaces, mounts made private;
- every top-level directory except the system runtime
  (`usr, lib*, bin, sbin, dev`) masked with a **read-only** tmpfs;
  `/dev/shm`, `/dev/pts`, `/dev/mqueue` masked; fresh writable
  tmpfs `/tmp` as cwd; `/usr` bind-remounted read-only;
- `PR_SET_NO_NEW_PRIVS`, umask 077, inherited fds >2 closed;
- rlimits: CPU timeout+5s, address space 512 MiB, file size
  16 MiB, open files 64, processes 128, core 0, stack 8 MiB;
- environment scrubbed (`env_clear` + PATH/HOME/TMPDIR/LANG/
  PYTHONNOUSERSITE/PYTHONDONTWRITEBYTECODE allowlist);
- envelope JSON on stdin, one JSON document on stdout (Script
  prints go to stderr, capped at 16 KiB and secret-scanned before
  display); stdout/output cap 256 KiB; process-group SIGKILL on
  timeout or overflow.

Any sandbox step failing → `QAPP_SANDBOX_UNAVAILABLE`, run
refused. **A Script never runs unsandboxed.** Runs are serialized
by the engine's single-threaded stdio loop (no pool claim).

## Output validation (Rust)

Output ≤256 KiB, secret-scanned, `$secretRef` refused anywhere in
input (save, dispatch before vault resolution, and run) and
output, validated against `outputSchema`.
`proposedChangeSet` output must be
`{operations: [{targetId?, field, current?, proposed, reason}]}`
(≤100 ops; `field` is `declared.<key>`, `site`, or `name` only) —
validated and stored as data; **nothing is applied**.

Error codes: `QAPP_INPUT_INVALID`, `QAPP_INPUT_TOO_LARGE`,
`QAPP_SECRET_REF_REFUSED`, `QAPP_SANDBOX_UNAVAILABLE`,
`QAPP_TIMEOUT`, `QAPP_OUTPUT_TOO_LARGE`, `QAPP_OUTPUT_INVALID`,
`QAPP_OUTPUT_NOT_JSON`, `QAPP_RUNTIME_ERROR`.

## Workflow action (catalogue v6)

`qapp.run` params are a closed whitelist `{qappId, version,
input}`; the pin must name a **published** version (checked at
save for literal pins, re-checked at dispatch). Step detail is
the output JSON. `qapp.definition.create|update|publish|
deprecate` and `qapp.apply` are on the NEVER list.
**Simulation never executes Python** (`simulation.supported:
false`).

## Events

`molecule.qapp.definition_published`, `molecule.qapp.run_completed`,
`molecule.qapp.run_failed` — payload ids/versions/hashes/status/
codes only, never source/input/output bodies.
