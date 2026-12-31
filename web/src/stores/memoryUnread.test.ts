import { held } from "@/test/held";
import { createPinia, setActivePinia } from "pinia";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { agentMemoryApi } from "@/api";
import type { MemoryUnread } from "@/api";
import { invalidateLists, refreshOnReturn, resetFreshness } from "@/lib/freshness";
import { useMemoryUnreadStore } from "./memoryUnread";

const settle = () => new Promise((r) => setTimeout(r, 0));
const unread = (total: number): MemoryUnread => ({
  total,
  conflicts: 0,
  agents: total ? [{ slug: "rev", scope: "space", unread: total, conflicts: 0 }] : [],
});

describe("memory unread store", () => {
  beforeEach(() => {
    resetFreshness();
    setActivePinia(createPinia());
  });
  afterEach(() => vi.restoreAllMocks());

  it("starts at zero", () => {
    vi.spyOn(agentMemoryApi, "unread").mockResolvedValue(unread(3));
    expect(useMemoryUnreadStore().total).toBe(0);
  });

  it("refreshes on a write and on the tab's return", async () => {
    const read = vi.spyOn(agentMemoryApi, "unread").mockResolvedValueOnce(unread(3)).mockResolvedValue(unread(0));
    const store = useMemoryUnreadStore();
    await held(() => store.fetch());
    expect(store.total).toBe(3);
    expect(store.unread.agents.map((a) => a.slug)).toEqual(["rev"]);

    invalidateLists();
    await settle();
    expect(read).toHaveBeenCalledTimes(2);
    expect(store.total).toBe(0);

    const later = Date.now() + 60_000;
    vi.spyOn(Date, "now").mockReturnValue(later);
    refreshOnReturn(later);
    await settle();
    expect(read).toHaveBeenCalledTimes(3);
  });
});
