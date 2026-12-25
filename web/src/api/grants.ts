// `GET /api/grants?kind=mcp|trigger`, `DELETE /api/grants/{id}` — mirrors
// `src/server/api/grants.rs`. The trigger grant's OIDC round starts with a POST that answers the
// authorize URL; the SPA then navigates there. A POST, not a navigation, so another site cannot
// start the round with the visitor's Lax session cookie.
import { api } from "./client";
import type { GrantView } from "./types";

export const grantsApi = {
  listMcp: (): Promise<GrantView[]> => api.get("/api/grants?kind=mcp"),
  listTrigger: (): Promise<GrantView[]> => api.get("/api/grants?kind=trigger"),
  revoke: (id: string): Promise<void> => api.delete(`/api/grants/${encodeURIComponent(id)}`),
  startTrigger: (): Promise<{ url: string }> => api.post("/api/grants/trigger/start", {}),
};
