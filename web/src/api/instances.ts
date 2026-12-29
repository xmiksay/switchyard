// `GET/POST/PUT/DELETE /api/instances[/{slug}]` — mirrors `src/server/api/instances.rs`.
import { api, writePath } from "./client";
import type { ReadOpts, WriteOpts } from "./client";
import type { Creatable, InstanceDef, InstanceView } from "./types";

export const instancesApi = {
  list: (opts?: ReadOpts): Promise<InstanceView[]> => api.get("/api/instances", opts),
  get: (slug: string): Promise<InstanceView> => api.get(`/api/instances/${encodeURIComponent(slug)}`),
  create: (slug: string, def: Creatable<InstanceDef>, opts?: WriteOpts): Promise<InstanceView> =>
    api.post(writePath("/api/instances", opts), { slug, ...def }),
  update: (slug: string, def: InstanceDef, opts?: WriteOpts): Promise<InstanceView> =>
    api.put(writePath(`/api/instances/${encodeURIComponent(slug)}`, opts), def),
  remove: (slug: string, opts?: WriteOpts): Promise<void> => api.delete(writePath(`/api/instances/${encodeURIComponent(slug)}`, opts)),
};
