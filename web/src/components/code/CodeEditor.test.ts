// @vitest-environment jsdom
import { flushPromises, mount } from "@vue/test-utils";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { EditorHandle, EditorOptions } from "@/lib/editor/codemirror";

const mounted = vi.hoisted(() => ({ resolve: null as ((h: EditorHandle) => void) | null, opts: null as EditorOptions | null }));
vi.mock("@/lib/editor/codemirror", () => ({
  mountEditor: (_host: HTMLElement, opts: EditorOptions) => {
    mounted.opts = opts;
    return new Promise<EditorHandle>((resolve) => (mounted.resolve = resolve));
  },
}));

import CodeEditor from "./CodeEditor.vue";

describe("CodeEditor", () => {
  afterEach(() => {
    vi.unstubAllEnvs();
    mounted.resolve = null;
    mounted.opts = null;
  });

  it("takes a value set while the editor chunk was loading", async () => {
    vi.stubEnv("MODE", "production");
    const w = mount(CodeEditor, { props: { modelValue: "first", lang: "shell" } });
    await vi.waitFor(() => expect(mounted.resolve).not.toBeNull());
    expect(mounted.opts?.doc).toBe("first");
    await w.setProps({ modelValue: "loaded later" });
    const handle = { setValue: vi.fn(), destroy: vi.fn() };
    mounted.resolve!(handle);
    await flushPromises();
    expect(handle.setValue).toHaveBeenLastCalledWith("loaded later");
    await w.setProps({ modelValue: "typed" });
    expect(handle.setValue).toHaveBeenLastCalledWith("typed");
  });

  it("edits the value in the textarea fallback and marks a parse error once the parser is loaded", async () => {
    const w = mount(CodeEditor, { props: { modelValue: "a: 1", lang: "structured" } });
    await w.find("textarea").setValue("a: [");
    expect(w.emitted("update:modelValue")?.at(-1)).toEqual(["a: ["]);
    await w.setProps({ modelValue: "a: [" });
    await vi.waitFor(() => expect(w.find("[role=alert]").exists()).toBe(true));
    expect(w.find("[role=alert]").text()).toMatch(/not valid YAML or JSON — line 1/);
    await w.setProps({ modelValue: "a: 1" });
    expect(w.find("[role=alert]").exists()).toBe(false);
  });
});
