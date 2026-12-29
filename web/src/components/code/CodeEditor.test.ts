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
    const handle = { setValue: vi.fn(), setMarks: vi.fn(), destroy: vi.fn() };
    mounted.resolve!(handle);
    await flushPromises();
    expect(handle.setValue).toHaveBeenLastCalledWith("loaded later");
    await w.setProps({ modelValue: "typed" });
    expect(handle.setValue).toHaveBeenLastCalledWith("typed");
  });

  it("puts marks from outside on the editor once it is ready, and later ones too", async () => {
    vi.stubEnv("MODE", "production");
    const mark = { line: 2, column: 3, message: "runtime error: boom" };
    const w = mount(CodeEditor, { props: { modelValue: "a\nbcd", lang: "rune", marks: [mark] } });
    await vi.waitFor(() => expect(mounted.resolve).not.toBeNull());
    const handle = { setValue: vi.fn(), setMarks: vi.fn(), destroy: vi.fn() };
    mounted.resolve!(handle);
    await flushPromises();
    expect(handle.setMarks).toHaveBeenCalledWith([mark]);
    await w.setProps({ marks: [] });
    expect(handle.setMarks).toHaveBeenLastCalledWith([]);
  });

  it("edits the value in the textarea fallback", async () => {
    const w = mount(CodeEditor, { props: { modelValue: "a: 1", lang: "structured" } });
    expect((w.find("textarea").element as HTMLTextAreaElement).value).toBe("a: 1");
    await w.find("textarea").setValue("a: [");
    expect(w.emitted("update:modelValue")?.at(-1)).toEqual(["a: ["]);
    await w.setProps({ modelValue: "loaded" });
    expect((w.find("textarea").element as HTMLTextAreaElement).value).toBe("loaded");
  });
});
