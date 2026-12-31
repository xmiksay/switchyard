import { afterEach, describe, expect, it, vi } from "vitest";
import { MIN_RETURN_AGE_MS } from "@/lib/freshness";
import { useLatestLoad } from "./useLatestLoad";

/** A read whose answers the test releases one by one. */
function gated() {
  const pending: Array<{ resolve: (v: string) => void; reject: (e: unknown) => void }> = [];
  const read = () => new Promise<string>((resolve, reject) => pending.push({ resolve, reject }));
  return { read, pending };
}

describe("useLatestLoad", () => {
  it("a quiet load is skipped while a load the user started is in flight", async () => {
    const g = gated();
    let shown = "old";
    const { load, loading } = useLatestLoad(g.read, (v) => (shown = v));
    const loud = load();
    const quiet = load(true);
    expect(g.pending).toHaveLength(1);
    g.pending[0]!.resolve("new");
    await Promise.all([loud, quiet]);
    expect(shown).toBe("new");
    expect(loading.value).toBe(false);
  });

  it("a load the user started overtakes a quiet one in flight", async () => {
    const g = gated();
    let shown = "old";
    const { load, error } = useLatestLoad(g.read, (v) => (shown = v));
    const quiet = load(true);
    const loud = load();
    g.pending[1]!.resolve("new");
    await loud;
    g.pending[0]!.resolve("stale");
    await quiet;
    expect(shown).toBe("new");
    expect(error.value).toBeNull();
  });

  it("a quiet failure shows nothing, a loud one its error", async () => {
    const g = gated();
    const { load, error } = useLatestLoad(g.read, () => {});
    const quiet = load(true);
    g.pending[0]!.reject(new Error("offline"));
    await quiet;
    expect(error.value).toBeNull();
    const loud = load();
    g.pending[1]!.reject(new Error("offline"));
    await loud;
    expect(error.value).not.toBeNull();
  });

  describe("the tab's return", () => {
    afterEach(() => vi.useRealTimers());

    it("counts only the latest load as fresh, not a superseded one finishing late", async () => {
      vi.useFakeTimers({ toFake: ["Date"] });
      vi.setSystemTime(0);
      const g = gated();
      const { load, returned } = useLatestLoad(g.read, () => {});
      const old = load();
      const latest = load();
      g.pending[1]!.resolve("new");
      await latest;
      vi.setSystemTime(MIN_RETURN_AGE_MS * 2);
      g.pending[0]!.resolve("stale");
      await old;
      vi.setSystemTime(MIN_RETURN_AGE_MS * 2 + 1);
      returned();
      expect(g.pending).toHaveLength(3);
      // That return's load is the latest: just settled, the next return reads nothing.
      g.pending[2]!.resolve("fresh");
      await Promise.resolve();
      await Promise.resolve();
      returned();
      expect(g.pending).toHaveLength(3);
    });
  });
});
