// `/api/agents/{slug}/memory…` and `/api/memory/unread` (#65) — mirrors
// `src/server/api/agent_memory.rs`. Every write carries the version it was read at: a stale one is
// `409 {error: "memory_conflict", current_version}` (`lib/memory::staleVersion`).
import { api } from "./client";
import type { ReadOpts } from "./client";
import { readPage } from "./pages";
import type { ListParams, Page } from "./pages";
import type { MemoryAckBody, MemoryChangeView, MemoryFileView, MemoryOverview, MemoryUnread } from "./types_agent_memory";

const memory = (slug: string) => `/api/agents/${encodeURIComponent(slug)}/memory`;
const fileOf = (slug: string, file: string) => `${memory(slug)}/files/${encodeURIComponent(file)}`;

export const agentMemoryApi = {
  overview: (slug: string, opts?: ReadOpts): Promise<MemoryOverview> => api.get(memory(slug), opts),
  file: (slug: string, file: string, opts?: ReadOpts): Promise<MemoryFileView> => api.get(fileOf(slug, file), opts),
  /** `base_version: null` creates the file. */
  put: (slug: string, file: string, content: string, base_version: number | null): Promise<MemoryFileView> =>
    api.put(fileOf(slug, file), { content, base_version }),
  remove: (slug: string, file: string, base_version: number): Promise<void> =>
    api.delete(`${fileOf(slug, file)}?base_version=${base_version}`),
  changes: (slug: string, params: ListParams, opts?: ReadOpts): Promise<Page<MemoryChangeView>> =>
    readPage(`${memory(slug)}/changes`, params, opts),
  change: (slug: string, id: number): Promise<MemoryChangeView> => api.get(`${memory(slug)}/changes/${id}`),
  ack: (slug: string, body: MemoryAckBody): Promise<{ acknowledged: number }> => api.post(`${memory(slug)}/changes/ack`, body),
  unread: (opts?: ReadOpts): Promise<MemoryUnread> => api.get("/api/memory/unread", opts),
};
