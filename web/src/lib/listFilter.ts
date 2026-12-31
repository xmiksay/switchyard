// A list's filter (#53, #64): a text search plus facets, its state in the route query. The server
// filters, counts and pages every list (`docs/lists.md`), so the URL query of a list is its request
// — same keys, a prefix stripped. Within a facet the selected values are alternatives (OR), facets
// and the text combine with AND; `tag_mode=all` makes the tags all required. A facet offers fixed
// values (an enum of the list's contract, the tag store's tags) or, open-valued, the values the
// server counts across the whole list (#80, `useListFilter`), each with its count.
// `applyFilter` is the client-side half, for the one list the server does not page (`/api/expiring`).
import { DEFAULT_LIMIT, MAX_LIMIT, type FacetCount, type ListParams } from "@/api/pages";

export interface FacetDef<T> {
  /** The URL query key and the server's parameter (`tag`, `scope`, …). */
  key: string;
  label: string;
  /** Values always offered: an enum, the tag store's slugs. */
  options?: () => readonly string[];
  /** Open-valued on the server: its values come from the facet route (#80), not the rows. */
  open?: boolean;
  /** The values a row carries: for a client-side list, offered from the rows and what it matches. */
  values?: (row: T) => readonly string[];
  /** How a value reads; the value itself when absent. */
  valueLabel?: (value: string) => string;
  /** Values are tag slugs: the filter UI draws them as tag chips and offers `tag_mode`. */
  tags?: boolean;
}

/** `any`: a row carrying one of the selected tags (the default); `all`: every one. */
export type TagMode = "any" | "all";

export interface FilterState {
  /** The free text; whitespace-separated terms must all occur (case-insensitive). */
  q: string;
  /** facet key → selected values. */
  selected: Record<string, readonly string[]>;
  tagMode: TagMode;
}

export interface PageState {
  offset: number;
  limit: number;
}

export interface FacetOption {
  value: string;
  label: string;
  selected: boolean;
  /** An open facet's value: how many rows of the list (under the other filters) carry it. */
  count?: number;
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

/** Client-side: the rows passing the text and every facet (tag mode included). */
export function applyFilter<T>(rows: readonly T[], text: (row: T) => readonly string[], defs: readonly FacetDef<T>[], state: FilterState): T[] {
  const ts = terms(state.q);
  return rows.filter((row) => {
    const hay = text(row).join("\u0000").toLowerCase();
    if (!ts.every((t) => hay.includes(t))) return false;
    return defs.every((d) => {
      const chosen = state.selected[d.key] ?? [];
      if (chosen.length === 0) return true;
      const vals = d.values?.(row) ?? [];
      const all = d.tags && state.tagMode === "all";
      return all ? chosen.every((c) => vals.includes(c)) : chosen.some((c) => vals.includes(c));
    });
  });
}

/** Every facet with the values it offers: its fixed ones in their order — an open facet's, the
 * server's (`open[key]`, most frequent first, with counts) — then those the rows carry and the
 * selected ones (a selected value stays, so it can be cleared), by label. */
export function facetViews<T>(
  defs: readonly FacetDef<T>[],
  rows: readonly T[],
  state: FilterState,
  open: Readonly<Record<string, readonly FacetCount[]>> = {},
): FacetView[] {
  return defs.map((def) => {
    const chosen = state.selected[def.key] ?? [];
    const counted = def.open ? (open[def.key] ?? []) : [];
    const counts = new Map(counted.map((c) => [c.value, c.count]));
    const fixed = def.open ? counted.map((c) => c.value) : (def.options?.() ?? []);
    const label = def.valueLabel ?? ((v: string) => v);
    const extra = new Set<string>();
    for (const row of rows) for (const v of def.values?.(row) ?? []) extra.add(v);
    for (const v of chosen) extra.add(v);
    for (const v of fixed) extra.delete(v);
    const rest = [...extra].sort((a, b) => label(a).localeCompare(label(b)));
    const options = [...fixed, ...rest].map((value) => ({ value, label: label(value), selected: chosen.includes(value), count: counts.get(value) }));
    return { key: def.key, label: def.label, tags: def.tags ?? false, options };
  });
}

/** A small list — its unfiltered total fits one page and is at most this many rows — shows its
 * facet values directly as one row of chips (#53's decision, #80); a longer one, or one whose
 * unfiltered total is not known, the faceted panel. */
export const SMALL_LIST = 20;

export function wantsFacets(unfiltered: number | null, limit: number): boolean {
  return unfiltered === null || unfiltered > Math.min(SMALL_LIST, limit);
}

/** Toggle `value` in facet `key`, returning a new selection. */
export function toggled(selected: FilterState["selected"], key: string, value: string): FilterState["selected"] {
  const cur = selected[key] ?? [];
  const next = cur.includes(value) ? cur.filter((v) => v !== value) : [...cur, value];
  return { ...selected, [key]: next };
}

/** True when anything narrows the list (the tag mode alone does not). */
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

/** A whole number from the query, or `fallback` when missing or malformed. */
function count(v: QueryValue, fallback: number, min: number, max: number): number {
  const n = Number(asList(v)[0]);
  return Number.isInteger(n) && n >= min && n <= max ? n : fallback;
}

/** Reads the filter from a route query: `{prefix}q` is the text, `{prefix}{facet key}` repeats per
 * selected value (`?tag=a&tag=b`), `{prefix}tag_mode=all` when the list has a `tag` facet. Keys
 * of other facets or prefixes are ignored; a malformed value reads as the default. */
export function fromQuery(query: Query, keys: readonly string[], prefix = ""): FilterState {
  const selected: Record<string, string[]> = {};
  for (const k of keys) {
    const vals = asList(query[prefix + k]);
    if (vals.length) selected[k] = vals;
  }
  const all = keys.includes("tag") && asList(query[`${prefix}tag_mode`])[0] === "all";
  return { q: asList(query[`${prefix}q`])[0] ?? "", selected, tagMode: all ? "all" : "any" };
}

/** The page from a route query: `{prefix}offset` and `{prefix}limit`, each left out at its
 * default (0, `DEFAULT_LIMIT`); a malformed value reads as the default. */
export function pageFromQuery(query: Query, prefix = ""): PageState {
  return {
    offset: count(query[`${prefix}offset`], 0, 0, Number.MAX_SAFE_INTEGER),
    limit: count(query[`${prefix}limit`], DEFAULT_LIMIT, 1, MAX_LIMIT),
  };
}

/** `query` with this filter's keys replaced by `state` and its offset dropped (a filter change
 * starts at the first page); every other key is kept as it was. */
export function toQuery(query: Query, keys: readonly string[], state: FilterState, prefix = ""): Query {
  const next: Query = { ...query };
  for (const k of ["q", "tag_mode", "offset", ...keys]) delete next[prefix + k];
  if (state.q.trim()) next[`${prefix}q`] = state.q;
  for (const k of keys) {
    const vals = state.selected[k] ?? [];
    if (vals.length === 1) next[prefix + k] = vals[0];
    else if (vals.length > 1) next[prefix + k] = [...vals];
  }
  if (keys.includes("tag") && state.tagMode === "all") next[`${prefix}tag_mode`] = "all";
  return next;
}

/** `query` showing the page at `offset` (left out at 0). */
export function withOffset(query: Query, offset: number, prefix = ""): Query {
  const next: Query = { ...query };
  delete next[`${prefix}offset`];
  if (offset > 0) next[`${prefix}offset`] = String(offset);
  return next;
}

/** The server request of a filter: the same keys without the prefix, only those the list takes
 * (anything else is a `400`), defaults left out. */
export function toParams(keys: readonly string[], state: FilterState, page: PageState): ListParams {
  const params: ListParams = {};
  const q = state.q.trim();
  if (q) params.q = q;
  for (const k of keys) {
    const vals = state.selected[k] ?? [];
    if (vals.length) params[k] = [...vals];
  }
  if (state.tagMode === "all" && (state.selected.tag?.length ?? 0) > 0) params.tag_mode = "all";
  if (page.offset > 0) params.offset = String(page.offset);
  if (page.limit !== DEFAULT_LIMIT) params.limit = String(page.limit);
  return params;
}

function without(params: ListParams, keys: readonly string[]): ListParams {
  const out: ListParams = { ...params };
  for (const k of keys) delete out[k];
  return out;
}

/** An open facet's request (#80): the list's own, without the facet's own filter (so it offers
 * the alternatives), the window and the sort, which the server ignores — so paging or sorting
 * never asks again. */
export function facetParams(params: ListParams, key: string): ListParams {
  return without(params, [key, ...(key === "tag" ? ["tag_mode"] : []), "offset", "limit", "sort", "order"]);
}

/** Whether a new request differs from the old one only by its search text (the offset aside: a
 * new search starts at the first page) — such a change waits for the typing to pause. */
export function onlyTextChanged(next: ListParams, prev: ListParams): boolean {
  const rest = (p: ListParams) => JSON.stringify(without(p, ["q", "offset"]));
  return next.q !== prev.q && rest(next) === rest(prev);
}
