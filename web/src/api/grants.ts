// `GET /api/grants?kind=mcp`, `DELETE /api/grants/{id}` — mirrors `src/server/api/grants.rs`.
import { api } from "./client";
import type { GrantView } from "./types";

export const grantsApi = {
  listMcp: (): Promise<GrantView[]> => api.get("/api/grants?kind=mcp"),
  revoke: (id: string): Promise<void> => api.delete(`/api/grants/${encodeURIComponent(id)}`),
};
