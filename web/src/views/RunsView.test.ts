// @vitest-environment jsdom
import { flushPromises, mount } from "@vue/test-utils";
import { createPinia } from "pinia";
import { createMemoryHistory, createRouter } from "vue-router";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { runsApi, type Page, type RunSummaryView } from "@/api";
import { MIN_RETURN_AGE_MS, refreshOnReturn, resetFreshness } from "@/lib/freshness";
import RunsView from "./RunsView.vue";

const page = (total: number): Page<RunSummaryView> => ({
  items: [{ id: "r1", tool_name: "t", status: "succeeded", channel: "mcp" } as RunSummaryView],
  total,
  offset: 50,
  limit: 50,
});

async function mountView(url: string) {
  const router = createRouter({
    history: createMemoryHistory(),
    routes: [
      { path: "/runs", name: "runs", component: RunsView },
      { path: "/:any(.*)", component: { template: "<div />" } },
    ],
  });
  await router.push(url);
  const w = mount({ template: "<RouterView />" }, { global: { plugins: [router, createPinia()] } });
  await flushPromises();
  return w;
}

beforeEach(() => resetFreshness());
afterEach(() => vi.restoreAllMocks());

describe("RunsView (#80)", () => {
  it("re-reads on the tab's return only when the page is older than MIN_RETURN_AGE_MS, keeping page and filter", async () => {
    const list = vi.spyOn(runsApi, "page").mockResolvedValue(page(120));
    vi.spyOn(runsApi, "facet").mockResolvedValue({ field: "endpoint", values: [], truncated: false });
    await mountView("/runs?status=failed&offset=50");
    expect(list).toHaveBeenCalledTimes(1);
    const now = Date.now();
    refreshOnReturn(now);
    expect(list).toHaveBeenCalledTimes(1);
    vi.spyOn(Date, "now").mockReturnValue(now + MIN_RETURN_AGE_MS);
    refreshOnReturn(now + MIN_RETURN_AGE_MS);
    await flushPromises();
    expect(list).toHaveBeenCalledTimes(2);
    expect(list).toHaveBeenLastCalledWith({ status: "failed", limit: "50", offset: "50" }, { background: true });
  });

  it("offers the endpoints the log holds, a deleted one too, and keeps the picked one", async () => {
    vi.spyOn(runsApi, "page").mockResolvedValue(page(1));
    vi.spyOn(runsApi, "facet").mockResolvedValue({ field: "endpoint", values: [{ value: "gone", count: 3 }], truncated: false });
    const w = await mountView("/runs?endpoint=picked");
    const options = w.findAll("select")[0]!.findAll("option").map((o) => o.text());
    expect(options).toEqual(["all endpoints", "gone (3)", "picked"]);
  });
});
