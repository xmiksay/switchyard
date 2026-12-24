// `GET/POST/PUT/DELETE /api/authorizations[/{slug}]`, `POST …/{slug}/revoke` — mirrors
// `src/server/api/authorizations.rs`. `credential` is write-only.
import { api } from "./client";
import type { AuthorizationView, AuthorizationWrite, Creatable } from "./types";

const path = (slug: string): string => `/api/authorizations/${encodeURIComponent(slug)}`;

export const authorizationsApi = {
  list: (): Promise<AuthorizationView[]> => api.get("/api/authorizations"),
  get: (slug: string): Promise<AuthorizationView> => api.get(path(slug)),
  create: (slug: string, def: Creatable<AuthorizationWrite>): Promise<AuthorizationView> =>
    api.post("/api/authorizations", { slug, ...def }),
  update: (slug: string, def: AuthorizationWrite): Promise<AuthorizationView> => api.put(path(slug), def),
  revoke: (slug: string): Promise<AuthorizationView> => api.post(`${path(slug)}/revoke`, {}),
  remove: (slug: string): Promise<void> => api.delete(path(slug)),
};
