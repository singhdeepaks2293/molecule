# Molecule Renderer Components — API Reference

Shared UI layer for the Molecule Electron app (Phase B). **Wave 2 page
builders must use ONLY this documented API** — do not build one-off
buttons, inputs, dialogs, or tables in pages. All components are styled
from `../styles/tokens.css` and are readable in dark and light themes.

Import paths (from a page in `src/renderer/pages/`):

```tsx
import { Button, Card, PageHeader, Select, Tabs, Textarea, TextField } from "../components/primitives";
import { ConfirmDialog, Dialog, EmptyState, ErrorState, LoadingState, Skeleton } from "../components/feedback";
import { DataTable, Pagination, type Column, type TableFilter } from "../components/Table";
import { LogoMark, TopologyGraphic } from "../components/Logo";
import { useToast } from "../lib/toast";
import { useForm, useUnsavedChanges, required, email } from "../lib/forms";
```

Rules that apply everywhere: no auth/authz logic in React; the renderer
never touches the database or secrets; no fake data — empty states say so
honestly; design-preview mode (`VITE_DESIGN_PREVIEW=1`) is the only place
preview behaviour may appear. Validation helpers check format and
requiredness in the UI only — they never claim the backend accepted a
value. Bridge errors are surfaced verbatim (user-safe messages) via
`notify("error", …)` or `ErrorState details`.

---

## `components/primitives.tsx`

### `Button`

| Prop | Type | Default | Notes |
| --- | --- | --- | --- |
| `variant` | `"primary" \| "secondary" \| "danger" \| "ghost"` | `"secondary"` | |
| `loading` | `boolean` | `false` | Spinner + `aria-busy`, disables the button |
| … | `ButtonHTMLAttributes<HTMLButtonElement>` | | `disabled`, `onClick`, `type` (`"button"` default), `title` |

```tsx
<Button variant="primary" loading={saving} onClick={save}>Save</Button>
```

### `TextField`

Label + hint + inline error (`role="alert"`, `aria-invalid`,
`aria-describedby`). `required` renders a `*`. `allowShowHide` adds a
Show/Hide toggle for `type="password"`. All other props pass through to
`<input>`.

```tsx
<TextField id="username" label="Username" required value={v} onChange={e => setV(e.target.value)} error={err} hint="Lowercase letters only." />
```

### `Select`

Themed select (dark/light safe — native `<option>` colours included).
Same label/hint/error/required pattern as `TextField`.

| Prop | Type | Notes |
| --- | --- | --- |
| `id`, `label` | `string` | Required |
| `options` | `(string \| { value, label, disabled? })[]` | Ignored when `children` are given |
| `placeholder` | `string` | Disabled empty first option |
| `hint`, `error` | `string` | Hint text; error with `role="alert"` |
| `children` | `ReactNode` | Raw `<option>` elements (alternative to `options`) |
| … | `SelectHTMLAttributes` | `value`, `onChange`, `disabled`, `required` |

```tsx
<Select id="role" label="Initial role" value={role} onChange={e => setRole(e.target.value)} options={["Administrator", "Read-Only"]} />
```

### `Textarea`

Same label/hint/error pattern as `TextField`, for multi-line input.
`rows` defaults to `4`.

```tsx
<Textarea id="notes" label="Notes" hint="Optional." value={notes} onChange={e => setNotes(e.target.value)} />
```

### `SearchField`

Search input with a clear (✕) button that appears when there is text.

| Prop | Type | Notes |
| --- | --- | --- |
| `id`, `label`, `value` | `string` | `label` is visually hidden, used for a11y |
| `placeholder` | `string` | Defaults to `label` |
| `onChange` | `(value: string) => void` | Receives the raw string, not an event |
| `onClear` | `() => void` | Optional, fired after clearing |
| `disabled` | `boolean` | |

```tsx
<SearchField id="q" label="Search users" value={q} onChange={setQ} />
```

### `FilterSelect` / `FilterBar`

Filter controls. `FilterSelect` is a labelled select whose empty value
means "no filter". `FilterBar` groups them with an optional "Clear
filters" button (shown only when `hasActiveFilters` is true).

```tsx
<FilterBar hasActiveFilters={status !== ""} onClearAll={() => setStatus("")}>
  <FilterSelect id="status-filter" label="Status" value={status} onChange={setStatus} options={["active", "suspended"]} />
</FilterBar>
```

### `Card`

| Prop | Type | Notes |
| --- | --- | --- |
| `title` | `ReactNode` | Optional header |
| `actions` | `ReactNode` | Header-right buttons |
| `className` | `string` | Extra classes |
| `children` | `ReactNode` | Body |

```tsx
<Card title="Permission identifiers" actions={<Button>Export</Button>}>…</Card>
```

### `Badge` / `ServiceStateBadge`

`Badge` tone: `"ok" | "warning" | "danger" | "info" | "muted"` — always
text + icon, never colour alone. `ServiceStateBadge` maps a service state
string (`"running" | "stopped" | "degraded" | "unavailable" | other`) to a
tone + label ("Not configured" for anything else).

```tsx
<Badge tone="ok">Active</Badge>
<ServiceStateBadge state={health.state} />
```

### `Tabs`

Keyboard support: ←/→ (or ↑/↓) move between tabs, Home/End jump to the
ends; arrow keys both move focus and activate. Roving `tabindex`.

| Prop | Type | Notes |
| --- | --- | --- |
| `tabs` | `{ id: string; label: string }[]` | |
| `active` | `string` | Active tab id |
| `onChange` | `(id: string) => void` | |
| `ariaLabel` | `string` | Default `"Sections"` |

```tsx
<Tabs tabs={[{ id: "all", label: "All" }, { id: "mine", label: "Mine" }]} active={tab} onChange={setTab} />
```

### `ValidationSummary`

Shows a list of field errors; each entry is a button that moves focus
to the failing field. Renders nothing when `errors` is empty. Pair with
`useForm`'s `errorList` (see `lib/forms.ts`).

```tsx
<ValidationSummary errors={form.errorList} />
```

### `PageHeader`

| Prop | Type | Notes |
| --- | --- | --- |
| `title` | `string` | Page `<h1>` |
| `description` | `string` | Optional lede under the title |
| `actions` | `ReactNode` | Header-right buttons |

```tsx
<PageHeader title="Users" description="Local user accounts." actions={<Button variant="primary">New user</Button>} />
```

---

## `components/feedback.tsx`

### `Dialog`

Modal dialog. Esc closes; focus moves into the dialog on open, Tab is
trapped inside, and focus returns to the previously focused element on
close. Clicking the overlay closes; clicking inside does not.

| Prop | Type | Default | Notes |
| --- | --- | --- | --- |
| `title` | `string` | | `aria-label` |
| `onClose` | `() => void` | | Esc / overlay / ✕ |
| `actions` | `ReactNode` | | Footer buttons |
| `size` | `"default" \| "large"` | `"default"` | Large = 720px max-width |
| `children` | `ReactNode` | | Body |

```tsx
{dialogOpen && <Dialog title="New user" onClose={close} actions={<><Button onClick={close}>Cancel</Button><Button variant="primary">Create</Button></>}>…</Dialog>}
```

Do not nest dialogs.

### `ConfirmDialog`

Destructive-action confirmation built on `Dialog`. Render it
conditionally via `open` (it returns `null` when closed).

| Prop | Type | Default | Notes |
| --- | --- | --- | --- |
| `open` | `boolean` | | Required |
| `title` | `string` | | |
| `description` | `ReactNode` | | What will happen — be explicit |
| `confirmLabel` | `string` | | e.g. `"Delete user"` |
| `cancelLabel` | `string` | `"Cancel"` | |
| `onConfirm`, `onCancel` | `() => void` | | |
| `danger` | `boolean` | `true` | Danger styling on the confirm button |
| `requireTypedText` | `string` | | User must type this exact text to enable confirm |
| `typedTextLabel` | `string` | | Label for the typed-confirmation field |
| `loading` | `boolean` | `false` | Disables both buttons, spins the confirm button |

```tsx
<ConfirmDialog open={confirmOpen} title="Delete user?" description="This permanently deletes the user and their sessions." confirmLabel="Delete user" requireTypedText="DELETE" onConfirm={doDelete} onCancel={() => setConfirmOpen(false)} />
```

### `ToastList` / `ToastItem`

`ToastList` is rendered by `ToastProvider` (see `lib/toast.tsx`) — pages
do not render it directly. `ToastItem`: `{ id, kind: "success" | "info" |
"warning" | "error", message, action?: { label, onClick } }`. Error
toasts use `role="alert"`, others `role="status"`; all auto-dismiss.

### `Skeleton`

Placeholder lines while content loads. `lines` (default `3`), `label`
(default `"Loading"`).

```tsx
<Skeleton lines={4} label="Loading users" />
```

### `LoadingState`

Spinner + label (`label` default `"Loading…"`) with `role="status"`.

```tsx
<LoadingState label="Loading users…" />
```

### `EmptyState`

Honest empty state — never fake rows. `title: string`,
`description: ReactNode`, optional `action: ReactNode` (usually a
`Button`).

```tsx
<EmptyState title="No users yet" description="No user accounts have been created." action={<Button variant="primary">New user</Button>} />
```

### `ErrorState`

Error state with `role="alert"`. `title: string`,
`description: ReactNode`, optional `details: string` (technical detail,
e.g. a bridge error message, shown verbatim in monospace), optional
`onRetry: () => void` and `retryLabel` (default `"Try again"`).

```tsx
<ErrorState title="Could not load users" description={error} details={technicalDetail} onRetry={load} />
```

---

## `components/Table.tsx`

### `DataTable<T>`

Searchable, sortable, paginated table with a sticky header and
keyboard-focusable sortable headers (`aria-sort`). Never renders fake
rows: while `loading` it shows skeleton rows; with zero rows it shows
the honest empty state.

Existing props (unchanged): `columns`, `rows`, `rowKey`, `searchPlaceholder`
(default `"Search"`), `searchText`, `emptyTitle`, `emptyDescription`,
`emptyAction`, `pageSize` (default `10`).

New optional props:

| Prop | Type | Notes |
| --- | --- | --- |
| `filters` | `TableFilter<T>[]` | `{ key, label, options, getValue(row), allLabel? }` — rendered as filter selects; combine with search (AND) |
| `hideableColumns` | `string[]` | Column keys offered in the "Columns" toggle (in addition to `hideable: true` columns) |
| `defaultHiddenColumns` | `string[]` | Keys hidden on first render |
| `onColumnVisibilityChange` | `(hiddenKeys: string[]) => void` | |
| `selectable` | `boolean` | Adds a checkbox column |
| `selectedKeys` | `string[]` | Controlled selection (row keys) |
| `defaultSelectedKeys` | `string[]` | Uncontrolled initial selection |
| `onSelectionChange` | `(keys: string[]) => void` | |
| `selectionActions` | `ReactNode` | Contextual actions in the selection toolbar (shown when ≥1 row selected, with a count and Clear) |
| `loading` | `boolean` | Skeleton rows instead of data/empty state; search disabled |
| `onResultCountChange` | `(count: number) => void` | Fired when the filtered count changes |
| `resultCountLabel` | `(filtered, total) => string` | Overrides the toolbar count; default `"N results"` or `"N of M results"` when filtered |

The toolbar count always reflects the filtered rows. When a search or
filter is active and nothing matches, the table shows "No matching
results" with a "Clear search and filters" action instead of the generic
empty state. The header checkbox selects/deselects all rows on the
current page (indeterminate when partially selected). Selection is kept
across pages.

`Column<T>`: `{ key, header, render(row), sortable?, sortValue?(row),
hideable? }`. `hideable: true` lists the column in the "Columns" toggle.

```tsx
<DataTable<UserSummary>
  columns={columns}
  rows={rows}
  rowKey={r => r.username}
  searchPlaceholder="Search users"
  searchText={r => `${r.username} ${r.displayName}`}
  emptyTitle="No users yet"
  emptyDescription="No user accounts have been created."
  filters={[{ key: "status", label: "Status", options: ["active", "suspended"], getValue: r => r.status }]}
  selectable
  onSelectionChange={setSelected}
  selectionActions={<Button variant="danger" disabled>Suspend selected</Button>}
  loading={loading}
/>
```

### `Pagination`

Reusable pager (also used inside `DataTable`). `page` is 0-based.

```tsx
<Pagination page={page} pages={pageCount} onPageChange={setPage} />
```

---

## `components/Logo.tsx` (read-only — do not redesign)

`LogoMark({ size })` — the Molecule node-mark SVG.
`TopologyGraphic()` — static network-topology illustration for the login
left panel.

---

## `lib/toast.tsx`

`ToastProvider` wraps the app (already wired in `App.tsx`); `useToast()`
returns:

| Member | Signature | Notes |
| --- | --- | --- |
| `notify` | `(kind, message, options?) => void` | `kind`: `"success" \| "info" \| "warning" \| "error"` |
| `success` / `info` / `warning` / `error` | `(message, options?) => void` | Shorthand for `notify` |
| `dismiss` | `(id: number) => void` | Dismiss one toast early |
| `NotifyOptions` | `{ durationMs?, action?: { label, onClick } }` | Auto-dismiss defaults: 5000 ms, 8000 ms for errors; max 5 toasts |

Keep messages concise and actionable. Pass bridge error text through
verbatim — do not paraphrase an error into a success.

```tsx
const { notify } = useToast();
notify("error", "User management is unavailable — the Rust AAA engine is not installed yet");
notify("success", "Session revoked.", { action: { label: "View audit", onClick: () => navigate("/app/audit") } });
```

---

## `lib/forms.ts`

Validation presentation only — format/requiredness in the UI. Never
claims backend acceptance.

### Validators

Each is `(value: string) => string | undefined` (error message or
`undefined`). `minLength`, `maxLength`, `email`, and `matchesPattern`
**pass on empty values**, so optional fields can use them — pair with
`required` when the field must be filled in.

| Export | Signature | Notes |
| --- | --- | --- |
| `required` | `(message?) => Validator` | Fails on empty / whitespace-only |
| `minLength` | `(min, message?) => Validator` | |
| `maxLength` | `(max, message?) => Validator` | |
| `email` | `(message?) => Validator` | |
| `matchesPattern` | `(pattern, message) => Validator` | |
| `combineValidators` | `(...validators) => Validator` | First error wins |

```tsx
import { required, email, minLength, combineValidators } from "../lib/forms";
validators: { password: combineValidators(required(), minLength(12)) }
```

### `useForm<T extends Record<string, string>>(options)`

| Option | Type | Notes |
| --- | --- | --- |
| `initialValues` | `T` | Required |
| `fields` | `Partial<Record<keyof T, { label, id }>>` | Labels + DOM ids for the validation summary; defaults: label = field name, id = field name |
| `validators` | `Partial<Record<keyof T, Validator \| Validator[]>>` | |
| `validateOnBlur` | `boolean` | Default `true` |
| `onSubmit` | `(values: T) => void \| Promise<void>` | Only called after every validator passes |

Returns: `values`, `errors`, `touched`, `dirty` (any value differs from
initial), `isValid` (last validation run found no errors),
`isSubmitting`, `setValue(field, value)`, `setValues(partial)`,
`handleChange(field)`, `handleBlur(field)`, `handleSubmit(e?)`
(validates all, marks all touched, then calls `onSubmit`),
`validateField(field)`, `validateAll()`, `resetForm()`,
`fieldProps(field, { id? })` (spread onto `TextField`/`Select`/`Textarea`),
`errorList: ValidationErrorItem[]` (for `ValidationSummary`),
`focusField(field)`.

Validation timing: on blur (when `validateOnBlur`), on submit (all
fields), and live re-validation while typing once a field is touched or
already has an error.

```tsx
const form = useForm({
  initialValues: { username: "", email: "" },
  fields: { username: { label: "Username", id: "new-username" } },
  validators: { username: required(), email: email() },
  onSubmit: (values) => submitToBridge(values),
});
<form onSubmit={form.handleSubmit} noValidate>
  <ValidationSummary errors={form.errorList} />
  <TextField label="Username" required {...form.fieldProps("username")} />
  <TextField label="Email" type="email" {...form.fieldProps("email")} />
  <Button variant="primary" type="submit" loading={form.isSubmitting}>Create user</Button>
</form>
```

Enter submits the form (native `<form onSubmit>`); Esc closes dialogs
(`Dialog`/`ConfirmDialog` handle it).

### `useUnsavedChanges(isDirty: boolean)`

Dirty tracking + confirm-before-leave. Also registers a `beforeunload`
prompt while dirty. Returns `hasPendingNavigation`, `requestLeave(proceed)`
(runs `proceed` at once when clean, otherwise stores it and opens the
confirmation), `confirmLeave()`, `cancelLeave()`.

```tsx
const form = useForm({ initialValues: { name: "" } });
const unsaved = useUnsavedChanges(form.dirty);
<Button onClick={() => unsaved.requestLeave(() => navigate("/app/overview"))}>Back</Button>
<ConfirmDialog open={unsaved.hasPendingNavigation} title="Discard changes?"
  description="You have unsaved changes. Leaving will discard them."
  confirmLabel="Discard changes" onConfirm={unsaved.confirmLeave} onCancel={unsaved.cancelLeave} />
```
