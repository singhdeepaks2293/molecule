import { useEffect, useState, type FormEvent } from "react";
import { Badge, Button } from "./primitives";
import { getApi } from "../lib/api";
import { navigate } from "../lib/router";

/**
 * Global search box in the shell header (ITSM Step 6, UI/UX spec §2.1
 * "Intelligence & Search" — one search box for the whole app).
 *
 * DESIGN DECISION (recorded): plain submit-on-Enter box, NO
 * as-you-type suggestions. Typing never fires a search per keystroke
 * against the engine — a query runs only when the user submits
 * (Enter or the Search button), which navigates to /app/search with
 * the query applied. This keeps the engine load to one call per
 * submitted query and needs no debounce timer.
 *
 * The box labels the active provider (FTS5 / Elasticsearch) from
 * `search.status`, re-read on mount, every 15s, and on window
 * focus / tab re-show, and shows a degraded badge
 * when the status reports the index degraded (ES down — the D-10
 * notice) or behind (lag > 0). If that read fails (engine down, or
 * the caller may not read status) the box shows no badge — the
 * results page is the source of truth for provider/lag.
 *
 * Privacy: the typed text is a query string only. It is never stored,
 * never logged, and is sent nowhere except the engine search call
 * the results page makes after navigation. No search history is built
 * in this step.
 */
export function GlobalSearchBox({ currentQuery }: { currentQuery: string }) {
  const [draft, setDraft] = useState(currentQuery);
  const [provider, setProvider] = useState<string | null>(null);
  const [lag, setLag] = useState(0);
  const [degraded, setDegraded] = useState(false);
  const [degradationNotice, setDegradationNotice] = useState<string | null>(null);

  // Follow the query in the URL (e.g. after navigating to results).
  useEffect(() => {
    setDraft(currentQuery);
  }, [currentQuery]);

  useEffect(() => {
    let cancelled = false;
    const refresh = () => {
      void getApi()
        .getSearchStatus()
        .then((res) => {
          if (cancelled || !res.ok) return;
          setProvider(
            res.data.provider === "fts5"
              ? "FTS5"
              : res.data.provider === "elasticsearch"
                ? "Elasticsearch"
                : res.data.provider,
          );
          // Always overwrite (incl. lag 0 / degraded false) so a
          // recovered index clears the badge without a remount.
          setLag(res.data.lag);
          setDegraded(res.data.degraded === true);
          setDegradationNotice(res.data.degradationNotice ?? null);
        })
        .catch(() => {
          // Keep last-known badge on a failed read; results page reports it.
        });
    };
    refresh();
    const timer = window.setInterval(refresh, 15_000);
    const onVisible = () => { if (document.visibilityState === "visible") refresh(); };
    window.addEventListener("focus", refresh);
    document.addEventListener("visibilitychange", onVisible);
    return () => {
      cancelled = true;
      window.clearInterval(timer);
      window.removeEventListener("focus", refresh);
      document.removeEventListener("visibilitychange", onVisible);
    };
  }, []);

  const submit = (e: FormEvent) => {
    e.preventDefault();
    const query = draft.trim();
    if (!query) {
      navigate("/app/search");
      return;
    }
    navigate(`/app/search?q=${encodeURIComponent(query)}`);
  };

  // Step 11: the D-10 degraded signal (ES down) is the degraded
  // badge; lag > 0 is the behind signal. The notice text is the
  // engine's verbatim D-10 notice when present.
  const showDegraded = degraded || lag > 0;

  return (
    <form
      className="topbar-search"
      role="search"
      aria-label="Global search"
      onSubmit={submit}
    >
      <label className="topbar-search-label" htmlFor="global-search-input">
        Search
      </label>
      <input
        id="global-search-input"
        className="field-input topbar-search-input"
        type="search"
        value={draft}
        onChange={(e) => setDraft(e.target.value)}
        placeholder="Search…"
        autoComplete="off"
        aria-label="Search all records"
      />
      {provider ? (
        <span className="topbar-search-provider" title={`Search provider: ${provider}`}>
          <Badge tone={showDegraded ? "warning" : "muted"}>{provider}</Badge>
        </span>
      ) : null}
      {provider && showDegraded ? (
        <span
          className="topbar-search-degraded"
          title={
            degradationNotice ??
            `Search index is ${lag} event${lag === 1 ? "" : "s"} behind — results may be slightly stale`
          }
        >
          <Badge tone="warning">
            Degraded{degraded ? "" : lag > 0 ? ` — ${lag} behind` : ""}
          </Badge>
        </span>
      ) : null}
      <Button type="submit" variant="primary">
        Search
      </Button>
    </form>
  );
}
