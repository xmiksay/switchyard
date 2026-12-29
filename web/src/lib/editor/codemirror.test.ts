// @vitest-environment jsdom
import { describe, expect, it } from "vitest";
import { EditorState } from "@codemirror/state";
import { history, undo, undoDepth } from "@codemirror/commands";
import { EditorView } from "@codemirror/view";
import { externalSet, mountEditor } from "./codemirror";
import type { EditorLang } from "./lang";

describe("mountEditor", () => {
  it.each<EditorLang>(["rune", "shell", "markdown", "structured"])("loads the %s grammar and takes a value from outside", async (lang) => {
    const parent = document.createElement("div");
    document.body.appendChild(parent);
    const seen: string[] = [];
    const editor = await mountEditor(parent, { doc: "a", lang, minLines: 2, onChange: (v) => seen.push(v) });
    expect(parent.querySelector(".cm-content")?.textContent).toBe("a");
    editor.setValue("b: 1");
    expect(parent.querySelector(".cm-content")?.textContent).toBe("b: 1");
    // A value set from outside is the parent's already: it is not reported back as an edit.
    expect(seen).toEqual([]);
    EditorView.findFromDOM(parent.querySelector<HTMLElement>(".cm-editor")!)!.dispatch({ changes: { from: 0, insert: "x" } });
    expect(seen).toEqual(["xb: 1"]);
    editor.destroy();
    parent.remove();
  });
});

describe("externalSet", () => {
  it("loads a value outside undo history, so undo never empties the field", () => {
    const view = new EditorView({ state: EditorState.create({ doc: "", extensions: [history()] }) });
    view.dispatch(externalSet(view.state, "loaded")!);
    expect(view.state.doc.toString()).toBe("loaded");
    expect(undoDepth(view.state)).toBe(0);
    view.dispatch({ changes: { from: 6, insert: "!" } });
    undo(view);
    expect(view.state.doc.toString()).toBe("loaded");
    view.destroy();
  });

  it("does nothing when the value is already there", () => {
    expect(externalSet(EditorState.create({ doc: "same" }), "same")).toBeNull();
  });
});
