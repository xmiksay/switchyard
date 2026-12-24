// `GET/POST/PUT/DELETE /api/instances[/{slug}]` — mirrors `src/server/api/instances.rs`.
import { api } from "./client";
import type { Creatable, InstanceDef, InstanceView } from "./types";

export const instancesApi = {
  list: (): Promise<InstanceView[]> => api.get("/api/instances"),
  get: (slug: string): Promise<InstanceView> => api.get(`/api/instances/${encodeURIComponent(slug)}`),
  create: (slug: string, def: Creatable<InstanceDef>): Promise<InstanceView> =>
    api.post("/api/instances", { slug, ...def }),
  update: (slug: string, def: InstanceDef): Promise<InstanceView> =>
    api.put(`/api/instances/${encodeURIComponent(slug)}`, def),
  remove: (slug: string): Promise<void> => api.delete(`/api/instances/${encodeURIComponent(slug)}`),
};
