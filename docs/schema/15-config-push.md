# Config-push driver (#83 T5)

Native `config-push` driver on the changeset spine (T2), consuming
frozen T4 artifacts. Schema v46, permissions
`push:read/write/admin` (82 → 85; write/admin never
token-grantable, only `push:read` is).

## Honest transport

The existing Relay is **read-only** (`inventory.collect`,
`config.fetch`, `config.backup`, `precheck.run`, `verify.run`;
`config.apply` is refused there and the worker is not in this
repo). T5 therefore does **not** push to real devices. The only
transport is `lab-simulated`: seeded simulated devices
(`push_lab_devices`, running config in DB, hash-only in every
list/record/evidence surface). Any other `transport` value is
refused at changeset create. A real Relay `config.apply` can slot
behind the same envelope later without changing approval
semantics. `push.status` reports `simulated: true`,
`relayApplyAvailable: false`.

## Platforms

| Platform | Support | Semantics |
|---|---|---|
| `eos` | full v1 | atomic session-commit (simulated) |
| `ios` | degraded explicit | no atomicity/rollback guarantee; target payload must carry `acknowledgeDegraded: true`, else `DEGRADED_ACK_REQUIRED`; evidence `degraded: true` |
| `fortios` | refused | `PLATFORM_UNSUPPORTED`, nothing sent |

## Envelope verify (before any mutation)

Target payload: `{platform, configRenderId, artifactHash,
transport?, acknowledgeDegraded?, labFault?}`. The driver verifies
a frozen `config_artifacts` row exists for exactly
render+device and its content hashes to `artifactHash`
(`ENVELOPE_ARTIFACT_NOT_FOUND` / `ENVELOPE_HASH_MISMATCH`).
The spine manifest/approval already bind the payload, so approval
binds the envelope. `envelopeHash` (manifest hash + device +
platform + artifact hash + mode + transport) is recorded per
attempt.

## Execution semantics

- Mode: changeset `vars.mode` = `dryrun` (default) | `apply`,
  bound by approval. `config.propose` defaults to `apply`
  (explicit `mode` param overrides) and now creates
  `driver: "config-push"` changesets with platform/mode/ack params.
- **Backup hash**: SHA-256 of prior running config recorded
  before apply/dry-run. Raw running config is never persisted in
  push records or evidence.
- **Dry-run**: diff hash + line count + backup hash, mutates
  nothing, postcheck `not-run-dryrun`.
- **Post-check**: after apply, re-read running config and compare
  normalized (trimmed, non-blank lines) content to the artifact.
  Mismatch ⇒ `unknown` / `POSTCHECK_FAILED`, lease retained,
  human reconcile — never blind rollback, never fake success.
- **Unknown**: `labFault: timeout-before-apply |
  timeout-after-apply` ⇒ `unknown` / `OUTCOME_UNKNOWN`, lease
  retained (spine semantics). `apply-rejected` ⇒ `failed`.
  `postcheck-fail` drills the post-check path. `labFault` is
  explicit simulated input, validated at create.
- **Max-fail 0**: config-push changesets must have
  `maxFailPercent: 0` (create refuses otherwise); first
  failure/unknown aborts all remaining targets (`skipped`),
  even within the same wave.
- **Kill switch**: `push.killSwitch.set` (`push:admin` only)
  blocks config-push run start (changeset stays `approved`,
  `KILL_SWITCH_ENGAGED`) and is re-checked per target.
- Unseeded lab device ⇒ `LAB_DEVICE_NOT_SEEDED` failure (honest:
  no real transport), platform mismatch ⇒ `PLATFORM_MISMATCH`.

Every attempt (including refusals) writes a `push_records` row:
hashes, platform, mode, status, error code, postcheck, degraded,
message — never config content.

## RPC (5)

`push.status` (read), `push.killSwitch.set` (admin),
`push.labDevice.upsert` (write, secret-scanned, 256 KiB cap),
`push.labDevice.list` (read, hashes only),
`push.record.list` (read, optional changesetId/deviceId).

Events: `push.killswitch.changed`, `push.labdevice.upserted`,
`push.attempt.recorded` (state/platform/mode/hash only).

## REST

`GET /api/v1/push/records`, `GET /api/v1/push/status`
(`push:read`). Kill switch and lab seeding stay session-only.

## GUI

`/app/config` → **Push** tab: kill-switch status/toggle
(push:admin), platform support honesty note, push records table,
lab-device seeding (push:write) with running hashes only.

## Gaps

No real-device transport (Relay `config.apply` does not exist);
no rollback execution (backup is hash-only by design until a real
transport can restore); synchronous execution inherited from
spine; no scheduled pushes.
