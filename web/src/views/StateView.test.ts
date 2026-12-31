// @vitest-environment jsdom
import { flushPromises, mount } from "@vue/test-utils";
import { createPinia } from "pinia";
import { createMemoryHistory, createRouter } from "vue-router";
import { afterEach, describe, expect, it, vi } from "vitest";
import { ApiError, stateApi } from "@/api";
import type { StateKeyView, StatePartitions } from "@/api";
import StateView from "./StateView.vue";

const parts: StatePartitions = {
  max_keys: 1000,
  partitions: [
    { partition: "space", kind: "space", keys: 1, writable: false },
    { partition: "personal", kind: "personal", keys: 0, writable: true },
    { partition: "draft:v1", kind: "draft", keys: 1, writable: true, version_id: "v1", object_kind: "script", slug: "sync", author: "a" },
    // A pending endpoint's or agent's layer is offered before anything wrote to it (#86).
    { partition: "draft:v2", kind: "draft", keys: 0, writable: true, version_id: "v2", object_kind: "endpoint", slug: "ops", author: "a" },
    { partition: "draft:v3", kind: "draft", keys: 0, writable: false, version_id: "v3", object_kind: "agent", slug: "triage", author: "b" },
  ],
};

const row: StateKeyView = {
  namespace: "crm",
  key: "cursor",
  mode: "value",
  version: 3,
  expires_at: null,
  updated_at: "2026-01-10T12:00:00Z",
  inherited: true,
};

async function mountView(url: string) {
  vi.spyOn(stateApi, "partitions").mockResolvedValue(parts);
  const page = vi.spyOn(stateApi, "page").mockResolvedValue({ items: [row], total: 1, offset: 0, limit: 50 });
  vi.spyOn(stateApi, "facet").mockResolvedValue({ field: "namespace", values: [{ value: row.namespace, count: 1 }], truncated: false });
  const router = createRouter({
    history: createMemoryHistory(),
    routes: [
      { path: "/state", component: StateView },
      { path: "/:any(.*)", component: { template: "<div />" } },
    ],
  });
  await router.push(url);
  const w = mount(StateView, { global: { plugins: [router, createPinia()] } });
  await flushPromises();
  return { w, page, router };
}

describe("StateView", () => {
  afterEach(() => vi.restoreAllMocks());

  it("sends the URL's partition, filter, sort and page to the server", async () => {
    const { page } = await mountView("/state?partition=draft:v1&q=cur&namespace=crm&origin=inherited&sort=updated_at&order=desc&offset=50");
    expect(page).toHaveBeenCalledWith(
      "draft:v1",
      { q: "cur", namespace: ["crm"], origin: ["inherited"], offset: "50", sort: "updated_at", order: "desc" },
      expect.anything(),
    );
  });

  it("sorts through the shared list sort: a new sort keeps the partition, drops the offset and reloads", async () => {
    const { w, router, page } = await mountView("/state?partition=personal&offset=50");
    await w.find("#state-sort").setValue("updated_at");
    await flushPromises();
    expect(router.currentRoute.value.query).toEqual({ partition: "personal", sort: "updated_at" });
    expect(page).toHaveBeenLastCalledWith("personal", { sort: "updated_at" }, expect.anything());

    await w.findAll("button").find((b) => b.text() === "ascending")!.trigger("click");
    await flushPromises();
    expect(router.currentRoute.value.query).toEqual({ partition: "personal", sort: "updated_at", order: "desc" });
    expect(page).toHaveBeenLastCalledWith("personal", { sort: "updated_at", order: "desc" }, expect.anything());
  });

  it("labels draft layers, marks inherited keys and gates 'add key' on writable", async () => {
    const { w, router, page } = await mountView("/state?partition=draft:v1");
    expect(w.findAll("#state-partition option").map((o) => o.text())).toEqual([
      "space (1)",
      "personal (yours) (0)",
      "draft · script sync · by a (1)",
      "draft · endpoint ops · by a (0)",
      "draft · agent triage · by b (0)",
    ]);
    expect(w.find("tbody").text()).toContain("inherited");
    expect(w.findAll("button").map((b) => b.text())).toContain("add key");

    await w.find("#state-partition").setValue("space");
    await flushPromises();
    expect(router.currentRoute.value.fullPath).toBe("/state");
    expect(page).toHaveBeenLastCalledWith("space", {}, expect.anything());
    expect(w.findAll("button").map((b) => b.text())).not.toContain("add key");
  });

  it("browses an empty layer of a pending endpoint and may add its first key", async () => {
    const { w, page } = await mountView("/state?partition=draft:v2");
    expect(page).toHaveBeenLastCalledWith("draft:v2", {}, expect.anything());
    expect(w.text()).not.toContain("not available");
    expect(w.text()).toContain("0 of 1000 keys");
    expect(w.findAll("button").map((b) => b.text())).toContain("add key");
  });

  it("creates a key only if absent (expected_version 0)", async () => {
    const { w } = await mountView("/state?partition=personal");
    const set = vi.spyOn(stateApi, "set").mockResolvedValue({ ...row, partition: "personal", writable: true, value: 1 });
    await w.findAll("button").find((b) => b.text() === "add key")!.trigger("click");
    await w.find("input[aria-label=namespace]").setValue("  ns ");
    await w.find("input[aria-label=key]").setValue(" k\t");
    await w.find("textarea").setValue("a: 1");
    await w.find("textarea").element.closest("form")!.dispatchEvent(new Event("submit"));
    await flushPromises();
    expect(set).toHaveBeenCalledWith({ partition: "personal", namespace: "ns", key: "k" }, { value: { a: 1 }, ttl_ms: null, expected_version: 0 });
  });

  it("keeps a new secret after a failed save, surfacing the server's 422", async () => {
    const { w } = await mountView("/state?partition=personal");
    const set = vi.spyOn(stateApi, "set").mockRejectedValue(new ApiError(422, ["the partition holds SY_STATE_MAX_KEYS keys already"]));
    await w.findAll("button").find((b) => b.text() === "add key")!.trigger("click");
    await w.find("input[aria-label=namespace]").setValue("ns");
    await w.find("input[aria-label=key]").setValue("k");
    await w.find("select[aria-label=mode]").setValue("hash");
    await w.find("input[aria-label=secret]").setValue("hunter2");
    await w.find("input[aria-label=secret]").element.closest("form")!.dispatchEvent(new Event("submit"));
    await flushPromises();
    expect(set).toHaveBeenCalledWith({ partition: "personal", namespace: "ns", key: "k" }, { hash: "hunter2", ttl_ms: null, expected_version: 0 });
    expect(w.text()).toContain("SY_STATE_MAX_KEYS");
    expect((w.find("input[aria-label=secret]").element as HTMLInputElement).value).toBe("hunter2");
  });
});
