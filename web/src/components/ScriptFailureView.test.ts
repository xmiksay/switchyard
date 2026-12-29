// @vitest-environment jsdom
import { flushPromises, mount } from "@vue/test-utils";
import { createMemoryHistory, createRouter } from "vue-router";
import { defineComponent, h } from "vue";
import { describe, expect, it } from "vitest";
import { takeHandedMark } from "@/lib/editor/marks";
import ScriptFailureView from "./ScriptFailureView.vue";

const Empty = defineComponent({ render: () => h("div") });

async function mountView() {
  const router = createRouter({
    history: createMemoryHistory(),
    routes: [
      { path: "/scripts/s", component: Empty },
      { path: "/scripts/s/edit", component: Empty },
    ],
  });
  await router.push("/scripts/s");
  const w = mount(ScriptFailureView, {
    props: { source: "let a = 1;\nboom();", failure: { kind: "runtime_error", message: "boom", line: 2, column: 1 }, editTo: "/scripts/s/edit" },
    global: { plugins: [router] },
  });
  return { w, router };
}

describe("ScriptFailureView", () => {
  it("hands the failure to the edit form once, on a plain click", async () => {
    const { w, router } = await mountView();
    await w.find("a").trigger("click", { button: 0 });
    await flushPromises();
    expect(router.currentRoute.value.path).toBe("/scripts/s/edit");
    expect(takeHandedMark("/scripts/s/edit")).toEqual({ line: 2, column: 1, message: "runtime error: boom" });
    expect(takeHandedMark("/scripts/s/edit")).toBeNull();
  });

  it("hands nothing over for a click that opens another tab", async () => {
    const { w } = await mountView();
    // jsdom would follow the link itself (the router leaves a modified click to the browser).
    w.find("a").element.addEventListener("click", (e) => e.preventDefault());
    await w.find("a").trigger("click", { button: 0, ctrlKey: true });
    expect(takeHandedMark("/scripts/s/edit")).toBeNull();
  });
});
