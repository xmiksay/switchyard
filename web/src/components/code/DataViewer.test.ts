// @vitest-environment jsdom
import { flushPromises, mount } from "@vue/test-utils";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { setDataFormat } from "@/composables/useDataFormat";
import { memoryStorage } from "@/test/storage";
import DataViewer from "./DataViewer.vue";

const value = { source: "let a = 1;\na", count: 2 };

describe("DataViewer", () => {
  beforeEach(() => vi.stubGlobal("localStorage", memoryStorage()));
  afterEach(() => {
    setDataFormat("yaml");
    vi.unstubAllGlobals();
    vi.restoreAllMocks();
  });

  it("shows YAML by default, a multi-line string as written", async () => {
    const w = mount(DataViewer, { props: { value } });
    await flushPromises();
    expect(w.find("pre").text()).toBe("count: 2\nsource: |-\n  let a = 1;\n  a");
  });

  it("switches to JSON and remembers it", async () => {
    const w = mount(DataViewer, { props: { value } });
    await w.findAll("button").find((b) => b.text() === "json")!.trigger("click");
    await flushPromises();
    expect(w.find("pre").text()).toBe(JSON.stringify({ count: 2, source: "let a = 1;\na" }, null, 2));
    expect(localStorage.getItem("sy.dataFormat")).toBe("json");
    const again = mount(DataViewer, { props: { value } });
    expect(again.find("pre").text().startsWith("{")).toBe(true);
  });

  it("copies JSON from the YAML view", async () => {
    const writeText = vi.fn().mockResolvedValue(undefined);
    Object.defineProperty(navigator, "clipboard", { value: { writeText }, configurable: true });
    const w = mount(DataViewer, { props: { value } });
    await w.findAll("button").find((b) => b.text() === "copy json")!.trigger("click");
    expect(writeText).toHaveBeenCalledWith(JSON.stringify({ count: 2, source: "let a = 1;\na" }, null, 2));
  });

  it("highlights once the grammars load", async () => {
    const w = mount(DataViewer, { props: { value } });
    await vi.waitFor(() => expect(w.find("pre").html()).toContain("hljs-"));
  });
});
