// @vitest-environment jsdom
import { flushPromises, mount } from "@vue/test-utils";
import { createPinia } from "pinia";
import { createMemoryHistory, createRouter } from "vue-router";
import { afterEach, describe, expect, it, vi } from "vitest";
import { ApiError, stateApi } from "@/api";
import type { StateEntry, StatePartitions } from "@/api";
import { STALE_MESSAGE } from "@/lib/state";
import StateEntryView from "./StateEntryView.vue";

const entry = (over: Partial<StateEntry> = {}): StateEntry => ({
  partition: "space",
  namespace: "crm",
  key: "cursor",
  mode: "value",
  version: 4,
  expires_at: null,
  updated_at: "2026-01-10T12:00:00Z",
  inherited: false,
  value: { page: 7 },
  ...over,
});

const parts = (writable: boolean): StatePartitions => ({
  max_keys: 1000,
  partitions: [{ partition: "space", kind: "space", keys: 1, writable }],
});

async function mountView(e: StateEntry, writable: boolean) {
  const get = vi.spyOn(stateApi, "get").mockResolvedValue(e);
  vi.spyOn(stateApi, "partitions").mockResolvedValue(parts(writable));
  const router = createRouter({
    history: createMemoryHistory(),
    routes: [
      { path: "/state/entry", component: StateEntryView },
      { path: "/:any(.*)", component: { template: "<div />" } },
    ],
  });
  await router.push("/state/entry?partition=space&namespace=crm&key=cursor");
  const w = mount(StateEntryView, { global: { plugins: [router, createPinia()] } });
  await flushPromises();
  return { w, get };
}

const buttons = (w: Awaited<ReturnType<typeof mountView>>["w"]) => w.findAll("button").map((b) => b.text());

describe("StateEntryView", () => {
  afterEach(() => vi.restoreAllMocks());

  it("never shows a hash entry's value, nor an editor for it: only replace and delete", async () => {
    const { w, get } = await mountView(entry({ mode: "hash", value: undefined }), true);
    expect(get).toHaveBeenCalledWith({ partition: "space", namespace: "crm", key: "cursor" }, expect.anything());
    expect(w.find("[data-test=hash-hidden]").exists()).toBe(true);
    expect(w.find("textarea").exists()).toBe(false);
    expect(buttons(w)).not.toContain("edit value");
    expect(w.find("input[type=password]").exists()).toBe(true);
    expect(buttons(w)).toEqual(expect.arrayContaining(["replace secret", "delete key"]));

    const set = vi.spyOn(stateApi, "set").mockResolvedValue(entry({ mode: "hash", value: undefined, version: 5 }));
    await w.find("input[type=password]").setValue("hunter2");
    await w.find("input[type=password]").element.closest("form")!.dispatchEvent(new Event("submit"));
    await flushPromises();
    expect(set).toHaveBeenCalledWith({ partition: "space", namespace: "crm", key: "cursor" }, { hash: "hunter2", expected_version: 4 });
    expect((w.find("input[type=password]").element as HTMLInputElement).value).toBe("");
  });

  it("shows a read-only partition's value without any edit control", async () => {
    const { w } = await mountView(entry(), false);
    expect(w.text()).toContain("page");
    expect(w.text()).toContain("Read-only for you");
    expect(buttons(w)).not.toContain("edit value");
    expect(buttons(w)).not.toContain("delete key");
    expect(buttons(w)).not.toContain("apply");
  });

  it("sends the loaded version and asks for a reload on a 409", async () => {
    const { w, get } = await mountView(entry(), true);
    const set = vi.spyOn(stateApi, "set").mockRejectedValue(new ApiError(409, ["the entry changed since expected_version; read it again"]));
    await w.findAll("button").find((b) => b.text() === "edit value")!.trigger("click");
    await w.find("textarea").setValue('{"page": 8}');
    await w.find("textarea").element.closest("form")!.dispatchEvent(new Event("submit"));
    await flushPromises();
    expect(set).toHaveBeenCalledWith({ partition: "space", namespace: "crm", key: "cursor" }, { value: { page: 8 }, expected_version: 4 });
    expect(w.find("[role=alert]").text()).toContain(STALE_MESSAGE);

    get.mockResolvedValue(entry({ version: 6, value: { page: 9 } }));
    await w.findAll("button").find((b) => b.text() === "reload")!.trigger("click");
    await flushPromises();
    expect(get).toHaveBeenCalledTimes(2);
    expect(w.find("[role=alert]").exists()).toBe(false);
    expect(w.text()).toContain("9");
  });

  it("re-times with the loaded version, null for no expiry", async () => {
    const { w } = await mountView(entry({ expires_at: "2030-01-01T00:00:00Z" }), true);
    const retime = vi.spyOn(stateApi, "retime").mockResolvedValue(entry({ version: 5 }));
    await w.find("select[aria-label=expiry]").setValue("none");
    await w.findAll("button").find((b) => b.text() === "apply")!.element.closest("form")!.dispatchEvent(new Event("submit"));
    await flushPromises();
    expect(retime).toHaveBeenCalledWith({ partition: "space", namespace: "crm", key: "cursor" }, null, 4);
  });
});
