# Molecule ITSM — UI/UX Specification

**Track G · Research and documentation only · 2026-12-01**

> Legend: **VERIFIED** = checked against the repo on 2026-12-01.
> **ASSUMPTION** = from the Track G brief (master spec §14); no spec
> text file exists in the repo. **RECOMMENDATION** = proposal, not a
> decision. **UNRESOLVED** = needs a user decision (see
> `MOLECULE_ITSM_OPEN_DECISIONS.md`). Nothing here is implemented.
> No ITSM screen exists yet; no ITSM screen may be built until the
> roadmap step that owns it is approved.

## 1. Verified design baseline (do not rebuild)

| Fact | Evidence (VERIFIED) |
|---|---|
| Design tokens in `src/renderer/styles/tokens.css`: shell dark navy `#111C2D`, secondary `#1B2A3E`, elevated `#26374C`, primary action `#3686D8`, light workspace `#E8EDF3`, white `#FFFFFF`, primary text `#192B40`, secondary text `#8495A9`, healthy muted green `#183C35`; warning amber `#9A6B0F`, critical red `#B3261E` (lightened in dark theme) | `tokens.css`, README Phase A |
| Dark / light / system themes — real separate token sets, not colour inversion; `color-scheme` set per theme | README Phase A/B |
| Collapsible left nav (persisted; transient narrow mode ≤1100 px never overwrites preference); arrow-key nav in sidebar | README Phase B |
| 24 AAA screens UI-01–UI-24 (login, MFA, first-admin, recovery, shell, overview, users, roles, auth policies, sessions, MFA mgmt, TACACS+/RADIUS dashboards+config, server groups, AAA policies, device clients, accounting, audit, security events, access decisions, secrets, health, approvals, settings) | `src/renderer/pages/`, README |
| Shared components: `DataTable` (sort/filter/search/pagination/selection/column visibility), focus-trapped `Dialog`/`ConfirmDialog` (incl. type-to-confirm), `useForm`/`useUnsavedChanges`, `ValidationSummary`, `Pagination`, toasts, keyboard-navigable `Tabs`, themed `Select`/`Textarea` | `src/renderer/components/`, README Phase B |
| Hash router, no router/state library; hand-built components; no UI framework | `package.json`, README |
| Honest states everywhere: loading skeleton, empty, error (bridge message + Try again), unavailable, permission-denied naming the exact missing permission; zero backend internals in UI text | README Phase D |
| Verified at 1024/1280/1440/1920 px, no horizontal overflow; tables scroll inside cards with sticky headers | README Phase B/D |
| Keyboard: visible 2px focus outline on every focused element, Esc closes dialogs, Enter submits, focus trap holds, ARIA audit clean (headless only; no real-display/screen-reader walkthrough) | README Phase D |
| Design-preview mode (`VITE_DESIGN_PREVIEW=1`) shows labelled synthetic rows + banner "Design preview — no backend, not authentication"; default build never shows authenticated content without a backend | README |

**Hard rule (ASSUMPTION from §14): preserve the existing design
system, shell and Phase A screens. Do NOT rebuild the AAA UI.**
ITSM screens reuse the tokens, shell, components and state patterns
above. Any new screen that invents its own tokens, nav, or dialog
pattern is a defect.

## 2. Navigation (proposed)

### 2.1 Structure (RECOMMENDATION)

Extend the existing collapsible left nav with four new top-level
sections, placed *after* the existing AAA sections so current
navigation order is unchanged:

| Section | Contents (proposed screens) |
|---|---|
| **ITSM** | Dashboard · Incidents · Changes · Problems · Requests · CMDB · Knowledge · SLAs · Approvals (ITSM) — see note below |
| **Integrations** | Providers (list) · Provider detail (per-platform tabs) · Sync runs · Webhooks (if built) · Field mappings |
| **Intelligence & Search** | Search (global) · Saved searches · Index health/admin · Decision Intelligence (recommendations inbox) |
| **Decision Intelligence** | (Alternatively a subsection of Intelligence & Search — see D-07.) Recommendations queue · Model/provider settings · Evaluation & corrections log |

Notes:

- **Approvals:** the existing AAA Approvals screen (UI-23) stays
  as-is. ITSM approvals are a separate list under ITSM unless the
  user approves unifying them (UNRESOLVED — D-02). Do not merge
  silently; the two approval kinds have different separation-of-
  duties rules.
- **Configuration-aware nav (ASSUMPTION):** sections are optional.
  A section with no configured provider/module appears collapsed or
  hidden per the user's preference, but its *absence* must be
  explainable: an empty section shows "Not configured" with the
  action that configures it — never a dead link, never a fake
  "connected" state.
- **Never display a provider as connected/healthy unless verified.**
  Provider status is derived from a live health check (or the most
  recent verified check with its timestamp), never from the mere
  existence of a config row. Statuses: `verified` (checked, working,
  timestamped) / `degraded` / `unreachable` / `not-configured` /
  `not-implemented`. Unknown is shown as unknown.

### 2.2 Navigation rules

- New screens follow the existing hash-router pattern; every screen
  reachable by nav and direct hash; unknown route → honest
  "Page not found" with a safe action back (existing pattern).
- Sidebar collapse/expand and keyboard arrow navigation extend to
  the new sections unchanged.
- Permission-gated nav items: an item the current role cannot use is
  shown disabled with the reason, or hidden — the existing AAA
  pattern is "disabled with explanation" for actions; follow it
  (RECOMMENDATION). Never show a screen the user cannot open as if
  it were available.

## 3. ITSM dashboard (proposed contents)

The ITSM dashboard is an overview, not a control room. Proposed
contents (RECOMMENDATION; exact widgets UNRESOLVED — D-03):

- Open incidents by status/priority (counts only from real records;
  zero is shown as zero, never hidden).
- Changes awaiting approval / scheduled changes (next 7 days).
- SLA breaches and at-risk items (with the calendar/timezone in
  effect named on the card).
- Sync health per connected provider (last successful sync time,
  failures since).
- Recent audit activity (ITSM-scoped).
- CMDB summary (counts by CI type; stale/unknown CIs flagged).
- Decision-intelligence queue depth (recommendations awaiting human
  review) — counts only; no prediction is shown as fact.

Every card links to the underlying filtered list. Every card has an
empty state ("No open incidents") and a permission-denied state
("Unavailable — missing permission", per the Phase D fix C-D-C3).
No card invents data while loading.

## 4. Contextual intelligence panels (per module)

Each ITSM module (incident, change, problem, request, CMDB record)
gets a contextual panel (RECOMMENDATION) showing, for *that* record:

- Related records (linked incidents/changes/CIs) with their status.
- Recommendations for this record (from Laya/ML, if enabled) with
  model provenance, record version, confidence where supplied, and
  Accept / Reject / Correct actions — all audited.
- Search hits for similar past records (permission-filtered).
- Sync state for this record (which provider, last sync, conflicts).

Rules: panels show **recommendations, never decisions**. A
recommendation is labelled with its model and version. A stale
record version forces a recompute/abstain notice. No panel shows a
prediction as a fact, and no panel executes anything.

## 5. UX requirements

### 5.1 General

- **Spacious network-ops interface.** Dense tables are fine; cramped
  forms are not. Follow the existing card + tab/section grouping
  (Phase B forms pattern).
- **Strong tables/filtering.** All ITSM lists reuse `DataTable`:
  sort, filter, search, pagination, column visibility, row
  selection with contextual actions, saved views (RECOMMENDATION —
  per-user saved filters/views, stored locally via the engine, not
  in renderer localStorage).
- **Keyboard navigation.** Same bar as Phase D: tab order sane,
  visible focus, Esc closes dialogs, Enter submits, arrow keys in
  nav and tabs. New screens must pass the same headless checks
  before any release claim.
- **Collapsible nav, light/dark/system themes.** Unchanged behaviour;
  new screens must render in both themes with zero horizontal
  overflow at 1024–1920 px.
- **Accessible focus; status not by colour alone.** Status is always
  text + icon/shape, never colour only (existing token discipline:
  warning/critical have text labels).
- **No ML dashboards on the login page.** The login page (UI-01)
  stays exactly as it is: branding + sign-in, all 14 states. No
  recommendations, no intelligence widgets, no record counts there.

### 5.2 States every new screen must implement

| State | Required behaviour |
|---|---|
| Loading | Skeleton (existing pattern); never a blank page |
| Empty | Honest empty copy + the action that creates the first item (if permitted) |
| Offline / engine down | Existing engine-down banner; pages show down state and reload on recovery (Phase D fix C-D-C2) |
| Partial | If one section fails, that section says Unavailable; the page does not fail as a whole (Phase D fix C-D-C3 pattern) |
| Error | Bridge/engine message verbatim + Try again; no internals (`jsonrpc`, `-32601`, stack traces) in UI text |
| Permission-denied | Names the exact missing permission |
| Not configured | Names what is missing + the configuring action |
| Provider unverified | "Status unknown — last checked <time>" — never "Connected" |

### 5.3 Honesty rules (binding)

- **No fake live data.** Counts, statuses and lists come from the
  engine or a verified provider check. Zero/empty is displayed, not
  hidden or padded.
- **No fake predictions.** An ML recommendation is shown as a
  recommendation with provenance and confidence; an abstention is
  shown as an abstention, not as a low-confidence guess.
- **No simulated execution success.** A change execution shows its
  real state machine (requested → approved → dry-run → executing →
  verified → done/failed/rolled-back). Nothing is shown as done
  until the engine (or a verified provider callback) says so.
- **No simulated provider health.** See §2.1.

### 5.4 Forms & destructive actions

- All ITSM forms use `useForm` + `useUnsavedChanges` (dirty
  tracking, discard confirm, `beforeunload`).
- Destructive actions (delete record, revoke approval, disconnect
  provider, rebuild index) use `ConfirmDialog`, type-to-confirm
  where the existing pattern requires it.
- Validation is presentation only; the engine enforces. Inline
  errors + validation summaries that focus the failing field
  (Phase B pattern).

### 5.5 Attachments & external content

- External-ITSM content is rendered as plain text (escaped) by
  default; no raw HTML from a provider is injected into the DOM.
- Attachments are listed with name/size/type/"not scanned" labelling
  until a scanner is approved; download requires an explicit click
  and a permission check; nothing auto-opens.

## 6. Screen inventory (proposed, not built)

| # | Screen | Owner step |
|---|---|---|
| ITSM-01 | ITSM dashboard | Step 2 |
| ITSM-02 | Incidents list + detail (tabs: details, timeline, linked records, intelligence panel, audit) | Step 2 |
| ITSM-03 | Changes list + detail (state machine, approvals, execution, verification evidence) | Step 3 |
| ITSM-04 | Problems list + detail | Step 4 |
| ITSM-05 | Requests (catalog) list + detail | Step 4 |
| ITSM-06 | CMDB browser + CI detail (relationships graph as list-first; visual graph only if approved) | Step 4 |
| ITSM-07 | Knowledge list + article view | Step 4 |
| ITSM-08 | SLA definitions + breaches | Step 2/4 |
| INT-01 | Providers list + provider detail (per-platform tabs) | Step 7/8 |
| INT-02 | Sync runs + per-run record outcomes + conflicts | Step 7/8 |
| INT-03 | Field mappings editor | Step 7 |
| SRCH-01 | Global search + saved searches | Step 6 |
| SRCH-02 | Index health / admin (rebuild, reconciliation) | Step 6/11 |
| INTEL-01 | Recommendations queue + detail (provenance, accept/reject/correct) | Step 9/10/12 |
| INTEL-02 | Model/provider settings + evaluation | Step 9/12 |

Each screen needs its own detail spec at its roadmap step; this
document sets the shared rules only.

## 7. Open UI questions

- Whether ITSM and AAA approvals unify (D-02).
- Whether Decision Intelligence is its own nav section or a
  subsection (D-07).
- Saved-views storage and sharing semantics (D-03).
- CMDB relationship visualisation: list-first vs graph (D-04).
All are UNRESOLVED; see `MOLECULE_ITSM_OPEN_DECISIONS.md`.
