// `GET/POST/PUT/DELETE /api/endpoints[/{slug}]` and `GET /api/endpoints/{slug}/plan` — mirrors
// `src/server/api/endpoints.rs`.
import { api, writePath } from "./client";
import type { ReadOpts, WriteOpts } from "./client";
import type { Creatable, EndpointView, PackEndpoint, PlanView } from "./types";

export const endpointsApi = {
  list: (opts?: ReadOpts): Promise<EndpointView[]> => api.get("/api/endpoints", opts),
  get: (slug: string): Promise<EndpointView> => api.get(`/api/endpoints/${encodeURIComponent(slug)}`),
  // Seam for the next agent.
  create: (slug: string, def: Creatable<PackEndpoint>, opts?: WriteOpts): Promise<EndpointView> =>
    api.post(writePath("/api/endpoints", opts), { slug, ...def }),
  update: (slug: string, def: PackEndpoint, opts?: WriteOpts): Promise<EndpointView> =>
    api.put(writePath(`/api/endpoints/${encodeURIComponent(slug)}`, opts), def),
  remove: (slug: string, opts?: WriteOpts): Promise<void> => api.delete(writePath(`/api/endpoints/${encodeURIComponent(slug)}`, opts)),
  /** The resolved tool list + reachable-origin set — what `tools/list` actually returns. */
  plan: (slug: string, opts?: ReadOpts): Promise<PlanView> => api.get(`/api/endpoints/${encodeURIComponent(slug)}/plan`, opts),
};
