// `GET/POST/PUT/DELETE /api/api_calls[/{slug}]` and `POST /api/api_calls/{slug}/test` — mirrors
// `src/server/api/api_calls.rs`.
import { api, writePath } from "./client";
import type { ReadOpts, WriteOpts } from "./client";
import type { Creatable, ApiCallView, PackApiCall } from "./types";
import type { ApiCallTestResult } from "./types_runs_tokens";

export const apiCallsApi = {
  list: (opts?: ReadOpts): Promise<ApiCallView[]> => api.get("/api/api_calls", opts),
  get: (slug: string): Promise<ApiCallView> => api.get(`/api/api_calls/${encodeURIComponent(slug)}`),
  // Seam for the next agent.
  create: (slug: string, def: Creatable<PackApiCall>, opts?: WriteOpts): Promise<ApiCallView> =>
    api.post(writePath("/api/api_calls", opts), { slug, ...def }),
  update: (slug: string, def: PackApiCall, opts?: WriteOpts): Promise<ApiCallView> =>
    api.put(writePath(`/api/api_calls/${encodeURIComponent(slug)}`, opts), def),
  remove: (slug: string, opts?: WriteOpts): Promise<void> => api.delete(writePath(`/api/api_calls/${encodeURIComponent(slug)}`, opts)),
  test: (slug: string, endpoint: string, args: unknown, includeRaw = true): Promise<ApiCallTestResult> =>
    api.post(`/api/api_calls/${encodeURIComponent(slug)}/test`, { endpoint, args, include_raw: includeRaw }),
};
