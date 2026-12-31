// `GET /api/runs` (filtered, paged), `GET /api/facets/runs/{field}`, `GET /api/runs/{id}` and `POST /api/runs/{id}/cancel` —
// mirrors `src/server/api/runs.rs`.
import { api } from "./client";
import type { ReadOpts } from "./client";
import { readFacet, readPage, type FacetValues, type ListParams, type Page } from "./pages";
import type { RunDetailView, RunOutputLine, RunSummaryView } from "./types_runs";

export const runsApi = {
  /** One page of the run log (`endpoint`, `status`, `outcome` repeat; `offset`/`limit`). */
  page: (params: ListParams = {}, opts?: ReadOpts): Promise<Page<RunSummaryView>> => readPage("/api/runs", params, opts),
  /** An open facet's values over the run log (`endpoint`, #80): runs of a deleted endpoint too. */
  facet: (field: string, params: ListParams = {}, opts?: ReadOpts): Promise<FacetValues> => readFacet("runs", field, params, opts),
  get: (id: string): Promise<RunDetailView> => api.get(`/api/runs/${encodeURIComponent(id)}`),
  /** A run's live output after `afterSeq` (Fáze 6), one page of at most `limit` lines (server
   * default 1000, cap 5000); `streams` keeps only those (Fáze 8). */
  output: (id: string, afterSeq = 0, streams?: string[], limit?: number): Promise<RunOutputLine[]> =>
    api.get(
      `/api/runs/${encodeURIComponent(id)}/output?after_seq=${afterSeq}` +
        (streams?.length ? `&stream=${streams.map(encodeURIComponent).join(",")}` : "") +
        (limit ? `&limit=${limit}` : ""),
    ),
  /** Stops the run's tree (its initiator or an admin). */
  cancel: (id: string): Promise<void> => api.post(`/api/runs/${encodeURIComponent(id)}/cancel`, {}),
};
