// @vitest-environment jsdom
import { enableAutoUnmount, flushPromises, mount } from "@vue/test-utils";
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
  const w = mount({ template: "<RouterView />" }, { global: { plugins: [router, createPinia()] }, attachTo: document.body });
  await flushPromises();
  return { w, router };
}

enableAutoUnmount(afterEach);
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
    expect(list).toHaveBeenLastCalledWith({ status: ["failed"], offset: "50" }, { background: true });
  });

  it("filters by status and the endpoints the log holds — a deleted one too — without free text", async () => {
    const list = vi.spyOn(runsApi, "page").mockResolvedValue(page(1));
    const facet = vi.spyOn(runsApi, "facet").mockResolvedValue({ field: "endpoint", values: [{ value: "gone", count: 3 }], truncated: false });
    const { w, router } = await mountView("/runs?endpoint=picked&q=ignored");
    expect(list).toHaveBeenCalledWith({ endpoint: ["picked"] }, { background: false });
    expect(facet).toHaveBeenCalledWith("endpoint", {}, { background: false });
    const box = w.find("input[role=combobox]");
    await box.trigger("focus");
    expect(w.findAll("[role=option]").map((o) => o.text())).toEqual(["status:", "endpoint:"]);
    await box.setValue("endpoint:");
    expect(w.findAll("[role=option]").map((o) => o.findAll("span").map((s) => s.text()).join(" "))).toEqual(["gone 3"]);
    await box.trigger("keydown", { key: "Enter" });
    await flushPromises();
    expect(router.currentRoute.value.query).toEqual({ endpoint: ["picked", "gone"] });
    // Free text is no filter here: typing it sets no `q`.
    await box.setValue("fail");
    await flushPromises();
    expect(router.currentRoute.value.query).toEqual({ endpoint: ["picked", "gone"] });
  });
});
