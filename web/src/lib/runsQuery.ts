// The run log's server-side filter in the route query (#53): `?endpoint=&status=&offset=`, so a
// filtered page of runs is a shareable link and back/forward re-apply it. Every change is a
// discrete choice (a select, a page button) and so a `router.push`, as in `useListFilter`; a key
// at its default is left out. Unknown or malformed values read as the default.
import type { RunStatus } from "@/api";
import type { Query, QueryValue } from "./listFilter";
import { listEnum } from "./listMeta";

/** The run statuses the list filters by (its contract, `lib/listMeta`). */
export const RUN_STATUSES = (listEnum("runs", "status") ?? []) as readonly RunStatus[];

export interface RunsFilter {
  endpoint: string;
  status: RunStatus | "";
  offset: number;
}

function first(v: QueryValue): string {
  const x = Array.isArray(v) ? v[0] : v;
  return typeof x === "string" ? x : "";
}

export function runsFilterFromQuery(query: Query): RunsFilter {
  const status = first(query.status);
  const offset = Number(first(query.offset));
  return {
    endpoint: first(query.endpoint),
    status: (RUN_STATUSES as readonly string[]).includes(status) ? (status as RunStatus) : "",
    offset: Number.isInteger(offset) && offset > 0 ? offset : 0,
  };
}

/** `query` with the run filter's keys replaced by `f`; every other key is kept. */
export function runsQuery(query: Query, f: RunsFilter): Query {
  const next: Query = { ...query };
  delete next.endpoint;
  delete next.status;
  delete next.offset;
  if (f.endpoint) next.endpoint = f.endpoint;
  if (f.status) next.status = f.status;
  if (f.offset > 0) next.offset = String(f.offset);
  return next;
}
