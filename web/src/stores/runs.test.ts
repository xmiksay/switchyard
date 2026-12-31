import { createPinia, setActivePinia } from "pinia";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { runsApi, type Page, type RunSummaryView } from "@/api";
import { MIN_RETURN_AGE_MS } from "@/lib/freshness";
import { useRunsStore } from "./runs";

const run = (id: string) => ({ id }) as RunSummaryView;
const page = (ids: string[], total = ids.length, offset = 0): Page<RunSummaryView> => ({ items: ids.map(run), total, offset, limit: 50 });

describe("runs store", () => {
  beforeEach(() => {
    setActivePinia(createPinia());
    vi.spyOn(runsApi, "facet").mockResolvedValue({ field: "endpoint", values: [], truncated: false });
  });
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

  it("re-reads on the tab's return only when the page is older than MIN_RETURN_AGE_MS, keeping page and filter", async () => {
    const list = vi.spyOn(runsApi, "page").mockResolvedValue(page(["a"], 120, 50));
    const store = useRunsStore();
    await store.applyFilter({ endpoint: "crm", status: "failed", offset: 50 });
    store.refreshOnReturn();
    expect(list).toHaveBeenCalledTimes(1);
    const now = Date.now();
    vi.spyOn(Date, "now").mockReturnValue(now + MIN_RETURN_AGE_MS);
    store.refreshOnReturn();
    await vi.waitFor(() => expect(list).toHaveBeenCalledTimes(2));
    expect(list).toHaveBeenLastCalledWith({ endpoint: "crm", status: "failed", limit: "50", offset: "50" }, { background: true });
  });

  it("counts a failed read as settled for the return rule", async () => {
    const list = vi.spyOn(runsApi, "page").mockRejectedValue(new Error("offline"));
    const store = useRunsStore();
    await store.fetchList();
    expect(store.error).not.toBeNull();
    store.refreshOnReturn();
    expect(list).toHaveBeenCalledTimes(1);
  });

  it("reads the endpoint facet when the status moves, and drops its values when that read fails", async () => {
    vi.spyOn(runsApi, "page").mockResolvedValue(page(["a"]));
    const facet = vi.spyOn(runsApi, "facet").mockResolvedValue({ field: "endpoint", values: [{ value: "gone", count: 3 }], truncated: false });
    const store = useRunsStore();
    await store.applyFilter({ endpoint: "", status: "", offset: 0 });
    expect(facet).toHaveBeenLastCalledWith("endpoint", {}, { background: false });
    expect(store.endpointValues).toEqual([{ value: "gone", count: 3 }]);
    // Paging and the endpoint's own filter leave its request as it was.
    await store.applyFilter({ endpoint: "gone", status: "", offset: 50 });
    expect(facet).toHaveBeenCalledTimes(1);
    // Another status: asked again; its failure leaves no values counted under the old one.
    facet.mockRejectedValueOnce(new Error("offline"));
    await store.applyFilter({ endpoint: "gone", status: "failed", offset: 0 });
    expect(facet).toHaveBeenLastCalledWith("endpoint", { status: "failed" }, { background: false });
    expect(store.endpointValues).toEqual([]);
    expect(store.items.map((r) => r.id)).toEqual(["a"]);
  });
});
