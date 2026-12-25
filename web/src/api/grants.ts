// `GET /api/grants?kind=mcp|trigger`, `DELETE /api/grants/{id}` — mirrors
// `src/server/api/grants.rs`. The trigger grant's OIDC round starts with a browser navigation to
// `TRIGGER_GRANT_START`.
import { api } from "./client";
import type { GrantView } from "./types";

export const grantsApi = {
  listMcp: (): Promise<GrantView[]> => api.get("/api/grants?kind=mcp"),
  listTrigger: (): Promise<GrantView[]> => api.get("/api/grants?kind=trigger"),
  revoke: (id: string): Promise<void> => api.delete(`/api/grants/${encodeURIComponent(id)}`),
};

export const TRIGGER_GRANT_START = "/api/grants/trigger/start";
