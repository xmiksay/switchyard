// `GET /api/grants?kind=mcp`, `DELETE /api/grants/{id}` — mirrors `src/server/api/grants.rs`.
import { api } from "./client";
import { listing } from "./pages";
import type { GrantView } from "./types";

export const grantsApi = {
  mcp: listing<GrantView>("/api/grants", { kind: "mcp" }),
  revoke: (id: string): Promise<void> => api.delete(`/api/grants/${encodeURIComponent(id)}`),
};
