# CodeGraph index — Molecule codebase

Indexed 2026-12-06 with CodeGraph 1.6.7 (installed from source; see
`codegraph --version`). The index is local only: `.codegraph/` holds the
SQLite graph and is **not** in the repo `.gitignore` yet — add `.codegraph/`
there if the index should stay out of git. Auto-sync watches the tree, so
the graph follows edits, including the uncommitted W9 working-tree changes
present at index time.

## Index run

```bash
cd ~/workspace/molecule
codegraph init --yes
```

```
Initialized in /home/hatch/workspace/molecule
Scanning files...
Parsing code...
Resolving refs...
Linking dynamic dispatch...

Indexed 203 files
13,225 nodes, 48,776 edges in 1m 33s
```

No parse warnings. Only 203 of the 629 tracked files are in the graph —
CodeGraph indexes source files; Markdown docs, JSON/YAML config (except 4
YAML files with symbols), and other non-code files are not nodes.

## Status (`codegraph status`)

```
Files:     203
Nodes:     13,225
Edges:     48,776
DB Size:   52.27 MB
Backend:   node:sqlite — built-in (full WAL)
Journal:   wal
Index is up to date
```

Nodes by kind (top): function 4,080 · property 3,298 · method 1,565 ·
constant 1,247 · import 1,192 · variable 770 · interface 376 · file 199 ·
enum_member 139 · type_alias 136 · struct 124 · class 63 · enum 28.

Files by language: TSX 70 (the renderer: 59 pages + components) · Rust 46
(the engine: `rust/src/`) · Python 41 (39 with symbols; the Relay worker) ·
TypeScript 24 · JavaScript 18 · YAML 4.

## Sample explores

### `codegraph explore "workflow execute step dispatch"`

90 symbols across 3 files. Blast radius highlights:

- `WorkflowStep` (rust/src/workflow.rs:431) — 3 callers in `rust/src/workflow.rs`
- `WorkflowDefinitionStep` (src/shared/ipc.ts:3403) — 4 callers in
  `src/renderer/pages/Workflows.tsx`, `src/shared/ipc.ts`
- `checkWorkflowStep` (src/shared/ipc.ts:1533) — 1 caller in `src/renderer/lib/api.ts`
- `WorkflowStepRow` (src/shared/ipc.ts:3540) — 1 caller in `src/shared/ipc.ts`

Source returned is the verbatim, line-numbered on-disk source — e.g. the
`WorkflowDefinitionStep` interface (key, type, params, maxAttempts,
actionVersion) and the `checkWorkflowStep` RPC in `src/shared/ipc.ts`.

### `codegraph explore "load_dek keyring secret store"`

56 symbols across 5 files. Blast radius highlights:

- `load_dek` (rust/src/engine.rs:529) — 1 caller in `rust/src/engine.rs`;
  tested via callers in `rust/src/checks.rs`, `rust/src/itsm.rs`
- `SecretStoreState` (rust/src/engine.rs:186) — 3 callers in
  `rust/src/main.rs`, `rust/src/engine.rs`; tested via callers in
  `rust/tests/itsm_step11_tests.rs`, `rust/tests/itsm_step13_tests.rs`

The explore returns the `SecretStoreState` enum verbatim (`Running` = key in
the OS credential store; `DegradedFallback` = key in a 0600 key file) — the
current secret-store state the vault plan (#36) is evolving.

## Useful commands against this index

```bash
codegraph status                 # stats, backend, warnings
codegraph files --format grouped # file structure by language
codegraph query <name>           # search symbols
codegraph explore "<question>"   # symbols + call paths + blast radius
codegraph node <symbol|file>     # one symbol's source + callers
codegraph callers <symbol>       # what calls it
codegraph callees <symbol>       # what it calls
codegraph impact <symbol>        # what a change would affect
codegraph cycles                 # circular imports (exits 1 if any)
codegraph sync                   # incremental update (usually automatic)
```

The MCP server (`codegraph serve --mcp`) is what wires this index into an
agent; `codegraph install` configures agents — neither was run here, the
index alone was the ask. Re-run `codegraph index` after a `codegraph upgrade`
if the index was built by an older version.
