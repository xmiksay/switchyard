import { held } from "@/test/held";
import { errorCounts } from "@/test/errorCounts";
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

  it("starts with every kind at zero", () => {
    vi.spyOn(errorsApi, "count").mockResolvedValue(errorCounts());
    const store = useErrorsStore();
    expect(store.badge).toBe(0);
    expect(Object.values(store.kindBadges)).toEqual([0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
    expect(Object.keys(store.counts.kinds)).toEqual([
      "endpoint",
      "script",
      "command",
      "agent",
      "instance",
      "hook",
      "schedule",
      "runner",
      "service",
      "api_call",
      "skill",
    ]);
  });

  it("sums state and events into the Errors badge and each kind's", async () => {
    const counts = errorCounts(3, 5, { endpoint: { state: 2, events: 1 }, script: { state: 0, events: 4 }, runner: { state: 1, events: 0 } });
    vi.spyOn(errorsApi, "count").mockResolvedValue(counts);
    const store = useErrorsStore();
    await held(() => store.fetch());
    expect(store.badge).toBe(8);
    expect(store.counts).toEqual(counts);
    expect(store.kindBadges).toEqual({
      endpoint: 3,
      script: 4,
      command: 0,
      agent: 0,
      instance: 0,
      hook: 0,
      schedule: 0,
      runner: 1,
      service: 0,
      api_call: 0,
      skill: 0,
    });
  });

  it("refreshes on a write and on the tab's return, like the expiry badge", async () => {
    const count = vi
      .spyOn(errorsApi, "count")
      .mockResolvedValueOnce(errorCounts(1, 1, { hook: { state: 1, events: 1 } }))
      .mockResolvedValue(errorCounts());
    const store = useErrorsStore();
    await held(() => store.fetch());
    expect(store.badge).toBe(2);
    expect(store.kindBadges.hook).toBe(2);

    invalidateLists();
    await settle();
    expect(count).toHaveBeenCalledTimes(2);
    expect(store.badge).toBe(0);
    expect(store.kindBadges.hook).toBe(0);

    const later = Date.now() + 60_000;
    vi.spyOn(Date, "now").mockReturnValue(later);
    refreshOnReturn(later);
    await settle();
    expect(count).toHaveBeenCalledTimes(3);
  });
});
