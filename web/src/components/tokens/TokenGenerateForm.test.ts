// @vitest-environment jsdom
import { flushPromises, mount } from "@vue/test-utils";
import { createPinia, setActivePinia } from "pinia";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { endpointsApi, tokensApi } from "@/api";
import type { TokenCreateResponse } from "@/api";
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

describe("TokenGenerateForm", () => {
  beforeEach(() => setActivePinia(createPinia()));
  afterEach(() => vi.restoreAllMocks());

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
});
