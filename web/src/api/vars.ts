// `GET /api/vars`, `PUT/DELETE /api/vars/{name}?scope=` (Fáze 12) — mirrors
// `src/server/api/vars.rs`. A scope's secret variables: the value is write-only (no response
// ever carries it), a write counts at once (space: admin; personal: its owner).
import { api } from "./client";
import type { ScopeKind } from "./types";

export interface VarView {
  name: string;
  scope: ScopeKind;
  created_at: string;
  updated_at: string;
  updated_by?: string;
}

const path = (name: string, scope: ScopeKind) => `/api/vars/${encodeURIComponent(name)}?scope=${scope}`;

export const varsApi = {
  list: (): Promise<VarView[]> => api.get("/api/vars"),
  set: (name: string, scope: ScopeKind, value: string): Promise<VarView> => api.put(path(name, scope), { value }),
  remove: (name: string, scope: ScopeKind): Promise<void> => api.delete(path(name, scope)),
};
