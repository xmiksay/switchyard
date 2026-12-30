// A list's sort in the route query (#64): `sort` and `order`, each left out at the list's default
// (`docs/lists.md` names every list's sort fields and default). A malformed value reads as the
// default; a new sort or order starts at the first page.
import type { Query } from "./listFilter";

export type SortOrder = "asc" | "desc";

export interface SortSpec<S extends string> {
  sorts: readonly S[];
  sort: S;
  order: SortOrder;
}

export interface Sorting<S extends string> {
  sort: S;
  order: SortOrder;
  /** What the request adds: `sort`/`order` only where they differ from the default. */
  params: Record<string, string>;
}

function first(v: unknown): string {
  const x = Array.isArray(v) ? v[0] : v;
  return typeof x === "string" ? x : "";
}

export function sortFromQuery<S extends string>(query: Record<string, unknown>, spec: SortSpec<S>): Sorting<S> {
  const raw = first(query.sort);
  const sort = (spec.sorts as readonly string[]).includes(raw) ? (raw as S) : spec.sort;
  const o = first(query.order);
  const order: SortOrder = o === "asc" || o === "desc" ? o : spec.order;
  const params: Record<string, string> = {};
  if (sort !== spec.sort) params.sort = sort;
  if (order !== spec.order) params.order = order;
  return { sort, order, params };
}

/** `query` showing `next`, defaults left out and the offset dropped; other keys kept. */
export function sortQuery<S extends string>(query: Query, next: { sort: S; order: SortOrder }, spec: SortSpec<S>): Query {
  const q: Query = { ...query };
  for (const k of ["sort", "order", "offset"]) delete q[k];
  if (next.sort !== spec.sort) q.sort = next.sort;
  if (next.order !== spec.order) q.order = next.order;
  return q;
}
