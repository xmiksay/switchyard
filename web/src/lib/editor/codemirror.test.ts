// @vitest-environment jsdom
import { describe, expect, it } from "vitest";
import { mountEditor } from "./codemirror";
import type { EditorLang } from "./lang";

describe("mountEditor", () => {
  it.each<EditorLang>(["rune", "shell", "markdown", "structured"])("loads the %s grammar and edits", async (lang) => {
    const parent = document.createElement("div");
    document.body.appendChild(parent);
    const seen: string[] = [];
    const editor = await mountEditor(parent, { doc: "a", lang, minLines: 2, onChange: (v) => seen.push(v) });
    expect(parent.querySelector(".cm-content")?.textContent).toBe("a");
    editor.setValue("b: 1");
    expect(parent.querySelector(".cm-content")?.textContent).toBe("b: 1");
    expect(seen).toEqual(["b: 1"]);
    editor.destroy();
    parent.remove();
  });
});
