import { createPinia, setActivePinia } from "pinia";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { runsApi, type Page, type RunSummaryView } from "@/api";
import { useRunsStore } from "./runs";

const run = (id: string) => ({ id }) as RunSummaryView;
const page = (ids: string[], total = ids.length, offset = 0): Page<RunSummaryView> => ({ items: ids.map(run), total, offset, limit: 50 });

describe("runs store", () => {
  beforeEach(() => setActivePinia(createPinia()));
  afterEach(() => vi.restoreAllMocks());

  it("applies only the latest read when a filter change overtakes one", async () => {
    const answers: Array<(v: Page<RunSummaryView>) => void> = [];
    vi.spyOn(runsApi, "page").mockImplementation(() => new Promise((r) => answers.push(r)));
    const store = useRunsStore();
    const old = store.fetchList();
    store.filter.status = "failed";
    const latest = store.resetAndFetch();
    answers[1]!(page(["new"]));
    await latest;
    answers[0]!(page(["old"]));
    await old;
    expect(store.items.map((r) => r.id)).toEqual(["new"]);
    expect(store.loading).toBe(false);
  });

  it("a quiet refresh keeps the page and shows no error when it fails", async () => {
    const list = vi.spyOn(runsApi, "page").mockResolvedValueOnce(page(["a"]));
    const store = useRunsStore();
    await store.fetchList();
    list.mockRejectedValueOnce(new Error("offline"));
    const refresh = store.fetchList(true);
    expect(store.loading).toBe(false);
    await refresh;
    expect(store.items.map((r) => r.id)).toEqual(["a"]);
    expect(store.error).toBeNull();
  });

  it("a quiet refresh never overtakes a filter change in flight", async () => {
    const answers: Array<{ resolve: (v: Page<RunSummaryView>) => void; reject: (e: unknown) => void }> = [];
    const list = vi
      .spyOn(runsApi, "page")
      .mockImplementation(() => new Promise((resolve, reject) => answers.push({ resolve, reject })));
    const store = useRunsStore();
    store.filter.status = "failed";
    const filtered = store.resetAndFetch();
    const refresh = store.fetchList(true); // the tab came back meanwhile
    expect(list).toHaveBeenCalledTimes(1);
    answers[0]!.resolve(page(["failed-1"]));
    await Promise.all([filtered, refresh]);
    expect(store.items.map((r) => r.id)).toEqual(["failed-1"]);
    expect(store.loading).toBe(false);
  });

  it("pages by the envelope's total and sends the filter", async () => {
    const list = vi.spyOn(runsApi, "page").mockResolvedValue(page(["a", "b"], 52, 50));
    const store = useRunsStore();
    await store.applyFilter({ endpoint: "crm", status: "failed", offset: 50 });
    expect(list).toHaveBeenCalledWith({ endpoint: "crm", status: "failed", limit: "50", offset: "50" }, { background: false });
    expect(store.total).toBe(52);
    expect(store.hasMore).toBe(false);
    list.mockResolvedValue(page(["a"], 52));
    await store.applyFilter({ endpoint: "", status: "", offset: 0 });
    expect(store.hasMore).toBe(true);
  });
});
