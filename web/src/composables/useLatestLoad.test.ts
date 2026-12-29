import { describe, expect, it } from "vitest";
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
});
