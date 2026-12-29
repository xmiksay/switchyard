// @vitest-environment jsdom
import { flushPromises, mount } from "@vue/test-utils";
import { createPinia, setActivePinia } from "pinia";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { endpointsApi, tokensApi } from "@/api";
import type { EndpointView, TokenCreateResponse } from "@/api";
import { installRefreshOnReturn, MIN_RETURN_AGE_MS, resetFreshness } from "@/lib/freshness";
import TokenGenerateForm from "./TokenGenerateForm.vue";

const minted: TokenCreateResponse = {
  id: "t1",
  token: "sy_x",
  token_prefix: "sy_x",
  label: "cp",
  expires_at: null,
  endpoints: [],
  control_plane: true,
};

const ep = (slug: string) => ({ slug }) as EndpointView;

async function picker() {
  const w = mount(TokenGenerateForm);
  await flushPromises();
  await w.find('input[value="specific"]').setValue(true);
  return w;
}

describe("TokenGenerateForm", () => {
  beforeEach(() => {
    resetFreshness();
    setActivePinia(createPinia());
  });
  afterEach(() => {
    vi.useRealTimers();
    vi.restoreAllMocks();
  });

  it("a control-plane token hides the endpoint grants and sends none", async () => {
    vi.spyOn(endpointsApi, "list").mockResolvedValue([]);
    const create = vi.spyOn(tokensApi, "create").mockResolvedValue(minted);
    const w = mount(TokenGenerateForm);
    await flushPromises();
    expect(w.text()).toContain("specific endpoints");

    await w.find('input[value="specific"]').setValue(true);
    await w.find('input[value="control_plane"]').setValue(true);
    expect(w.text()).not.toContain("specific endpoints");

    await w.find('input[placeholder="laptop-claude-desktop"]').setValue("cp");
    await w.find("form").trigger("submit");
    await flushPromises();
    expect(create).toHaveBeenCalledWith(
      expect.objectContaining({ control_plane: true, endpoints: [] }),
    );
  });

  // #47: an endpoint created elsewhere (over MCP) shows in the picker without a reload.
  it("shows an endpoint created meanwhile after a remount", async () => {
    const list = vi.spyOn(endpointsApi, "list").mockResolvedValueOnce([ep("a")]);
    const first = await picker();
    expect(first.text()).not.toContain("fresh");
    first.unmount();

    list.mockResolvedValueOnce([ep("a"), ep("fresh")]);
    const second = await picker();
    expect(second.text()).toContain("fresh");
  });

  it("shows an endpoint created meanwhile after the tab comes back", async () => {
    vi.useFakeTimers({ toFake: ["Date"] });
    installRefreshOnReturn();
    const list = vi.spyOn(endpointsApi, "list").mockResolvedValueOnce([ep("a")]);
    const w = await picker();
    expect(w.text()).not.toContain("fresh");

    list.mockResolvedValueOnce([ep("a"), ep("fresh")]);
    vi.setSystemTime(Date.now() + MIN_RETURN_AGE_MS + 1);
    window.dispatchEvent(new Event("focus"));
    await flushPromises();
    expect(w.text()).toContain("fresh");
  });
});
