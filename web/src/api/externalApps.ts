// `GET/POST/PUT/DELETE /api/external_apps[/{slug}]` — mirrors `src/server/api/external_apps.rs`.
// `client_secret` is write-only.
import { api, writePath } from "./client";
import type { ReadOpts, WriteOpts } from "./client";
import type { Creatable, ExternalAppView, ExternalAppWrite } from "./types";

const path = (slug: string): string => `/api/external_apps/${encodeURIComponent(slug)}`;

export const externalAppsApi = {
  list: (opts?: ReadOpts): Promise<ExternalAppView[]> => api.get("/api/external_apps", opts),
  get: (slug: string): Promise<ExternalAppView> => api.get(path(slug)),
  create: (slug: string, def: Creatable<ExternalAppWrite>, opts?: WriteOpts): Promise<ExternalAppView> =>
    api.post(writePath("/api/external_apps", opts), { slug, ...def }),
  update: (slug: string, def: ExternalAppWrite, opts?: WriteOpts): Promise<ExternalAppView> => api.put(writePath(path(slug), opts), def),
  remove: (slug: string, opts?: WriteOpts): Promise<void> => api.delete(writePath(path(slug), opts)),
};
