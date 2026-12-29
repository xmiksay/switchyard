// @vitest-environment jsdom
import { flushPromises, mount } from "@vue/test-utils";
import { createMemoryHistory, createRouter } from "vue-router";
import { afterEach, describe, expect, it, vi } from "vitest";
import { agentsApi } from "@/api";
import type { AgentView } from "@/api";
import AgentTestPanel from "./AgentTestPanel.vue";

const agent = {
  slug: "sy-test-agent",
  scope: "personal",
  model: "sonnet",
  max_budget_usd: 1,
  prompt_template: "Say {{word}} {{times}} times.",
  params: [
    { name: "word", type: "string", required: true, pattern: "[a-z]+" },
    { name: "times", type: "integer", default: 2 },
    { name: "loud", type: "boolean" },
  ],
  skills: ["review", "triage"],
  runner: { labels: [] },
  max_duration_ms: 60000,
  queue_ttl_ms: 60000,
} as unknown as AgentView;

function mountPanel() {
  const router = createRouter({ history: createMemoryHistory(), routes: [{ path: "/:any(.*)", component: { template: "<div />" } }] });
  return mount(AgentTestPanel, { props: { agent }, global: { plugins: [router] } });
}

describe("AgentTestPanel", () => {
  afterEach(() => vi.restoreAllMocks());

  it("offers the agent's own skills plus none", () => {
    const w = mountPanel();
    const options = w.find("[data-test=skill]").findAll("option").map((o) => [o.attributes("value"), o.text()]);
    expect(options).toEqual([
      ["", "none"],
      ["review", "review"],
      ["triage", "triage"],
    ]);
  });

  it("prefills defaults, blocks a missing required param and sends typed params as vars", async () => {
    const preview = vi.spyOn(agentsApi, "preview").mockResolvedValue({ ok: false, error: "x" });
    const w = mountPanel();
    expect((w.find("#param-times").element as HTMLInputElement).value).toBe("2");
    expect(w.find("[data-param=word]").text()).toContain("required");
    const previewButton = w.findAll("button").find((b) => b.text() === "preview")!;
    expect(previewButton.attributes("disabled")).toBeDefined();

    await w.find("#param-word").setValue("Kolo");
    expect(w.find("[data-param=word] [data-warning]").text()).toContain("may not match [a-z]+");
    expect(previewButton.attributes("disabled")).toBeUndefined();
    expect(w.findAll("button").find((b) => b.text() === "run on a runner")!.attributes("disabled")).toBeUndefined();
    await w.find("#param-word").setValue("kolo");
    expect(w.find("[data-param=word] [data-warning]").exists()).toBe(false);
    await w.find("#param-loud").setValue(true);
    await w.find("[data-test=skill]").setValue("review");
    expect(w.text()).toContain("/review Say kolo 2 times.");

    await previewButton.trigger("click");
    await flushPromises();
    expect(preview).toHaveBeenCalledWith("sy-test-agent", {
      prompt: undefined,
      skill: "review",
      vars: { word: "kolo", times: 2, loud: true },
    });
  });
});
