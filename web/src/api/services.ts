// `GET/POST/PUT/DELETE /api/services[/{slug}]` — mirrors `src/server/api/services.rs`.
import { api, writePath } from "./client";
import { listing } from "./pages";
import type { WriteOpts } from "./client";
import type { Creatable, PackService, ServiceView } from "./types";

export const servicesApi = {
  ...listing<ServiceView>("/api/services"),
  get: (slug: string): Promise<ServiceView> => api.get(`/api/services/${encodeURIComponent(slug)}`),
  // Seam for the next agent: wire these into a "New service" / "Edit" form.
  create: (slug: string, def: Creatable<PackService>, opts?: WriteOpts): Promise<ServiceView> =>
    api.post(writePath("/api/services", opts), { slug, ...def }),
  update: (slug: string, def: PackService, opts?: WriteOpts): Promise<ServiceView> =>
    api.put(writePath(`/api/services/${encodeURIComponent(slug)}`, opts), def),
  remove: (slug: string, opts?: WriteOpts): Promise<void> => api.delete(writePath(`/api/services/${encodeURIComponent(slug)}`, opts)),
};
