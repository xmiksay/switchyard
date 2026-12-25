// `GET/POST/PUT/DELETE /api/commands[/{slug}]`, `POST /api/commands/{slug}/argv` and
// `POST /api/commands/{slug}/test` — mirrors `src/server/api/commands.rs`. Commands are space
// objects only.
import { api } from "./client";
import type { Creatable } from "./types";
import type { ArgvPreview, CommandTestResult, CommandView, PackCommand } from "./types_commands";

const path = (slug: string) => `/api/commands/${encodeURIComponent(slug)}`;

export const commandsApi = {
  list: (): Promise<CommandView[]> => api.get("/api/commands"),
  get: (slug: string): Promise<CommandView> => api.get(path(slug)),
  create: (slug: string, def: Creatable<PackCommand>): Promise<CommandView> =>
    api.post("/api/commands", { slug, ...def, scope: "space" }),
  update: (slug: string, def: PackCommand): Promise<CommandView> => api.put(path(slug), def),
  remove: (slug: string): Promise<void> => api.delete(path(slug)),
  argv: (slug: string, args: unknown): Promise<ArgvPreview> => api.post(`${path(slug)}/argv`, { args }),
  test: (slug: string, args: unknown): Promise<CommandTestResult> => api.post(`${path(slug)}/test`, { args }),
};
