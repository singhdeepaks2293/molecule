# Molecule UI design contract (per-tab)

Concise contract from the ChatGPT per-tab review, applied on the
existing Blueprint/graphite system. Existing RPCs only: a pattern
never invents a capability, metric, or state the engine did not return.

## Shell

- Nav IA: **Operations** (subgroups Home · Identity & Access ·
  AAA Services · Observability) · **Automation Studio** (separate
  immersive section, never under ITSM: Studio Home, Library, Builder,
  Versions, Triggers, Templates, Action Catalogue, Approvals, Runs) ·
  **ITSM** · **Intelligence** · **Administration** (incl. Profile &
  API Tokens, Help & Shortcuts).
- Top bar: breadcrumb section / page, global search, Ctrl/Cmd+K,
  density, theme, notifications, account. Status bar: section, route,
  theme, density, session — no invented engine health.
- Workbench pages are framed sheets; Studio is full-bleed immersive.
- Login: two panels — brand/trust (local-first, audited, no cloud
  account) left, sign-in form right; stacks on narrow screens.
  Version/instance shown only from the real status RPC.

## Page patterns (Shell applies by route)

| Pattern | Use | Tabs |
|---|---|---|
| `dashboard` | readings first, then exceptions/actions | Overview, TACACS+, RADIUS, Service Health, SLA, Decision Intelligence |
| `table-drawer` | dense ledger, filters, row opens detail/dialog | Users, Roles, Sessions, Accounting, Audit, Security Events, Access Decisions, Incidents, Problems, Requests, Catalog, CMDB, Knowledge, Changes, Pending Approvals, Change Calendar, Event Outbox/Stream lists, Approvals |
| `split` | primary record + context/timeline aside | Incident/Problem/Request/Catalog/CI/Knowledge/Change detail, Search, Checks, Relay, Events |
| `config` | grouped form, sticky save where page supports it, validation inline | Auth/AAA Policies, TACACS/RADIUS Config, Server Groups, MFA, Custom Fields, Integrations, Automation Rules, Change Templates, Secret References, Vault, Settings |
| `studio` | palette / canvas / inspector, approvals, runs, companion ledgers | Automation Studio Home, Library, Builder, Versions, Triggers, Templates, Action Catalogue, Approvals, Runs |

Detail pages keep `.detail-header/.detail-grid/.detail-panel/.meta-list`.
Tables: sticky header, mono IDs never wrap, sort/filter/pagination only
where the page already supports them. Forms: label above control,
hint/error adjacent, destructive actions confirm with consequence.

## Per-tab intent

- **Operations:** security console. Users/roles show effective access;
  sessions/accounting/audit are evidence ledgers; TACACS/RADIUS pair
  dashboard + config; Relay/Checks show real run/verify state only.
- **Studio:** IDE-like editor; canvas derives from the governed
  definition, palette from the Rust catalogue (permission/NEVER shown),
  inspector schema-driven, simulation labelled local/non-executing.
  Companion views (Home/Library/Versions/Triggers/Templates/Catalogue)
  read the same real RPC data; the Home onboarding checklist derives
  from live definitions/catalogue/runs, never a hand-ticked box.
  Templates are labelled starter drafts until saved. API tokens are
  an honest placeholder until the public API (#34) exists — no fake
  token manager.
- **ITSM:** lifecycle first (priority, SLA, assignment, CI, timeline);
  change detail separates risk/approval/window/evidence/rollback;
  CMDB table + CI detail; catalog/knowledge readable detail.
- **Intelligence:** search results grouped with source metadata;
  index status honest about degraded/unavailable; decision views show
  evidence, never fabricated confidence.
- **Administration:** Vault/secret lists metadata-only (never values in
  lists/search/logs); health shows returned checks only; approvals
  require reason where engine requires it; settings grouped by risk.

## States taxonomy

`loading · empty · error · success · info · warning · running ·
pending · unknown · stale · disabled · unavailable`

- Text/icon carries meaning; colour is reinforcement only.
- Unknown/stale/disabled/unavailable never look healthy (dashed,
  muted). Error states name what failed, whether data saved if known,
  and the safe next action/retry. Empty ≠ permission-denied ≠ error.
- Loading preserves layout (skeleton/spinner + label); toasts confirm
  completed actions, they are not the only error surface.

## Accessibility / responsive

WCAG 2.2 AA contrast, visible focus, keyboard alternatives to drag,
44px targets on touch widths, reduced motion, dark/light parity,
1440/1024/390 layouts. Studio keeps structured step view beside canvas.

Premium shell: workspace chips, context panel (theme/density/session), notifications centre (approvals/security/MFA real data), Overview exceptions first.
