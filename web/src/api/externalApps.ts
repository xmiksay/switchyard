// `GET/POST/PUT/DELETE /api/external_apps[/{slug}]` — mirrors `src/server/api/external_apps.rs`.
// `client_secret` is write-only.
import { api } from "./client";
import type { Creatable, ExternalAppView, ExternalAppWrite } from "./types";

const path = (slug: string): string => `/api/external_apps/${encodeURIComponent(slug)}`;

export const externalAppsApi = {
  list: (): Promise<ExternalAppView[]> => api.get("/api/external_apps"),
  get: (slug: string): Promise<ExternalAppView> => api.get(path(slug)),
  create: (slug: string, def: Creatable<ExternalAppWrite>): Promise<ExternalAppView> =>
    api.post("/api/external_apps", { slug, ...def }),
  update: (slug: string, def: ExternalAppWrite): Promise<ExternalAppView> => api.put(path(slug), def),
  remove: (slug: string): Promise<void> => api.delete(path(slug)),
};
