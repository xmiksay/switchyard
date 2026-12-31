// `GET /api/vars`, `PUT/DELETE /api/vars/{name}?scope=` (Fáze 12) — mirrors
// `src/server/api/vars.rs`. A scope's secret variables: the value is write-only (no response
// ever carries it), a write counts at once (space: admin; personal: its owner).
import { api } from "./client";
import { listing } from "./pages";
import type { ScopeKind } from "./types";

export interface VarView {
  name: string;
  scope: ScopeKind;
  created_at: string;
  updated_at: string;
  updated_by?: string;
  /** Tag slugs (#53); tagged by `varTagKey` (`space:NAME` / `personal:NAME`). */
  tags: string[];
  /** Only a save's response (#72): why the value will show unmasked in run output — under
   * eight bytes or a number, which masking never finds. */
  warnings?: string[];
}

/** `/api/vars/{name}?scope=` — the name is encoded, the scope always explicit. */
export function varPath(name: string, scope: ScopeKind): string {
  return `/api/vars/${encodeURIComponent(name)}?scope=${encodeURIComponent(scope)}`;
}

export const varsApi = {
  ...listing<VarView>("/api/vars"),
  set: (name: string, scope: ScopeKind, value: string): Promise<VarView> => api.put(varPath(name, scope), { value }),
  remove: (name: string, scope: ScopeKind): Promise<void> => api.delete(varPath(name, scope)),
};
