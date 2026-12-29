// `GET /api/runs` (filtered, paged), `GET /api/runs/{id}` and `POST /api/runs/{id}/cancel` —
// mirrors `src/server/api/runs.rs`.
import { api } from "./client";
import type { ReadOpts } from "./client";
import type { RunDetailView, RunFilterParams, RunOutputLine, RunSummaryView } from "./types_runs";

function query(params: RunFilterParams): string {
  const sp = new URLSearchParams();
  if (params.endpoint) sp.set("endpoint", params.endpoint);
  if (params.status) sp.set("status", params.status);
  if (params.outcome) sp.set("outcome", params.outcome);
  if (params.limit !== undefined) sp.set("limit", String(params.limit));
  if (params.offset !== undefined) sp.set("offset", String(params.offset));
  const s = sp.toString();
  return s ? `?${s}` : "";
}

export const runsApi = {
  list: (params: RunFilterParams = {}, opts?: ReadOpts): Promise<RunSummaryView[]> =>
    api.get(`/api/runs${query(params)}`, opts),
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
