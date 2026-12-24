// `GET /api/runs` (filtered, paged), `GET /api/runs/{id}` and `POST /api/runs/{id}/cancel` —
// mirrors `src/server/api/runs.rs`.
import { api } from "./client";
import type { RunDetailView, RunFilterParams, RunSummaryView } from "./types_runs";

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
  list: (params: RunFilterParams = {}): Promise<RunSummaryView[]> =>
    api.get(`/api/runs${query(params)}`),
  get: (id: string): Promise<RunDetailView> => api.get(`/api/runs/${encodeURIComponent(id)}`),
  /** Stops the run's tree (its initiator or an admin). */
  cancel: (id: string): Promise<void> => api.post(`/api/runs/${encodeURIComponent(id)}/cancel`, {}),
};
