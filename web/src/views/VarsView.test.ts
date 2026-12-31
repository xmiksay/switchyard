// @vitest-environment jsdom
import { flushPromises, mount } from "@vue/test-utils";
import { createPinia } from "pinia";
import { createMemoryHistory, createRouter } from "vue-router";
import { afterEach, describe, expect, it, vi } from "vitest";
import { varsApi } from "@/api";
import type { VarView } from "@/api";
import VarsView from "./VarsView.vue";

const saved = (warnings?: string[]): VarView => ({
  name: "PORT",
  scope: "personal",
  created_at: "2026-12-31T00:00:00Z",
  updated_at: "2026-12-31T00:00:00Z",
  tags: [],
  warnings,
});

async function saveValue(response: VarView) {
  vi.spyOn(varsApi, "page").mockResolvedValue({ items: [], total: 0, offset: 0, limit: 50 });
  const set = vi.spyOn(varsApi, "set").mockResolvedValue(response);
  const router = createRouter({ history: createMemoryHistory(), routes: [{ path: "/:any(.*)", component: { template: "<div />" } }] });
  const w = mount(VarsView, { global: { plugins: [router, createPinia()] } });
  await flushPromises();
  await w.find("button").trigger("click");
  await w.find("input").setValue("PORT");
  await w.find("textarea").setValue("443");
  await w.find("form").trigger("submit");
  await flushPromises();
  expect(set).toHaveBeenCalledWith("PORT", "personal", "443");
  return w;
}

describe("VarsView save", () => {
  afterEach(() => vi.restoreAllMocks());

  it("shows the server's warning for a value masking will not find (#72)", async () => {
    const w = await saveValue(saved(["the value is a number, which is never masked: run output shows it as it is"]));
    const note = w.find("[role=note]");
    expect(note.exists()).toBe(true);
    expect(note.text()).toContain("never masked");
  });

  it("drops the warning once the form opens again", async () => {
    const w = await saveValue(saved(["the value is a number, which is never masked: run output shows it as it is"]));
    await w.find("button").trigger("click");
    expect(w.find("[role=note]").exists()).toBe(false);
  });

  it("shows no warning for a maskable value", async () => {
    const w = await saveValue(saved());
    expect(w.find("[role=note]").exists()).toBe(false);
  });
});
