// Unread memory changes (#65): `GET /api/memory/unread` as one cached value behind the agents
// row's nav badge and the Memory page — refreshed like the Errors badges: the nav holds it for the
// app's life, so every write's `invalidateLists` (a memory save, delete or acknowledgement among
// them) and the tab's return re-read it. No polling: a run's writes show on the next refresh.
import { computed } from "vue";
import { defineStore } from "pinia";
import { agentMemoryApi } from "@/api";
import type { MemoryUnread } from "@/api";
import { registerList } from "@/lib/freshness";
import { cachedValue } from "./cachedValue";

export const useMemoryUnreadStore = defineStore("memoryUnread", () => {
  const unread = cachedValue<MemoryUnread>((o) => agentMemoryApi.unread(o), { total: 0, conflicts: 0, agents: [] });
  registerList("memory-unread", unread.invalidate);

  return {
    unread: unread.data,
    loading: unread.loading,
    error: unread.error,
    /** The nav badge's first half: unread changes across the agents whose memory the caller may write. */
    total: computed(() => unread.data.value.total),
    /** Files merged from concurrent runs, until resolved (acknowledging their change keeps them). */
    conflicts: computed(() => unread.data.value.conflicts),
    fetch: (): Promise<void> => unread.fetch(),
  };
});
