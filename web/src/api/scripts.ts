// `GET/POST/PUT/DELETE /api/scripts[/{slug}]` and `POST /api/scripts/{slug}/test` — mirrors
// `src/server/api/scripts.rs`.
import { api, writePath } from "./client";
import type { ReadOpts, WriteOpts } from "./client";
import type { Creatable, PackScript, ScriptView } from "./types";
import type { ScriptTestResult } from "./types_runs_tokens";

export const scriptsApi = {
  list: (opts?: ReadOpts): Promise<ScriptView[]> => api.get("/api/scripts", opts),
  get: (slug: string): Promise<ScriptView> => api.get(`/api/scripts/${encodeURIComponent(slug)}`),
  // Seam for the next agent (script editor).
  create: (slug: string, def: Creatable<PackScript>, opts?: WriteOpts): Promise<ScriptView> =>
    api.post(writePath("/api/scripts", opts), { slug, ...def }),
  update: (slug: string, def: PackScript, opts?: WriteOpts): Promise<ScriptView> =>
    api.put(writePath(`/api/scripts/${encodeURIComponent(slug)}`, opts), def),
  remove: (slug: string, opts?: WriteOpts): Promise<void> => api.delete(writePath(`/api/scripts/${encodeURIComponent(slug)}`, opts)),
  test: (slug: string, endpoint: string, args: unknown, includeRaw = true): Promise<ScriptTestResult> =>
    api.post(`/api/scripts/${encodeURIComponent(slug)}/test`, { endpoint, args, include_raw: includeRaw }),
};
