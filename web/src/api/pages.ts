// The paged list envelope every `/api` list answers (#64, `docs/lists.md`): one page, plus the
// total number of matching rows. A list view reads one page (`readPage`); a cache or a picker that
// needs every row pages through with the largest page (`readAll`).
import { api } from "./client";
import type { ReadOpts } from "./client";

export interface Page<T> {
  items: T[];
  /** Every row matching the filter that the caller may read. */
  total: number;
  offset: number;
  limit: number;
}

/** A list's query parameters; a key repeats per value (`tag=a&tag=b`). */
export type ListParams = Record<string, string | readonly string[] | undefined>;

/** The server's page size when `limit` is left out, and its cap. */
export const DEFAULT_LIMIT = 50;
export const MAX_LIMIT = 500;

/** `path` with `params` appended (empty values left out). */
export function withParams(path: string, params: ListParams): string {
  const sp = new URLSearchParams();
  for (const [k, v] of Object.entries(params)) {
    for (const x of typeof v === "string" ? [v] : (v ?? [])) if (x !== "") sp.append(k, x);
  }
  const s = sp.toString();
  if (!s) return path;
  return `${path}${path.includes("?") ? "&" : "?"}${s}`;
}

export function readPage<T>(path: string, params: ListParams = {}, opts?: ReadOpts): Promise<Page<T>> {
  return api.get<Page<T>>(withParams(path, params), opts);
}

/** Every row: pages of `MAX_LIMIT` until `offset + items.length >= total` (or an empty page). */
export async function readAll<T>(path: string, params: ListParams = {}, opts?: ReadOpts): Promise<T[]> {
  const out: T[] = [];
  for (;;) {
    const page = await readPage<T>(path, { ...params, offset: String(out.length), limit: String(MAX_LIMIT) }, opts);
    out.push(...page.items);
    if (page.items.length === 0 || out.length >= page.total) return out;
  }
}

/** The two reads of one list route: `list` (every row, for caches) and `page` (one page). */
export function listing<T>(path: string, fixed: ListParams = {}) {
  return {
    list: (opts?: ReadOpts): Promise<T[]> => readAll<T>(path, fixed, opts),
    page: (params: ListParams, opts?: ReadOpts): Promise<Page<T>> => readPage<T>(path, { ...params, ...fixed }, opts),
  };
}
