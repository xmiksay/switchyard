// `GET/POST/PUT/DELETE /api/authorizations[/{slug}]`, `POST …/{slug}/revoke` — mirrors
// `src/server/api/authorizations.rs`. `credential` is write-only.
import { api, writePath } from "./client";
import { listing } from "./pages";
import type { WriteOpts } from "./client";
import type { AuthorizationView, AuthorizationWrite, Creatable } from "./types";

const path = (slug: string): string => `/api/authorizations/${encodeURIComponent(slug)}`;

export const authorizationsApi = {
  ...listing<AuthorizationView>("/api/authorizations"),
  get: (slug: string): Promise<AuthorizationView> => api.get(path(slug)),
  create: (slug: string, def: Creatable<AuthorizationWrite>, opts?: WriteOpts): Promise<AuthorizationView> =>
    api.post(writePath("/api/authorizations", opts), { slug, ...def }),
  update: (slug: string, def: AuthorizationWrite, opts?: WriteOpts): Promise<AuthorizationView> => api.put(writePath(path(slug), opts), def),
  revoke: (slug: string): Promise<AuthorizationView> => api.post(`${path(slug)}/revoke`, {}),
  remove: (slug: string, opts?: WriteOpts): Promise<void> => api.delete(writePath(path(slug), opts)),
};
