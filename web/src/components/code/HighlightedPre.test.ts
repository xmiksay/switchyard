// @vitest-environment jsdom
import { flushPromises, mount } from "@vue/test-utils";
import { describe, expect, it, vi } from "vitest";

const highlightSegments = vi.hoisted(() => vi.fn(async (segs: { text: string }[]) => `<b>${segs.map((s) => s.text).join("")}</b>`));
vi.mock("@/lib/highlight", () => ({ highlightSegments, escapeHtml: (s: string) => s }));

import HighlightedPre from "./HighlightedPre.vue";

describe("HighlightedPre", () => {
  it("keeps the highlighted HTML when equal segments come again", async () => {
    const w = mount(HighlightedPre, { props: { segments: [{ text: "a: 1\n", lang: "yaml" as const }] } });
    await flushPromises();
    expect(w.find("b").exists()).toBe(true);
    await w.setProps({ segments: [{ text: "a: 1\n", lang: "yaml" as const }] });
    expect(w.find("b").exists()).toBe(true);
    expect(highlightSegments).toHaveBeenCalledTimes(1);
    await w.setProps({ segments: [{ text: "a: 2\n", lang: "yaml" as const }] });
    await flushPromises();
    expect(w.find("b").text()).toBe("a: 2");
    expect(highlightSegments).toHaveBeenCalledTimes(2);
  });
});
