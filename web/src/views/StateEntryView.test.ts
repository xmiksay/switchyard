// @vitest-environment jsdom
import { flushPromises, mount } from "@vue/test-utils";
import { createPinia } from "pinia";
import { createMemoryHistory, createRouter } from "vue-router";
import { afterEach, describe, expect, it, vi } from "vitest";
import { api, ApiError, stateApi } from "@/api";
import type { StateEntry } from "@/api";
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
  writable: true,
  value: { page: 7 },
  ...over,
});

const DAY = 86_400_000;
const addr = { partition: "space", namespace: "crm", key: "cursor" };

async function mountView(e: StateEntry | ApiError) {
  const get = e instanceof ApiError ? vi.spyOn(stateApi, "get").mockRejectedValue(e) : vi.spyOn(stateApi, "get").mockResolvedValue(e);
  const partitions = vi.spyOn(stateApi, "partitions");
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
  return { w, get, partitions };
}

const buttons = (w: Awaited<ReturnType<typeof mountView>>["w"]) => w.findAll("button").map((b) => b.text());

describe("StateEntryView", () => {
  afterEach(() => vi.restoreAllMocks());

  it("never shows a hash entry's value, nor an editor for it: only replace and delete", async () => {
    const { w, get } = await mountView(entry({ mode: "hash", value: undefined }));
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
    const { w, partitions } = await mountView(entry({ writable: false }));
    expect(w.text()).toContain("page");
    expect(w.text()).toContain("Read-only for you: the space's state is changed by an admin.");
    expect(buttons(w)).not.toContain("edit value");
    expect(buttons(w)).not.toContain("delete key");
    expect(buttons(w)).not.toContain("apply");
    expect(partitions).not.toHaveBeenCalled();
  });

  it("sends the loaded version and asks for a reload on a 409", async () => {
    const { w, get } = await mountView(entry());
    const set = vi.spyOn(stateApi, "set").mockRejectedValue(new ApiError(409, ["the entry changed since expected_version; read it again"]));
    await w.findAll("button").find((b) => b.text() === "edit value")!.trigger("click");
    await w.find("textarea").setValue('{"page": 8}');
    await w.find("textarea").element.closest("form")!.dispatchEvent(new Event("submit"));
    await flushPromises();
    expect(set).toHaveBeenCalledWith({ partition: "space", namespace: "crm", key: "cursor" }, { value_json: '{"page": 8}', expected_version: 4 });
    expect(w.find("[role=alert]").text()).toContain(STALE_MESSAGE);

    get.mockResolvedValue(entry({ version: 6, value: { page: 9 } }));
    await w.findAll("button").find((b) => b.text() === "reload")!.trigger("click");
    await flushPromises();
    expect(get).toHaveBeenCalledTimes(2);
    expect(w.find("[role=alert]").exists()).toBe(false);
    expect(w.text()).toContain("9");
  });

  it("re-times with the loaded version, null for no expiry", async () => {
    const { w } = await mountView(entry({ expires_at: "2030-01-01T00:00:00Z" }));
    const retime = vi.spyOn(stateApi, "retime").mockResolvedValue(entry({ version: 5 }));
    await w.find("select[aria-label=expiry]").setValue("none");
    await w.findAll("button").find((b) => b.text() === "apply")!.element.closest("form")!.dispatchEvent(new Event("submit"));
    await flushPromises();
    expect(retime).toHaveBeenCalledWith({ partition: "space", namespace: "crm", key: "cursor" }, null, 4);
  });

  it("prefills the expiry from expires_at and applies only once changed", async () => {
    const { w } = await mountView(entry({ expires_at: new Date(Date.now() + 30 * DAY).toISOString() }));
    const apply = () => w.findAll("button").find((b) => b.text() === "apply")!;
    expect((w.find("select[aria-label=expiry]").element as HTMLSelectElement).value).toBe("in");
    expect((w.find("input[aria-label='TTL amount']").element as HTMLInputElement).value).toBe("30");
    expect((w.find("select[aria-label='TTL unit']").element as HTMLSelectElement).value).toBe("d");
    expect(apply().attributes("disabled")).toBeDefined();

    const retime = vi.spyOn(stateApi, "retime").mockResolvedValue(entry({ version: 5 }));
    await w.find("input[aria-label='TTL amount']").setValue("31");
    expect(apply().attributes("disabled")).toBeUndefined();
    apply().element.closest("form")!.dispatchEvent(new Event("submit"));
    await flushPromises();
    expect(retime).toHaveBeenCalledWith(addr, 31 * DAY, 4);
  });

  it("keeps the new secret after a failed replace and surfaces a 422", async () => {
    const { w } = await mountView(entry({ mode: "hash", value: undefined }));
    vi.spyOn(stateApi, "set").mockRejectedValue(new ApiError(422, ["the draft layer holds SY_STATE_MAX_KEYS keys already"]));
    await w.find("input[type=password]").setValue("hunter2");
    await w.find("input[type=password]").element.closest("form")!.dispatchEvent(new Event("submit"));
    await flushPromises();
    expect(w.text()).toContain("SY_STATE_MAX_KEYS");
    expect((w.find("input[type=password]").element as HTMLInputElement).value).toBe("hunter2");
  });

  it("shows that the entry no longer exists on a 404, loading or writing", async () => {
    const { w: missing } = await mountView(new ApiError(404, ["not found"]));
    expect(missing.find("[data-test=gone]").exists()).toBe(true);

    const { w } = await mountView(entry());
    vi.spyOn(stateApi, "remove").mockRejectedValue(new ApiError(404, ["not found"]));
    await w.findAll("button").find((b) => b.text() === "delete key")!.trigger("click");
    await w.findAll("button").find((b) => b.text() === "click again to confirm")!.trigger("click");
    await flushPromises();
    expect(w.find("[data-test=gone]").exists()).toBe(true);
  });

  it("deletes at the loaded version and asks for a reload on a 409, keeping the entry", async () => {
    const { w } = await mountView(entry());
    const remove = vi.spyOn(stateApi, "remove").mockRejectedValue(new ApiError(409, ["the entry changed since expected_version; read it again"]));
    await w.findAll("button").find((b) => b.text() === "delete key")!.trigger("click");
    await w.findAll("button").find((b) => b.text() === "click again to confirm")!.trigger("click");
    await flushPromises();
    expect(remove).toHaveBeenCalledWith(addr, 4);
    expect(w.find("[role=alert]").text()).toContain(STALE_MESSAGE);
    expect(w.find("[data-test=gone]").exists()).toBe(false);
    expect(w.text()).toContain("cursor");
    expect(buttons(w)).toContain("delete key");
  });

  it("sends DELETE's expected_version as a query parameter", async () => {
    const del = vi.spyOn(api, "delete").mockResolvedValue(undefined);
    await stateApi.remove(addr, 4);
    await stateApi.remove(addr);
    expect(del.mock.calls[0]![0]).toBe("/api/state/entry?partition=space&namespace=crm&key=cursor&expected_version=4");
    expect(del.mock.calls[1]![0]).toBe("/api/state/entry?partition=space&namespace=crm&key=cursor");
  });

  it("always sends ttl_ms on PATCH, null for no expiry", async () => {
    const patch = vi.spyOn(api, "withSource").mockResolvedValue({ body: entry(), text: "{}" });
    await stateApi.retime(addr, null);
    expect(patch).toHaveBeenCalledWith("PATCH", expect.stringContaining("/api/state/entry?"), { ttl_ms: null, expected_version: undefined });
    expect(Object.keys(patch.mock.calls[0]![2] as object)).toContain("ttl_ms");
  });

  it("shows, edits and sends an integer beyond 2^53 exactly", async () => {
    const BIG = "12345678901234567891";
    // Above 2^53 yet within u64, so the server keeps it exact too.
    const NEXT = "9007199254740993";
    const json = (version: number, value: string) =>
      `{"expires_at":null,"inherited":false,"key":"cursor","mode":"value","namespace":"crm","partition":"space","updated_at":"2026-01-10T12:00:00Z","value":${value},"version":${version},"writable":true}`;
    const fetch = vi.fn<(url: string, init: RequestInit) => Promise<Response>>(() => Promise.resolve(new Response(json(4, `{"id":${BIG}}`), { status: 200 })));
    vi.stubGlobal("fetch", fetch);
    try {
      const router = createRouter({ history: createMemoryHistory(), routes: [
          { path: "/state/entry", component: StateEntryView },
          { path: "/:any(.*)", component: { template: "<div />" } },
        ],
      });
      await router.push("/state/entry?partition=space&namespace=crm&key=cursor");
      const w = mount(StateEntryView, { global: { plugins: [router, createPinia()] } });
      await flushPromises();
      expect(w.find("[data-test=exact-value]").text()).toContain(BIG);

      await w.findAll("button").find((b) => b.text() === "edit value")!.trigger("click");
      expect((w.find("textarea").element as HTMLTextAreaElement).value).toBe(`{\n  "id": ${BIG}\n}`);
      fetch.mockResolvedValueOnce(new Response(json(5, `{"id":${NEXT}}`), { status: 200 }));
      await w.find("textarea").setValue(`{"id": ${NEXT}}`);
      await w.find("textarea").element.closest("form")!.dispatchEvent(new Event("submit"));
      await flushPromises();
      const [url, init] = fetch.mock.calls[1]!;
      expect(url).toBe("/api/state/entry?partition=space&namespace=crm&key=cursor");
      expect(init.method).toBe("PUT");
      expect(init.body).toBe(`{"value":{"id": ${NEXT}},"expected_version":4}`);
      expect(w.find("[data-test=exact-value]").text()).toContain(NEXT);
    } finally {
      vi.unstubAllGlobals();
    }
  });
});
