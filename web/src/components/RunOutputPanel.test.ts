// @vitest-environment jsdom
import { flushPromises, mount } from "@vue/test-utils";
import { afterEach, describe, expect, it, vi } from "vitest";
import { runsApi } from "@/api";
import type { RunOutputLine } from "@/api";
import RunOutputPanel from "./RunOutputPanel.vue";

const line: RunOutputLine = { seq: 1, stream: "agent", line: '{"type":"system"}' };

describe("RunOutputPanel", () => {
  afterEach(() => vi.restoreAllMocks());

  it("reads nothing while collapsed, then the asked streams once opened", async () => {
    const output = vi.spyOn(runsApi, "output").mockResolvedValue([line]);
    const w = mount(RunOutputPanel, {
      props: { runId: "r1", live: false, streams: ["agent", "stderr"], title: "Surový výstup", collapsed: true },
    });
    await flushPromises();
    expect(w.text()).toContain("Surový výstup");
    expect(w.find("details").attributes("open")).toBeUndefined();
    expect(output).not.toHaveBeenCalled();

    const details = w.find("details");
    (details.element as HTMLDetailsElement).open = true;
    await details.trigger("toggle");
    await flushPromises();
    expect(output).toHaveBeenCalledWith("r1", 0, ["agent", "stderr"], 1000);
    expect(w.find("pre").text()).toContain('{"type":"system"}');
  });

  it("reads at once and hides itself without output when not collapsible", async () => {
    const output = vi.spyOn(runsApi, "output").mockResolvedValue([]);
    const w = mount(RunOutputPanel, { props: { runId: "r2", live: false } });
    await flushPromises();
    expect(output).toHaveBeenCalledWith("r2", 0, undefined, 1000);
    expect(w.html()).not.toContain("live output");
  });
});
