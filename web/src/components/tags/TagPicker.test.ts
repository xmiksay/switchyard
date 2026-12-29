// @vitest-environment jsdom
import { flushPromises, mount } from "@vue/test-utils";
import { createPinia } from "pinia";
import { afterEach, describe, expect, it, vi } from "vitest";
import { tagsApi } from "@/api";
import TagPicker from "./TagPicker.vue";

afterEach(() => vi.restoreAllMocks());

async function mountPicker(modelValue: string[]) {
  vi.spyOn(tagsApi, "list").mockResolvedValue([
    { slug: "crm", name: "CRM", description: "", color: "#ffff00" },
    { slug: "mail", name: "Mail", description: "", color: null },
  ]);
  const wrapper = mount(TagPicker, {
    props: { modelValue },
    global: { plugins: [createPinia()], stubs: { RouterLink: true } },
  });
  await flushPromises();
  return wrapper;
}

describe("TagPicker", () => {
  it("picks an existing tag by name", async () => {
    const wrapper = await mountPicker([]);
    const input = wrapper.find("input");
    await input.setValue("ma");
    await input.trigger("keydown", { key: "Enter" });
    expect(wrapper.emitted("update:modelValue")).toEqual([[["mail"]]]);
  });

  it("never creates a tag from free text", async () => {
    const wrapper = await mountPicker([]);
    const input = wrapper.find("input");
    await input.setValue("newtag");
    await input.trigger("keydown", { key: "Enter" });
    expect(wrapper.emitted("update:modelValue")).toBeUndefined();
  });

  it("shows chosen tags with computed text colour, hides unknown ones and removes one", async () => {
    const wrapper = await mountPicker(["crm", "gone"]);
    expect(wrapper.text()).toContain("CRM");
    expect(wrapper.text()).not.toContain("gone");
    const chip = wrapper.find("span[title]");
    expect(chip.attributes("style")).toContain("color: rgb(0, 0, 0)");
    await wrapper.find('button[aria-label="remove tag CRM"]').trigger("click");
    expect(wrapper.emitted("update:modelValue")).toEqual([[["gone"]]]);
  });
});
