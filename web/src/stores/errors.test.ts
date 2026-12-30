import { held } from "@/test/held";
import { createPinia, setActivePinia } from "pinia";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { errorsApi } from "@/api";
import { invalidateLists, refreshOnReturn, resetFreshness } from "@/lib/freshness";
import { useErrorsStore } from "./errors";

const settle = () => new Promise((r) => setTimeout(r, 0));

describe("errors store", () => {
  beforeEach(() => {
    resetFreshness();
    setActivePinia(createPinia());
  });
  afterEach(() => vi.restoreAllMocks());

  it("sums state and events into the badge", async () => {
    vi.spyOn(errorsApi, "count").mockResolvedValue({ state: 2, events: 5 });
    const store = useErrorsStore();
    expect(store.badge).toBe(0);
    await held(() => store.fetch());
    expect(store.badge).toBe(7);
    expect(store.counts).toEqual({ state: 2, events: 5 });
  });

  it("refreshes on a write and on the tab's return, like the expiry badge", async () => {
    const count = vi
      .spyOn(errorsApi, "count")
      .mockResolvedValueOnce({ state: 1, events: 1 })
      .mockResolvedValue({ state: 0, events: 0 });
    const store = useErrorsStore();
    await held(() => store.fetch());
    expect(store.badge).toBe(2);

    invalidateLists();
    await settle();
    expect(count).toHaveBeenCalledTimes(2);
    expect(store.badge).toBe(0);

    const later = Date.now() + 60_000;
    vi.spyOn(Date, "now").mockReturnValue(later);
    refreshOnReturn(later);
    await settle();
    expect(count).toHaveBeenCalledTimes(3);
  });
});
