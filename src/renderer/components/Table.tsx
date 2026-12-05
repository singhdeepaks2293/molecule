import { useEffect, useMemo, useState, type ReactNode } from "react";
import { EmptyState } from "./feedback";
import { Button, FilterBar, FilterSelect, SearchField } from "./primitives";

export interface Column<T> {
  key: string;
  header: string;
  render: (row: T) => ReactNode;
  sortable?: boolean;
  sortValue?: (row: T) => string | number;
  /** Listed in the column-visibility toggle. Defaults to false. */
  hideable?: boolean;
  /**
   * Extra class on the column's <th> and <td>. Use "col-id" for
   * identifier columns: mono type that never wraps mid-token
   * (audit L-5).
   */
  className?: string;
}

export interface TableFilter<T> {
  key: string;
  label: string;
  options: (string | { value: string; label: string })[];
  /** The row's value for this filter; compared against the option value. */
  getValue: (row: T) => string;
  /** Label for the "no filter" option (value ""). Defaults to "All". */
  allLabel?: string;
}

/* ---------- Pagination (reusable; also used by DataTable) ---------- */

export function Pagination({
  page,
  pages,
  onPageChange,
  disabled = false,
}: {
  /** Current page, 0-based. */
  page: number;
  pages: number;
  onPageChange: (page: number) => void;
  disabled?: boolean;
}) {
  return (
    <div className="pagination">
      <button
        type="button"
        disabled={disabled || page === 0}
        onClick={() => onPageChange(page - 1)}
        aria-label="Previous page"
      >
        Previous
      </button>
      <span aria-live="polite">
        Page {page + 1} of {pages}
      </span>
      <button
        type="button"
        disabled={disabled || page >= pages - 1}
        onClick={() => onPageChange(page + 1)}
        aria-label="Next page"
      >
        Next
      </button>
    </div>
  );
}

interface DataTableProps<T> {
  columns: Column<T>[];
  rows: T[];
  rowKey: (row: T) => string;
  searchPlaceholder?: string;
  searchText?: (row: T) => string;
  emptyTitle: string;
  emptyDescription: string;
  emptyAction?: ReactNode;
  pageSize?: number;
  /**
   * Column filters, rendered as selects above the table. They combine
   * with the search query (a row must match both).
   */
  filters?: TableFilter<T>[];
  /**
   * Column keys that may be hidden via the "Columns" toggle, in addition
   * to columns marked `hideable: true`.
   */
  hideableColumns?: string[];
  /** Column keys hidden on first render. */
  defaultHiddenColumns?: string[];
  onColumnVisibilityChange?: (hiddenKeys: string[]) => void;
  /** Show a checkbox column for row selection. */
  selectable?: boolean;
  /** Controlled selection (row keys). Omit for uncontrolled selection. */
  selectedKeys?: string[];
  defaultSelectedKeys?: string[];
  onSelectionChange?: (selectedKeys: string[]) => void;
  /** Contextual actions shown in the selection toolbar when rows are selected. */
  selectionActions?: ReactNode;
  /** While true, skeleton rows are shown instead of data or the empty state. */
  loading?: boolean;
  /** Called whenever the filtered row count changes. */
  onResultCountChange?: (count: number) => void;
  /** Custom result-count label. Receives (filteredCount, totalCount). */
  resultCountLabel?: (filteredCount: number, totalCount: number) => string;
}

/**
 * Searchable, sortable, paginated table (spec §22). Sticky header,
 * keyboard-focusable sortable headers with aria-sort, honest empty
 * state — no placeholder rows, ever. The toolbar count always reflects
 * the filtered row count (search + column filters).
 */
export function DataTable<T>({
  columns,
  rows,
  rowKey,
  searchPlaceholder = "Search",
  searchText,
  emptyTitle,
  emptyDescription,
  emptyAction,
  pageSize = 10,
  filters,
  hideableColumns,
  defaultHiddenColumns,
  onColumnVisibilityChange,
  selectable = false,
  selectedKeys,
  defaultSelectedKeys,
  onSelectionChange,
  selectionActions,
  loading = false,
  onResultCountChange,
  resultCountLabel,
}: DataTableProps<T>) {
  const [query, setQuery] = useState("");
  const [sortKey, setSortKey] = useState<string | null>(null);
  const [sortDir, setSortDir] = useState<1 | -1>(1);
  const [page, setPage] = useState(0);
  const [filterValues, setFilterValues] = useState<Record<string, string>>({});
  const [hidden, setHidden] = useState<Set<string>>(
    () => new Set(defaultHiddenColumns ?? []),
  );
  const [columnMenuOpen, setColumnMenuOpen] = useState(false);
  const [internalSelected, setInternalSelected] = useState<Set<string>>(
    () => new Set(defaultSelectedKeys ?? []),
  );

  const controlled = selectedKeys !== undefined;
  const selected = controlled ? new Set(selectedKeys) : internalSelected;

  const setSelected = (next: Set<string>) => {
    if (!controlled) setInternalSelected(next);
    onSelectionChange?.([...next]);
  };

  const hideableCols = useMemo(
    () =>
      columns.filter((c) => c.hideable || (hideableColumns ?? []).includes(c.key)),
    [columns, hideableColumns],
  );
  const visibleColumns = useMemo(
    () => columns.filter((c) => !hidden.has(c.key)),
    [columns, hidden],
  );

  const toggleHidden = (key: string) => {
    setHidden((prev) => {
      const next = new Set(prev);
      if (next.has(key)) next.delete(key);
      else next.add(key);
      onColumnVisibilityChange?.([...next]);
      return next;
    });
  };

  const filtered = useMemo(() => {
    const q = query.trim().toLowerCase();
    let out = rows;
    if (q && searchText) {
      out = out.filter((r) => searchText(r).toLowerCase().includes(q));
    }
    if (filters) {
      for (const f of filters) {
        const v = filterValues[f.key];
        if (v) out = out.filter((r) => f.getValue(r) === v);
      }
    }
    if (sortKey) {
      const col = columns.find((c) => c.key === sortKey);
      if (col?.sortValue) {
        const sv = col.sortValue;
        out = [...out].sort((a, b) => {
          const av = sv(a);
          const bv = sv(b);
          if (av < bv) return -1 * sortDir;
          if (av > bv) return 1 * sortDir;
          return 0;
        });
      }
    }
    return out;
  }, [rows, query, searchText, filters, filterValues, sortKey, sortDir, columns]);

  useEffect(() => {
    onResultCountChange?.(filtered.length);
  }, [filtered.length, onResultCountChange]);

  const pages = Math.max(1, Math.ceil(filtered.length / pageSize));
  const safePage = Math.min(page, pages - 1);
  const pageRows = filtered.slice(safePage * pageSize, safePage * pageSize + pageSize);

  const hasActiveFilters =
    query.trim() !== "" || Object.values(filterValues).some((v) => v !== "");
  const filtersActive = (filters ?? []).some((f) => filterValues[f.key]);

  const clearSearchAndFilters = () => {
    setQuery("");
    setFilterValues({});
    setPage(0);
  };

  const onSort = (col: Column<T>) => {
    if (!col.sortable || !col.sortValue) return;
    if (sortKey === col.key) {
      setSortDir((d) => (d === 1 ? -1 : 1));
    } else {
      setSortKey(col.key);
      setSortDir(1);
    }
  };

  const toggleRow = (key: string) => {
    const next = new Set(selected);
    if (next.has(key)) next.delete(key);
    else next.add(key);
    setSelected(next);
  };

  const pageKeys = pageRows.map((r) => rowKey(r));
  const pageSelectedCount = pageKeys.filter((k) => selected.has(k)).length;
  const allPageSelected = pageRows.length > 0 && pageSelectedCount === pageRows.length;

  const togglePage = () => {
    const next = new Set(selected);
    if (allPageSelected) {
      pageKeys.forEach((k) => next.delete(k));
    } else {
      pageKeys.forEach((k) => next.add(k));
    }
    setSelected(next);
  };

  const countLabel =
    resultCountLabel?.(filtered.length, rows.length) ??
    (filtered.length === rows.length
      ? `${rows.length} result${rows.length === 1 ? "" : "s"}`
      : `${filtered.length} of ${rows.length} results`);

  const skeletonRows = Math.min(pageSize, 5);

  return (
    <div className="table-wrap">
      <div className="table-toolbar">
        <SearchField
          id="table-search"
          label={searchPlaceholder}
          placeholder={searchPlaceholder}
          value={query}
          disabled={loading}
          onChange={(v) => {
            setQuery(v);
            setPage(0);
          }}
        />
        {hideableCols.length > 0 ? (
          <div className="column-menu">
            <Button
              aria-expanded={columnMenuOpen}
              aria-controls="table-column-menu"
              onClick={() => setColumnMenuOpen((o) => !o)}
            >
              Columns
            </Button>
            {columnMenuOpen ? (
              <div
                id="table-column-menu"
                className="column-menu-panel"
                role="group"
                aria-label="Toggle columns"
                onKeyDown={(e) => {
                  if (e.key === "Escape") setColumnMenuOpen(false);
                }}
              >
                {hideableCols.map((c) => (
                  <label key={c.key} className="column-menu-item">
                    <input
                      type="checkbox"
                      checked={!hidden.has(c.key)}
                      onChange={() => toggleHidden(c.key)}
                    />
                    {c.header}
                  </label>
                ))}
              </div>
            ) : null}
          </div>
        ) : null}
        <span className="table-count" aria-live="polite">
          {loading ? "Loading…" : countLabel}
        </span>
      </div>
      {filters && filters.length > 0 ? (
        <FilterBar
          onClearAll={filtersActive || query.trim() !== "" ? clearSearchAndFilters : undefined}
          hasActiveFilters={hasActiveFilters}
        >
          {filters.map((f) => (
            <FilterSelect
              key={f.key}
              id={`table-filter-${f.key}`}
              label={f.label}
              value={filterValues[f.key] ?? ""}
              allLabel={f.allLabel}
              options={f.options}
              onChange={(v) => {
                setFilterValues((prev) => ({ ...prev, [f.key]: v }));
                setPage(0);
              }}
            />
          ))}
        </FilterBar>
      ) : null}
      {selectable && selected.size > 0 ? (
        <div className="selection-toolbar" role="status">
          <span>
            {selected.size} selected
          </span>
          {selectionActions}
          <Button variant="ghost" onClick={() => setSelected(new Set())}>
            Clear
          </Button>
        </div>
      ) : null}
      {loading ? (
        <div className="table-scroll">
          <table className="data-table" aria-label="Loading table">
            <thead>
              <tr>
                {selectable ? <th scope="col" className="col-select" /> : null}
                {visibleColumns.map((col) => (
                  <th key={col.key} scope="col">
                    {col.header}
                  </th>
                ))}
              </tr>
            </thead>
            <tbody>
              {Array.from({ length: skeletonRows }, (_, i) => (
                <tr key={i} className="table-skeleton-row">
                  {selectable ? <td className="col-select" /> : null}
                  {visibleColumns.map((col) => (
                    <td key={col.key}>
                      <div className="skeleton-line" aria-hidden="true" />
                    </td>
                  ))}
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      ) : pageRows.length === 0 ? (
        hasActiveFilters ? (
          <EmptyState
            title="No matching results"
            description="No rows match the current search or filters."
            action={<Button onClick={clearSearchAndFilters}>Clear search and filters</Button>}
          />
        ) : (
          <EmptyState title={emptyTitle} description={emptyDescription} action={emptyAction} />
        )
      ) : visibleColumns.length === 0 ? (
        <EmptyState
          title="All columns are hidden"
          description="Use the Columns button above to show at least one column."
        />
      ) : (
        <>
          <div className="table-scroll">
            <table className="data-table">
              <thead>
                <tr>
                  {selectable ? (
                    <th scope="col" className="col-select">
                      <input
                        type="checkbox"
                        ref={(el) => {
                          if (el) {
                            el.indeterminate =
                              pageSelectedCount > 0 && !allPageSelected;
                          }
                        }}
                        checked={allPageSelected}
                        onChange={togglePage}
                        aria-label="Select all rows on this page"
                      />
                    </th>
                  ) : null}
                  {visibleColumns.map((col) => (
                    <th
                      key={col.key}
                      scope="col"
                      className={col.className}
                      aria-sort={
                        col.sortable
                          ? sortKey === col.key
                            ? sortDir === 1
                              ? "ascending"
                              : "descending"
                            : "none"
                          : undefined
                      }
                    >
                      {col.sortable ? (
                        <button type="button" onClick={() => onSort(col)}>
                          {col.header}
                          {sortKey === col.key ? (
                            <svg
                              width="10"
                              height="10"
                              viewBox="0 0 10 10"
                              aria-hidden="true"
                              focusable="false"
                              style={{
                                display: "inline-block",
                                verticalAlign: "middle",
                                marginLeft: 4,
                                transform:
                                  sortDir === 1 ? undefined : "rotate(180deg)",
                              }}
                            >
                              <path d="M5 1.5L9 8H1L5 1.5z" fill="currentColor" />
                            </svg>
                          ) : (
                            ""
                          )}
                        </button>
                      ) : (
                        col.header
                      )}
                    </th>
                  ))}
                </tr>
              </thead>
              <tbody>
                {pageRows.map((row) => (
                  <tr key={rowKey(row)}>
                    {selectable ? (
                      <td className="col-select">
                        <input
                          type="checkbox"
                          checked={selected.has(rowKey(row))}
                          onChange={() => toggleRow(rowKey(row))}
                          aria-label={`Select row ${rowKey(row)}`}
                        />
                      </td>
                    ) : null}
                    {visibleColumns.map((col) => (
                      <td key={col.key} className={col.className}>{col.render(row)}</td>
                    ))}
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
          <Pagination page={safePage} pages={pages} onPageChange={setPage} />
        </>
      )}
    </div>
  );
}
