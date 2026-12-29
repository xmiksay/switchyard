// Client-side list filtering (#53): a text search plus facets, over rows the list already holds
// (no API query params). Within a facet the selected values are alternatives (OR); facets and the
// text combine with AND. A facet's counts are disjunctive — each value counts the rows that match
// the text and every *other* facet — so picking one value never zeroes its siblings.

export interface FacetDef<T> {
  /** The URL query key (`tag`, `scope`, …). */
  key: string;
  label: string;
  /** The values a row carries for this facet; several for a multi-valued field (tags). */
  values: (row: T) => readonly string[];
  /** How a value reads; the value itself when absent. */
  valueLabel?: (value: string) => string;
  /** Values are tag slugs: the filter UI draws them as tag chips. */
  tags?: boolean;
}

export interface FilterState {
  /** The free text; whitespace-separated terms must all occur (case-insensitive). */
  q: string;
  /** facet key → selected values. */
  selected: Record<string, readonly string[]>;
}

export interface FacetOption {
  value: string;
  label: string;
  count: number;
  selected: boolean;
}

export interface FacetView {
  key: string;
  label: string;
  tags: boolean;
  options: FacetOption[];
}

/** The terms of a search text, lower-cased. */
export function terms(q: string): string[] {
  return q.toLowerCase().split(/\s+/).filter(Boolean);
}

function matchesText(haystack: readonly string[], ts: readonly string[]): boolean {
  if (ts.length === 0) return true;
  const hay = haystack.join("\u0000").toLowerCase();
  return ts.every((t) => hay.includes(t));
}

function matchesFacet<T>(row: T, def: FacetDef<T>, chosen: readonly string[] | undefined): boolean {
  if (!chosen || chosen.length === 0) return true;
  const vals = def.values(row);
  return chosen.some((c) => vals.includes(c));
}

/** Does `row` pass the text and every facet, except `skip` (for that facet's own counts)? */
function passes<T>(row: T, text: (row: T) => readonly string[], defs: readonly FacetDef<T>[], state: FilterState, ts: string[], skip?: string): boolean {
  if (!matchesText(text(row), ts)) return false;
  return defs.every((d) => d.key === skip || matchesFacet(row, d, state.selected[d.key]));
}

export function applyFilter<T>(rows: readonly T[], text: (row: T) => readonly string[], defs: readonly FacetDef<T>[], state: FilterState): T[] {
  const ts = terms(state.q);
  return rows.filter((r) => passes(r, text, defs, state, ts));
}

/**
 * Every facet with its values and disjunctive counts. A value is listed when any row carries it
 * or it is selected (a selected value that no longer occurs stays visible, so it can be cleared).
 * Sorted by count, then label.
 */
export function facetViews<T>(rows: readonly T[], text: (row: T) => readonly string[], defs: readonly FacetDef<T>[], state: FilterState): FacetView[] {
  const ts = terms(state.q);
  return defs.map((def) => {
    const chosen = state.selected[def.key] ?? [];
    const counts = new Map<string, number>();
    for (const v of chosen) counts.set(v, 0);
    for (const row of rows) {
      const vals = new Set(def.values(row));
      const ok = passes(row, text, defs, state, ts, def.key);
      for (const v of vals) counts.set(v, (counts.get(v) ?? 0) + (ok ? 1 : 0));
    }
    const label = def.valueLabel ?? ((v: string) => v);
    const options = [...counts.entries()]
      .map(([value, count]) => ({ value, label: label(value), count, selected: chosen.includes(value) }))
      .sort((a, b) => b.count - a.count || a.label.localeCompare(b.label));
    return { key: def.key, label: def.label, tags: def.tags ?? false, options };
  });
}

/** Rows above this many — or a facet with more values than `MANY_VALUES` — get the faceted
 * panel with counts; a short list shows its filters as one row of chips. */
export const MANY_ROWS = 12;
export const MANY_VALUES = 8;

export function wantsFacets(rowCount: number, facets: readonly FacetView[]): boolean {
  return rowCount > MANY_ROWS || facets.some((f) => f.options.length > MANY_VALUES);
}

/** Toggle `value` in facet `key`, returning a new selection. */
export function toggled(selected: FilterState["selected"], key: string, value: string): FilterState["selected"] {
  const cur = selected[key] ?? [];
  const next = cur.includes(value) ? cur.filter((v) => v !== value) : [...cur, value];
  return { ...selected, [key]: next };
}

/** True when anything narrows the list. */
export function isActive(state: FilterState): boolean {
  return terms(state.q).length > 0 || Object.values(state.selected).some((v) => v.length > 0);
}

// --- URL query (the composable's half, kept pure for tests) -----------------------------------

export type QueryValue = string | null | (string | null)[] | undefined;
export type Query = Record<string, QueryValue>;

function asList(v: QueryValue): string[] {
  if (v == null) return [];
  return (Array.isArray(v) ? v : [v]).filter((x): x is string => typeof x === "string" && x !== "");
}

/** Reads the state from a route query: `{prefix}q` is the text, `{prefix}{facet key}` repeats per
 * selected value (`?tag=a&tag=b`). Keys of other facets or other prefixes are ignored. */
export function fromQuery(query: Query, keys: readonly string[], prefix = ""): FilterState {
  const selected: Record<string, string[]> = {};
  for (const k of keys) {
    const vals = asList(query[prefix + k]);
    if (vals.length) selected[k] = vals;
  }
  return { q: asList(query[`${prefix}q`])[0] ?? "", selected };
}

/** `query` with this filter's keys replaced by `state`; every other key is kept as it was. */
export function toQuery(query: Query, keys: readonly string[], state: FilterState, prefix = ""): Query {
  const next: Query = { ...query };
  delete next[`${prefix}q`];
  for (const k of keys) delete next[prefix + k];
  if (state.q.trim()) next[`${prefix}q`] = state.q;
  for (const k of keys) {
    const vals = state.selected[k] ?? [];
    if (vals.length === 1) next[prefix + k] = vals[0];
    else if (vals.length > 1) next[prefix + k] = [...vals];
  }
  return next;
}
