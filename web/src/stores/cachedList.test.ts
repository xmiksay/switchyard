import { held } from "@/test/held";
import { createPinia, setActivePinia } from "pinia";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { endpointsApi, servicesApi, type EndpointView, type ServiceView } from "@/api";
import { installRefreshOnReturn, invalidateLists, MIN_RETURN_AGE_MS, refreshOnReturn, resetFreshness } from "@/lib/freshness";
import { useEndpointsStore } from "./endpoints";
import { useServicesStore } from "./services";

const ep = (slug: string) => ({ slug }) as EndpointView;
const svc = (slug: string) => ({ slug }) as ServiceView;
const settle = () => new Promise((r) => setTimeout(r, 0));
/** Moves the clock past the focus-refresh minimum age. */
const later = () => vi.setSystemTime(Date.now() + MIN_RETURN_AGE_MS + 1);

/** A `list` whose answers the test releases one by one, in any order. */
function gatedList<T>() {
  const pending: Array<{ resolve: (v: T[]) => void; reject: (e: unknown) => void }> = [];
  const list = vi.fn(() => new Promise<T[]>((resolve, reject) => pending.push({ resolve, reject })));
  return { list, pending };
}

describe("cached lists (#47)", () => {
  beforeEach(() => {
    vi.useFakeTimers({ toFake: ["Date"] });
    resetFreshness();
    setActivePinia(createPinia());
  });
  afterEach(() => {
    vi.useRealTimers();
    vi.restoreAllMocks();
  });

  it("a list loaded once shows a new server item after the next mount's fetchList", async () => {
    const list = vi.spyOn(endpointsApi, "list").mockResolvedValueOnce([ep("a")]);
    const store = useEndpointsStore();
    await held(() => store.fetchList());
    expect(store.items.map((e) => e.slug)).toEqual(["a"]);

    list.mockResolvedValueOnce([ep("a"), ep("b")]);
    await held(() => store.fetchList());
    expect(store.items.map((e) => e.slug)).toEqual(["a", "b"]);
  });

  it("a list loaded once shows a new server item after the tab comes back", async () => {
    const list = vi.spyOn(endpointsApi, "list").mockResolvedValueOnce([ep("a")]);
    const store = useEndpointsStore();
    await held(() => store.fetchList());

    list.mockResolvedValueOnce([ep("a"), ep("b")]);
    later();
    refreshOnReturn();
    await settle();
    expect(store.items.map((e) => e.slug)).toEqual(["a", "b"]);
  });

  it("the tab coming back skips a list read moments ago, a write never does", async () => {
    const list = vi.spyOn(endpointsApi, "list").mockResolvedValue([ep("a")]);
    const store = useEndpointsStore();
    await held(() => store.fetchList());
    refreshOnReturn();
    await settle();
    expect(list).toHaveBeenCalledTimes(1);
    invalidateLists();
    await settle();
    expect(list).toHaveBeenCalledTimes(2);
  });

  it("revalidates without a loading flash and keeps the list while it does", async () => {
    const g = gatedList<EndpointView>();
    vi.spyOn(endpointsApi, "list").mockImplementation(g.list);
    const store = useEndpointsStore();
    const first = held(() => store.fetchList());
    expect(store.loading).toBe(true);
    g.pending[0]!.resolve([ep("a")]);
    await first;

    const again = held(() => store.fetchList());
    expect(store.loading).toBe(false);
    expect(store.items.map((e) => e.slug)).toEqual(["a"]);
    g.pending[1]!.resolve([ep("a"), ep("b")]);
    await again;
    expect(store.items).toHaveLength(2);
  });

  it("a failed refresh keeps the good list and shows no error", async () => {
    const list = vi.spyOn(endpointsApi, "list").mockResolvedValueOnce([ep("a")]);
    const store = useEndpointsStore();
    await held(() => store.fetchList());
    list.mockRejectedValueOnce(new Error("offline"));
    await held(() => store.fetchList());
    expect(store.items.map((e) => e.slug)).toEqual(["a"]);
    expect(store.error).toBeNull();
  });

  it("a first load that fails shows its error", async () => {
    vi.spyOn(endpointsApi, "list").mockRejectedValueOnce(new Error("offline"));
    const store = useEndpointsStore();
    await held(() => store.fetchList());
    expect(store.error).not.toBeNull();
    expect(store.loaded).toBe(false);
  });

  it("concurrent fetches share one request", async () => {
    const g = gatedList<EndpointView>();
    vi.spyOn(endpointsApi, "list").mockImplementation(g.list);
    const store = useEndpointsStore();
    const a = held(() => store.fetchList());
    const b = held(() => store.fetchList());
    g.pending[0]!.resolve([ep("a")]);
    await Promise.all([a, b]);
    expect(g.list).toHaveBeenCalledTimes(1);
  });

  it("focus and visibilitychange together refresh once; a hidden tab not at all", async () => {
    const win = new EventTarget();
    const doc = Object.assign(new EventTarget(), { visibilityState: "hidden" }) as unknown as Document;
    installRefreshOnReturn(win, doc);
    const list = vi.spyOn(endpointsApi, "list").mockResolvedValue([ep("a")]);
    const store = useEndpointsStore();
    await held(() => store.fetchList());
    later();

    doc.dispatchEvent(new Event("visibilitychange")); // hidden: the tab left
    await settle();
    expect(list).toHaveBeenCalledTimes(1);

    (doc as unknown as { visibilityState: string }).visibilityState = "visible";
    doc.dispatchEvent(new Event("visibilitychange"));
    win.dispatchEvent(new Event("focus"));
    await settle();
    expect(list).toHaveBeenCalledTimes(2);
  });

  it("a first load that failed is retried in the background with its error shown, no spinner", async () => {
    const g = gatedList<EndpointView>();
    vi.spyOn(endpointsApi, "list").mockImplementation(g.list);
    const store = useEndpointsStore();
    const first = held(() => store.fetchList());
    g.pending[0]!.reject(new Error("offline"));
    await first;
    expect(store.error).not.toBeNull();

    refreshOnReturn(); // just failed: no storm
    await settle();
    expect(g.list).toHaveBeenCalledTimes(1);

    later();
    refreshOnReturn();
    await settle();
    expect(g.list).toHaveBeenCalledTimes(2);
    expect(store.loading).toBe(false);
    expect(store.error).not.toBeNull();
    g.pending[1]!.resolve([ep("a")]);
    await settle();
    expect(store.error).toBeNull();
    expect(store.items).toHaveLength(1);
  });

  it("a detail read does not discard a list read in flight", async () => {
    const g = gatedList<EndpointView>();
    vi.spyOn(endpointsApi, "list").mockImplementation(g.list);
    vi.spyOn(endpointsApi, "get").mockResolvedValue(ep("b"));
    const store = useEndpointsStore();
    const listing = held(() => store.fetchList());
    await store.fetchOne("b");
    g.pending[0]!.resolve([ep("a"), ep("b")]);
    await listing;
    expect(g.list).toHaveBeenCalledTimes(1);
    expect(store.items.map((e) => e.slug)).toEqual(["a", "b"]);
  });

  it("a Changes decision refreshes every loaded store and leaves unasked ones alone", async () => {
    const endpoints = vi.spyOn(endpointsApi, "list").mockResolvedValueOnce([ep("a")]);
    const services = vi.spyOn(servicesApi, "list").mockResolvedValueOnce([svc("s")]);
    const epStore = useEndpointsStore();
    await held(() => epStore.fetchList());
    useServicesStore(); // created, never loaded

    endpoints.mockResolvedValueOnce([ep("a"), ep("b")]);
    invalidateLists();
    await settle();
    expect(epStore.items).toHaveLength(2);
    expect(services).not.toHaveBeenCalled();
  });

  it("an invalidation during a read reads once more after it", async () => {
    const g = gatedList<EndpointView>();
    vi.spyOn(endpointsApi, "list").mockImplementation(g.list);
    const store = useEndpointsStore();
    const first = held(() => store.fetchList());
    invalidateLists(); // e.g. approved while the read was in flight
    g.pending[0]!.resolve([ep("a")]);
    await settle();
    expect(g.list).toHaveBeenCalledTimes(2);
    g.pending[1]!.resolve([ep("a"), ep("b")]);
    await first;
    expect(store.items).toHaveLength(2);
  });

  it("a read that started before a local write never overwrites it", async () => {
    const g = gatedList<EndpointView>();
    vi.spyOn(endpointsApi, "list").mockImplementation(g.list);
    vi.spyOn(endpointsApi, "create").mockResolvedValue(ep("new"));
    const store = useEndpointsStore();
    const first = held(() => store.fetchList());
    g.pending[0]!.resolve([]);
    await first;

    const stale = held(() => store.fetchList());
    await store.create("new", {} as never);
    expect(store.items.map((e) => e.slug)).toEqual(["new"]);
    g.pending[1]!.resolve([]); // read before the create
    await settle();
    expect(store.items.map((e) => e.slug)).toEqual(["new"]);
    g.pending[2]!.resolve([ep("new")]);
    await stale;
    expect(store.items.map((e) => e.slug)).toEqual(["new"]);
    expect(g.list).toHaveBeenCalledTimes(3);
  });
});
