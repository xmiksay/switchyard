// `GET/POST /api/runners`, `PUT/DELETE /api/runners/{id}`, `POST /api/runners/{id}/revoke`
// (Fáze 6) — mirrors `src/server/api/runners.rs`. Runners are not versioned: a change counts at
// once. Registration shows the token exactly once.
import { api } from "./client";
import type { ReadOpts } from "./client";
import type { ScopeKind } from "./types";

export interface RunnerView {
  id: string;
  name: string;
  /** `k8s`: the k8s pool (Fáze 9) — configured by the environment, one Job per run. */
  kind: "daemon" | "k8s";
  scope: ScopeKind;
  owner_id: string | null;
  labels: string[];
  online: boolean;
  active_leases: number;
  last_seen_at: string | null;
  runner_version: string | null;
  hostname: string | null;
  token_expires_at: string | null;
  revoked: boolean;
  /** Only for its manager or an admin. */
  token_prefix?: string;
  tags: string[];
}

export interface RunnerRegistered {
  runner: RunnerView;
  /** Shown once; never stored readable. */
  token: string;
  command: string;
}

const path = (id: string) => `/api/runners/${encodeURIComponent(id)}`;

export const runnersApi = {
  list: (opts?: ReadOpts): Promise<RunnerView[]> => api.get("/api/runners", opts),
  create: (body: { name: string; scope: ScopeKind; labels: string[] }): Promise<RunnerRegistered> =>
    api.post("/api/runners", body),
  update: (id: string, body: { name: string; labels: string[] }): Promise<RunnerView> => api.put(path(id), body),
  revoke: (id: string): Promise<void> => api.post(`${path(id)}/revoke`, {}),
  remove: (id: string): Promise<void> => api.delete(path(id)),
};
