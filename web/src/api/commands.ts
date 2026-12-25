// `GET/POST/PUT/DELETE /api/commands[/{slug}]`, `POST /api/commands/{slug}/preview` and
// `POST /api/commands/{slug}/test` — mirrors `src/server/api/commands.rs`. A space command is a
// draft until approved; a personal one (Fáze 6) is its owner's and runs on their own runners.
import { api } from "./client";
import type { Creatable } from "./types";
import type { CommandPreview, CommandTestResult, CommandView, PackCommand } from "./types_commands";

const path = (slug: string) => `/api/commands/${encodeURIComponent(slug)}`;

export const commandsApi = {
  list: (): Promise<CommandView[]> => api.get("/api/commands"),
  get: (slug: string): Promise<CommandView> => api.get(path(slug)),
  create: (slug: string, def: Creatable<PackCommand>): Promise<CommandView> =>
    api.post("/api/commands", { slug, scope: "space", ...def }),
  update: (slug: string, def: PackCommand): Promise<CommandView> => api.put(path(slug), def),
  remove: (slug: string): Promise<void> => api.delete(path(slug)),
  preview: (slug: string, args: unknown): Promise<CommandPreview> => api.post(`${path(slug)}/preview`, { args }),
  test: (slug: string, args: unknown): Promise<CommandTestResult> => api.post(`${path(slug)}/test`, { args }),
};
