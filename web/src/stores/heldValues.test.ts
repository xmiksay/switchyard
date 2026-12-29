// @vitest-environment jsdom
// #59 follow-ups of #47: only held values refresh, the background flag per read, the patch race
// and a space delete that only proposes a tombstone.
import { createPinia, setActivePinia } from "pinia";
import { mount } from "@vue/test-utils";
import { defineComponent, h } from "vue";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { ApiError, endpointsApi, tagsApi, type EndpointView, type PlanView, type Tag } from "@/api";
import { invalidateLists, MIN_RETURN_AGE_MS, refreshOnReturn, resetFreshness } from "@/lib/freshness";
import { useToolExposure } from "@/composables/useToolExposure";
import { held, mountedScope } from "@/test/held";
import { useEndpointPlanStore, useEndpointsStore } from "./endpoints";
import { useTagsStore } from "./tags";

const ep = (slug: string, scope: "space" | "personal" = "personal") => ({ slug, scope }) as EndpointView;
const plan = (slug: string) => ({ slug, tools: [] }) as unknown as PlanView;
const settle = () => new Promise((r) => setTimeout(r, 0));
const later = () => vi.setSystemTime(Date.now() + MIN_RETURN_AGE_MS + 1);

describe("held cached values (#59)", () => {
  beforeEach(() => {
    vi.useFakeTimers({ toFake: ["Date"] });
    resetFreshness();
    setActivePinia(createPinia());
  });
  afterEach(() => {
    vi.useRealTimers();
    vi.restoreAllMocks();
  });

  it("a list no mounted view holds goes stale instead of re-reading, and reloads on the next mount", async () => {
    const list = vi.spyOn(endpointsApi, "list").mockResolvedValue([ep("a")]);
    const store = useEndpointsStore();
    const view = mountedScope();
    await view.run(() => store.fetchList());
    view.stop(); // the view unmounts

    invalidateLists();
    later();
    refreshOnReturn();
    await settle();
    expect(list).toHaveBeenCalledTimes(1);

    await held(() => store.fetchList());
    expect(list).toHaveBeenCalledTimes(2);
    invalidateLists(); // now held again
    await settle();
    expect(list).toHaveBeenCalledTimes(3);
  });

  it("tag chips re-read a tag list that went stale while nothing showed it", async () => {
    const list = vi.spyOn(tagsApi, "list").mockResolvedValue([] as Tag[]);
    const store = useTagsStore();
    const chips = mountedScope();
    chips.run(() => store.ensure());
    await settle();
    chips.stop();
    const again = mountedScope();
    again.run(() => store.ensure()); // loaded and fresh: no read
    again.stop();
    expect(list).toHaveBeenCalledTimes(1);

    invalidateLists(); // nothing shows it: stale, no read
    await settle();
    expect(list).toHaveBeenCalledTimes(1);
    held(() => store.ensure());
    await settle();
    expect(list).toHaveBeenCalledTimes(2);
  });

  it("a read in flight while its view unmounted is not read again by a write: the value only goes stale", async () => {
    const answers: Array<(v: Tag[]) => void> = [];
    const list = vi.spyOn(tagsApi, "list").mockImplementation(() => new Promise((resolve) => answers.push(resolve)));
    const store = useTagsStore();
    const chips = mountedScope();
    chips.run(() => store.ensure());
    chips.stop(); // unmounts with its read in flight
    invalidateLists();
    answers[0]!([]);
    await settle();
    expect(list).toHaveBeenCalledTimes(1);

    held(() => store.ensure()); // stale: the next view that shows it reads it
    expect(list).toHaveBeenCalledTimes(2);
    answers[1]!([]);
    await settle();
  });

  it("leaving a page that loaded every endpoint plan stops refreshing them", async () => {
    vi.spyOn(endpointsApi, "list").mockResolvedValue([ep("a"), ep("b")]);
    const read = vi.spyOn(endpointsApi, "plan").mockImplementation(async (slug) => plan(slug));
    const Page = defineComponent({
      setup() {
        const { load } = useToolExposure("script", () => "s");
        void load();
        return () => h("div");
      },
    });
    const w = mount(Page, { global: { plugins: [createPinia()] } });
    await settle();
    expect(read).toHaveBeenCalledTimes(2);

    invalidateLists(); // mounted: its plans refresh
    await settle();
    expect(read).toHaveBeenCalledTimes(4);

    w.unmount();
    invalidateLists();
    later();
    refreshOnReturn();
    await settle();
    expect(read).toHaveBeenCalledTimes(4);
  });

  it("a mount reads in the foreground, an invalidation in the background", async () => {
    const list = vi.spyOn(endpointsApi, "list").mockResolvedValue([ep("a")]);
    const store = useEndpointsStore();
    await held(() => store.fetchList());
    expect(list).toHaveBeenLastCalledWith({ background: false });
    invalidateLists();
    await settle();
    expect(list).toHaveBeenLastCalledWith({ background: true });
    later();
    refreshOnReturn();
    await settle();
    expect(list).toHaveBeenLastCalledWith({ background: true });
  });

  it("a view joining a quiet read the session ended under reads again as its own", async () => {
    const answers: Array<{ resolve: (v: EndpointView[]) => void; reject: (e: unknown) => void }> = [];
    const list = vi
      .spyOn(endpointsApi, "list")
      .mockImplementation(() => new Promise((resolve, reject) => answers.push({ resolve, reject })));
    const store = useEndpointsStore();
    const first = held(() => store.fetchList());
    answers[0]!.resolve([ep("a")]);
    await first;

    invalidateLists(); // quiet read in flight
    const joined = held(() => store.fetchList());
    answers[1]!.reject(new ApiError(401, ["session ended"]));
    await settle();
    expect(list).toHaveBeenCalledTimes(3);
    expect(list).toHaveBeenLastCalledWith({ background: false });
    answers[2]!.resolve([ep("a")]);
    await joined;
  });

  it("a list read older than a detail read keeps the item that read brought", async () => {
    const answers: Array<(v: EndpointView[]) => void> = [];
    vi.spyOn(endpointsApi, "list").mockImplementation(() => new Promise((resolve) => answers.push(resolve)));
    vi.spyOn(endpointsApi, "get").mockResolvedValue(ep("new"));
    const store = useEndpointsStore();
    const listing = held(() => store.fetchList()); // started before "new" was created elsewhere
    await store.fetchOne("new");
    answers[0]!([ep("a")]);
    await listing;
    expect(store.items.map((e) => e.slug)).toEqual(["a", "new"]);
  });

  it("a space endpoint's delete proposes a tombstone: the endpoint and its plan stay", async () => {
    const list = vi.spyOn(endpointsApi, "list").mockResolvedValue([ep("a", "space")]);
    vi.spyOn(endpointsApi, "remove").mockResolvedValue(undefined);
    vi.spyOn(endpointsApi, "plan").mockResolvedValue(plan("a"));
    const endpoints = useEndpointsStore();
    const plans = useEndpointPlanStore();
    await held(() => endpoints.fetchList());
    await held(() => plans.fetchPlan("a"));

    const pending = { version_id: "v1", state: "deleted", author: "u1", updated_at: "" } as const;
    list.mockResolvedValue([{ ...ep("a", "space"), pending }]);
    await endpoints.remove("a");
    expect(endpoints.items.map((e) => e.slug)).toEqual(["a"]);
    await settle();
    expect(endpoints.items[0]?.pending?.state).toBe("deleted");
    expect(plans.plans.a).toBeDefined();
  });

  it("deleting it at once (save and approve) drops it like a personal delete", async () => {
    const gated: Array<(v: EndpointView[]) => void> = [];
    vi.spyOn(endpointsApi, "list")
      .mockResolvedValueOnce([ep("a", "space")])
      .mockImplementation(() => new Promise((resolve) => gated.push(resolve)));
    vi.spyOn(endpointsApi, "remove").mockResolvedValue(undefined);
    const endpoints = useEndpointsStore();
    await held(() => endpoints.fetchList());
    await endpoints.remove("a", { apply: true }); // its refresh still in flight
    expect(endpoints.items).toEqual([]);
  });
});
