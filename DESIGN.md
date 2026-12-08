# Molecule — DESIGN.md

<!-- impeccable:design-schema 1 -->

## World

**The Blueprint (the drawing office).** Molecule is a drawing office for network change. A change is a drawing: it is drafted, revised, approved, built, and verified — and the revision table is the audit trail. The interface is a sheet of paper on a drafting table: a warm-white ground, deep ink-blue structure, hairline rules instead of shadows, and a title block on every page that carries the drawing number, the title, the revision, and the status. The sidebar is a committed deep-blueprint rail — the one saturated plane on the page — and the workspace is paper. Light is the default; the dark variant is a true blueprint (deep blue ground, white ink lines), not an inversion.

This world replaces the incumbent dark-navy/blue look entirely. The old look is evidence of what the product is, not authority over what it becomes. Nothing of the old palette survives: no `#111C2D` shell, no `#3686D8` primary, no card-shadow depth system.

## Mode

OPERATE. The visitor completes a task. Scanability, consistency, and the real usage scene outrank expression. Ambition shows as precision and restraint: a strict grid, a visible construction rule, exact type, and one signature move (the title block). No marketing flash, no hero, no decoration that does not carry information.

## Direction record (concept-seed roll)

- Seed reference: `seed:3704f696bc22ba64` (key `e7f44190f96724b356967645ddabb2ad`, mode operate, scope direction).
- Assigned index: 4 — build candidate 4 of the grounded list below.
- The user approves this direction from the Phase B screenshots (shell + key pages), not from a decision page: the redesign coordinator is a subagent with no decision-page channel, so the roll's choice is built and shown.

### Seven grounded candidates (from the network engineer's world, ordered by resonance)

1. **Signal box / railway switchyard** — switching and routing through interlocked points; the change routed through approvals. Ground: ballast grey and steel; type: grotesk with tabular numerals; signature: the track diagram.
2. **Telephone exchange / switchboard** — patching circuits, connecting endpoints; the operator's ritual. Ground: bakelite black and brass; type: engraved caps; signature: the patch cord as the connection line.
3. **Nautical chart / atlas** — navigation by waypoints, safe passage; the change as a voyage with a plotted course. Ground: chart paper; type: serif italic names with tabular figures; signature: the rhumb line.
4. **Blueprint / technical drawing** — precision, grid, revision; the change as a drawing with a revision table. Ground: paper white with blueprint-blue lines; type: technical grotesk with mono dimensions; signature: the title block and the revision table. **ASSIGNED — this is the build.**
5. **Ledger / double-entry book** — every entry balanced, every change accounted; the audit trail as a ledger. Ground: paper cream and ink; type: serif with tabular figures; signature: the ruled column and running balance.
6. **Air-traffic strip board** — flight strips sequenced and handed off between sectors; the change as a strip moving through sectors. Ground: dark board with coloured strips; type: mono strip data; signature: the strip as a card that moves.
7. **Herbarium / field notebook** — specimen records, labelled, dated, filed; the device inventory as a collection. Ground: paper, ink, one botanical colour; type: italic names with small caps; signature: the specimen label.

### Challenger verdicts (fused against the assigned direction on audience identification + product clarity)

- **variable-font-specimen** — DECLINED. A type specimen is a Persuade/Experience form; it does not read as a working console. Kept line (raise): **Baseline grid** — every text size sits on a 4px baseline grid; hierarchy by scale contrast alone.
- **pop-culture-shelf-streaming-title-card-wall** — DECLINED. A poster wall is an entertainment browsing form, not an operations console. Kept line (raise): **One thing at a time** — only the focused item expands to show its metadata; everything else stays at rest.
- **digital-design-canon-dark-first-developer-console** — COMPETITIVE (full alternate, not built). It holds audience identification — engineers recognise it — but it is the incumbent look: graphite, hairline seams, dark-first. Choosing it would be a refusal to redesign. Recorded as the standing alternate.
- **notation-diagram-systems-star-atlas** — DECLINED. A star field does not read as a console, and its deep-navy ground is too close to the old look. Kept line (raise): **Magnitude ramp** — severity is shown by marker weight on a fixed ramp, not by colour alone.
- **editorial-sequence-montage-botanical-folio-season** — DECLINED. Cream plates with engraved italic is the category-default cluster the calibration warns about, and a folio is an editorial form, not an operations console. Kept line (raise): **One scale, one ground** — every page uses the same grid and ground; nothing re-invents the frame.
- **crouwel-grid-specimen** — COMPETITIVE (full alternate, not built). It holds the grid-discipline axis — the visible construction grid is genuinely useful for a dense console — but monumental letterforms do not fit an Operate surface. Recorded as the alternate.

### Raises applied to the assigned direction (named for their donor)

- **Baseline grid** (variable-font-specimen): 4px baseline grid; hierarchy by scale contrast.
- **One thing at a time** (streaming wall): only the focused item expands; the rest stays at rest.
- **Magnitude ramp** (star-atlas): severity by marker weight on a fixed ramp, never colour alone.
- **One scale, one ground** (botanical-folio): one grid, one ground, every page.

## Tokens

Every text/background pairing below was measured by WCAG contrast computation (script, not eyeballed). All pass 4.5:1. The old defect (white on `#3686D8` at 3.78:1) is gone by construction: the primary blue is `#1E40AF` (white on it 8.72:1) and links use `#1D4ED8` (6.37:1 on paper).

### Light (default — the new world)

| Token | Value | Use | Measured contrast |
|---|---|---|---|
| `--sheet` | `#FAF9F6` | workspace ground (paper) | — |
| `--sheet-2` | `#F1EEE7` | tinted ground (subtle panels) | — |
| `--surface` | `#FFFFFF` | cards, inputs, dialogs | ink on it 14.44:1 |
| `--ink` | `#1B2A41` | primary text | 13.72:1 on paper |
| `--ink-muted` | `#4A5A6E` | secondary text | 6.70:1 on paper |
| `--ink-faint` | `#5B6B7E` | tertiary text | 5.18:1 on paper |
| `--rule` | `#C9D4E3` | hairline rules (1px) | — (not text) |
| `--rule-strong` | `#9FB0C6` | strong rules (title block frame) | — |
| `--primary` | `#1E40AF` | primary action fill | white on it 8.72:1 |
| `--primary-hover` | `#1A3694` | primary hover | white on it 10.50:1 |
| `--primary-active` | `#162C7A` | primary pressed | — |
| `--link` | `#1D4ED8` | links, accent text on paper | 6.37:1 on paper |
| `--rail` | `#1E3A5F` | sidebar rail (committed blue plane) | white on it 11.50:1 |
| `--rail-text` | `#DCE6F2` | rail text | 9.12:1 on rail |
| `--rail-muted` | `#A9BCD4` | rail secondary text | 5.93:1 on rail |
| `--rail-faint` | `#8FA6C2` | rail tertiary text | 4.60:1 on rail |
| `--ok` | `#166534` | ok text/state | 6.77:1 on paper; 6.03:1 on `--ok-bg` |
| `--ok-bg` | `#E3EFE6` | ok tint | — |
| `--warning` | `#92400E` | warning text/state | 6.73:1 on paper; 6.04:1 on `--warning-bg` |
| `--warning-bg` | `#F7ECD2` | warning tint | — |
| `--danger` | `#B91C1C` | danger text/state | 6.15:1 on paper; 5.29:1 on `--danger-bg` |
| `--danger-bg` | `#FBE3E1` | danger tint | — |
| `--focus-ring` | `#1D4ED8` | keyboard focus outline (2px solid) | visible on paper and on rail |
| `--input-bg` | `#FFFFFF` | input fill | — |
| `--input-border` | `#B9C4D0` | input border | — |

### Dark (blueprint-dark variant — deep blue ground, white ink lines)

| Token | Value | Use | Measured contrast |
|---|---|---|---|
| `--sheet` | `#0E1E33` | workspace ground | — |
| `--sheet-2` | `#16283F` | surface | text on it 12.99:1 |
| `--surface` | `#16283F` | cards | text on it 12.99:1 |
| `--ink` | `#EAF0F7` | primary text | 14.62:1 on ground |
| `--ink-muted` | `#A9BCD4` | secondary text | 8.65:1 on ground |
| `--rule` | `#2A3F5C` | hairline rules | — |
| `--primary` | `#2B5CB8` | primary action fill | white on it 6.31:1 |
| `--link` | `#93C5FD` | links | 9.30:1 on ground |
| `--rail` | `#0A1726` | sidebar rail (darker blue) | — |
| `--rail-text` | `#DCE6F2` | rail text | — |
| `--ok` | `#7BC8A4` | ok | 8.50:1 on ground |
| `--warning` | `#D9A441` | warning | 7.46:1 on ground |
| `--danger` | `#E57373` | danger | 5.62:1 on ground |
| `--focus-ring` | `#93C5FD` | keyboard focus outline | — |
| `--input-bg` | `#141F2E` | input fill | text on it 14.47:1 |

### Type

- UI face: a system workhorse stack — `"Liberation Sans", "Noto Sans", "DejaVu Sans", -apple-system, "Segoe UI", Roboto, Arial, sans-serif`. Rationale: the product is offline-first ("Local-first · No cloud required"), so no webfont fetch; Google Fonts is unreachable from the build environment and a fetched face would break the offline commitment. Liberation Sans is installed on the sandbox and on Fedora. A self-hosted display face can be added later via `impeccable font-fetch` when network allows; it is not required for this world.
- Data face (mono): `"Liberation Mono", "DejaVu Sans Mono", ui-monospace, SFMono-Regular, Menlo, Consolas, monospace`. Mono is used ONLY for code, data, and measurement (IDs, figures, timestamps, event types) — never as a costume for "technical".
- Scale (4px baseline grid): 13px small, 14px base, 16px large, 20px title, 24px page title. Page titles are 24px semibold, no kicker or eyebrow above them (ban). Headings carry their own weight.
- Measure: body text 65–75ch. Tabular numerals for figures (`font-variant-numeric: tabular-nums`).

### Space, radius, depth

- Space scale: 4 / 8 / 12 / 16 / 24 / 32 / 48px. Tight groups, generous separation, more space above a heading than below it.
- Radius: 4px small, 6px medium, 8px large. No pill radii on the shell.
- Depth is hairline rules, not shadow. Panels are separated by a 1px rule or a tinted ground. Shadows, where a floating element truly needs one (dialogs, menus), carry an offset and a soft blur — never a zero-offset coloured halo, never a hard offset block shadow.

### The signature move — the title block

Every page opens with a **title block**: a ruled frame (1px `--rule-strong` border, no shadow) carrying, in one row, the drawing number (the page's key identifier, e.g. the route or the record ID, in mono), the page title (24px semibold), the revision/status (version, state badge), and the primary action at the right. It is the blueprint's title block made functional: it tells the engineer which drawing they are on, which revision, and what state it is in, before any content. It is NOT a kicker or eyebrow — it is a data frame, and the title inside it is the page's `<h1>`.

### Navigation — the drawing index

The sidebar is the drawing index: sections are sheet groups, pages are sheets. The active sheet is marked with a filled revision square and a tinted ground, never colour alone. Section titles are small-caps technical lettering (11px, letterspaced, `--rail-muted`). Nav icons are drawn SVG (one consistent stroke and weight) — the old unicode glyphs (▦ ◉ ◆ ▲) are retired; a glyph is not an icon system. The rail is the committed blue plane (`--rail`); the workspace is paper. At ≤1100px the rail collapses to icons; at 390px the top bar collapses (search behind an icon, theme into the account menu) instead of colliding.

### Tables and data

Tables are ruled ledgers: a header row in 12px small-caps lettering with a strong rule beneath, rows separated by 1px hairline rules, no heavy card borders. The ID column is `white-space: nowrap` in mono (never wraps mid-token). Sort headers get a taller hit area via padding (≥28px), not a larger font. Pagination buttons are ≥28px tall. Row hover is a paper tint, not a shadow. Status is a marker (weight on the magnitude ramp) plus text, never colour alone.

### States and browser surfaces

Hover, disabled, loading, error, empty — every state is drawn in the world's tokens. Keyboard focus is a 2px solid `--focus-ring` outline with 2px offset, everywhere. Text selection, caret, scrollbars, and focus rings are themed from the palette (no browser-default chrome). Copy uses the product's own language; controls name their action; errors name the problem and the recovery.

## Direction contract — the shell (first surface)

- **THESIS:** A network change is a drawing: drafted, revised, approved, built, verified. The interface is the drawing office — paper, ink, rules, and a title block — and it refuses the dark console default every network tool ships.
- **OWN-WORLD:** Warm-white paper ground with a committed deep-blueprint rail; hairline rules, not shadows; technical grotesk with mono for data; a title block on every page; status by marker weight on a fixed ramp. Recognisable with all content removed: blue rail, paper sheet, ruled frame, title block.
- **STORY:** The engineer opens the app and knows at once which drawing they are on, which revision, and what state it is in. They find a page from the index, read a table as a ledger, and act — approve, run, verify — with the primary action always in the title block, always at 8.72:1.
- **FIRST VIEWPORT:** Deep-blue rail on the left (index of sheets, active sheet marked); paper workspace; the title block across the top (drawing number in mono, 24px title, revision and status, primary action right); below it, the work — a ruled ledger or a status board, never a card grid. The signature move (title block) is the first thing read.
- **FORM:** Third of seven grounded candidates? No — fourth of seven (blueprint, ordered by resonance: switchyard, switchboard, chart, **blueprint**, ledger, strip board, herbarium). Seed reference `seed:3704f696bc22ba64`. Build path: code-led (Operate mode; no image generation in this harness).
- **FINISH:** unreviewed and undocumented is unfinished; this build ends with the finish review, the verdict, DESIGN.md, and every shipping raster carrying its provenance.

## What is preserved vs replaced

Preserved (product truth, not look): every route, every data field, every action, all RBAC behaviour, the Studio editor stack (React Flow, dnd-kit, zustand, immer, zod, CodeMirror 6, elkjs), the theme selector (Light/Dark/System), the keyboard-focus behaviour, the skip link, the honest empty states, the audit's structural fixes (responsive top bar, ID nowrap, hit areas, auth redirects, filter alignment, Approvals layout).
Replaced (the look): the entire token set (dark-navy shell, `#3686D8` primary, card-shadow depth), the KPI card grid on Overview (banned hero-metric template — replaced by a readings ledger), the unicode-glyph nav icons (replaced by drawn SVG), the top-bar crowding (badges moved, placeholder shortened), the table presentation (ruled ledger, not bordered cards).

## Craft-floor compliance (checked at build)

No kicker/eyebrow above any heading (ban). No same-size icon+heading+text card grid as page structure. No hero-metric template. No gradient text, no decorative glass/blur, no one-sided bar on a rounded box, no hard offset shadows, no sparklines or progress rings standing in for content, no mono as costume, no unicode/emoji icons, no geometric masks. Light picked from the use scene (a lit drafting office / daytime operations; the dark blueprint variant covers night use). Contrast ≥4.5:1 on every text pairing by construction, verified by computation and by live measurement.

## Revision — whole-UI elevation (2026-12-08)

Refinement, not redesign: the Blueprint world above is preserved exactly (paper `#FAF9F6`, ink `#1B2A41`, primary `#1E40AF`, committed rail, title block, hairline rules). This revision elevates the interaction layer of the whole UI in CSS only (`tokens.css`, `components.css`, `app.css` — no markup, logic, or data changes; every existing class name and token still works, verified by selector/token diff).

### Borrowed from VireoNet (owner's project, reuse authorized)

Ideas taken from `vireonet/frontend` (`src/styles/tokens.css`, `components/layout/Nav.tsx`, `components/ui/DataTable.tsx`, `components/StateTimeline.tsx`, `components/DiffViewer.tsx`), re-tuned from Breeze cyan/grey to Blueprint blue/paper — the pattern is borrowed, the palette is not:

- **Framed views** (Breeze `.frame`): cards, table wraps, readings, search results, login card, and the title block get `--shadow-frame` — a 1px ink-tinted edge plus soft offset blur. Structure is still hairline rules; the frame only lifts the sheet off the paper.
- **Highlight-soft selection**: new `--highlight` / `--highlight-soft` / `--highlight-border` pair. Selection is always tint + full hairline frame, never colour alone: active nav item (Places-panel pattern: transparent frame at rest so nothing shifts), checked table rows (`tr:has(.col-select input:checked)`), selection toolbar, tabs, column-menu and search-result hover, ghost-button hover.
- **Dense sticky-header tables** (DataTable/item view): the ledger scrolls inside its frame (`max-height: min(68vh, 760px)`, stable scrollbar gutter) under a genuinely sticky header on `--header-bg`; rows tighten to 8px vertical, figures are tabular, hover is `--row-hover`, the sorted column (`aria-sort`) takes link colour plus an inset rule, and pagination stays in reach below the frame.
- **Precise focus**: fields take the Breeze pattern — highlight border + 3px soft halo (`--focus-halo`) — while keyboard focus keeps the 2px solid `--focus-ring` outline everywhere; on the rail the ring is white (`--rail-focus`) so it cannot vanish into the blue. Invalid fields halo in danger tint.
- **Thin scrollbars**: `scrollbar-width: thin` plus WebKit thumb styling from the palette, both themes.
- **State chips / timeline / diff vocabulary**: `.state-chip[data-state=done|current|failed]`, `.state-timeline`, and `.diff-view` / `.diff-table` / `.diff-line[data-type=add|remove]` are drawn in tokens (sign always accompanies diff tint) mirroring StateTimeline/DiffViewer semantics. No page emits these classes yet — they exist so the first change-state strip or config diff lands in the system instead of inline colour. The existing activity `.timeline` gains a ruled spine with revision-square nodes, echoing the nav marker.

### Refinements within the world

- Shell/nav/topbar: nav items carry the transparent-frame selection pattern with icon brightening on hover/active; topbar gets the frame lift and a 34px control rhythm (`--control-h`) shared with buttons and the search input.
- Buttons: one transition system (`--ease-out`, 120–180ms, state change only); pressed state takes highlight-soft; danger uses the new `--danger-solid` fill (see contrast fix below) instead of a brightness filter.
- Forms: hover border step, drawn SVG select chevron per theme (native arrow retired), placeholder stays `--ink-faint` (AA on both input grounds), checkbox/radio `accent-color`, search clear button no longer overlaps typed text.
- Dialogs/toasts: deeper `--shadow-dialog`, one authored entrance (fade + 6px rise, exponential ease-out), dialog footer on paper tint; toasts drop the one-sided bar for a full tinted frame plus tone dot.
- Badges/tabs: tabular figures, active tab sits on surface with a full frame meeting its rule; tabs scroll horizontally instead of crushing.
- Browser surfaces: text selection, caret, scrollbars, underline offset, `code`/`pre` framing, balanced headings, 65–72ch measure on descriptions/notes/snippets.
- `.skeleton` / `.spinner` (emitted by feedback.tsx, previously unstyled) are now drawn; empty/error state blocks get a dashed ruled frame on paper.
- `--border` / `--surface-muted` aliases are defined: Settings.tsx already referenced them with light-only fallbacks, which broke dark parity.
- Responsive: card grid cannot overflow below 280px, toasts go full-width at 640px, filter/search fields stack full-width, page title steps down, dialog padding tightens. All prior audit guards (1100px icon rail, 390px topbar collapse, 44px targets) are unchanged.
- Reduced motion zeroes transitions/entrances (spinners slow rather than stop, so "working" still reads); forced-colours mode keeps frames and focus legible.

### Contrast (measured, WCAG AA)

All prior pairings stand. New pairings measured by computation: ink on highlight-soft 11.96:1 light / 11.44:1 dark; link on highlight-soft 5.55:1 / 7.28:1; ink-muted on table header ground 6.08:1 / 6.66:1; selection ink 9.97:1 / 5.50:1; diff add/remove text on tints 6.03:1 / 5.29:1 light, 6.13:1 / 4.89:1 dark. One defect fixed: white label text on the dark theme's danger fill measured 2.99:1 (it reused the danger *text* colour `#E57373`); `--danger-solid: #C62828` gives 5.62:1, hover `#B3261E` 6.54:1. Dark blueprint parity is by token construction — every new surface resolves through the same token names in both themes.

### Verification

Selector/token diff against the pre-revision CSS: no class or variable removed (8 classes and 28 tokens added, all listed above). `vite build` passes. Visual verification at shipping sizes (light/dark, 1440/1024/390) is still owed by the parent before this is called done — in particular the framed table's internal scroll height and the toast frame change.

### ChatGPT UI ideas revision (operations workbench + immersive Studio)

- Two shell modes: `data-mode="workbench"` for module pages (framed, padded)
  and `data-mode="immersive"` for `/app/studio*` (full-bleed workspace).
- Graphite/navy tokens both themes (light graphite ink on neutral paper,
  navy rail/primary; dark graphite-navy ground). Inter / JetBrains Mono
  lead the font stacks with offline system fallbacks — no webfont fetch;
  self-hosting the faces is owed when network access allows fetching them.
- Ctrl/Cmd+K command palette (permission-filtered nav + real actions),
  shell status bar (section/route/theme/density/session, no invented
  engine health), comfortable/compact density persisted per user.
- Studio: resizable/collapsible palette+inspector (persisted), minimap,
  undo/redo draft history, keyboard shortcuts with a real shortcuts list.
- Module detail pattern: `.detail-header/.detail-grid/.detail-panel/
  .meta-list`, applied to Catalog item, Knowledge, and CI detail.

### Per-tab design contract revision

Nav regrouped Operations / Automation Studio (separate) / ITSM /
Intelligence / Administration; Shell applies page patterns
(dashboard, table-drawer, split, config, studio) by route; login is
two-panel brand/trust + form; state taxonomy loading/empty/error/
success/info/warning/running/pending/unknown/stale/disabled/
unavailable (unknown never healthy). Full contract:
`docs/ui-design-contract.md`.


## Premium elevation (2026-12-08)
Navy→cyan rail gradient + active pill, radius 8/12/16, framed depth, gradient primary, workspace switcher chips, context panel, notifications centre, Overview exceptions/readings grid, Studio companion views. Supersedes hairline-only depth above where they conflict. Contrast AA both themes; reduced-motion/forced-colours covered.
