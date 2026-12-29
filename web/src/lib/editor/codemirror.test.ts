// @vitest-environment jsdom
import { describe, expect, it } from "vitest";
import { EditorState } from "@codemirror/state";
import { history, undo, undoDepth } from "@codemirror/commands";
import { EditorView } from "@codemirror/view";
import { forEachDiagnostic } from "@codemirror/lint";
import { cspNonce, externalSet, mountEditor } from "./codemirror";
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

describe("setMarks", () => {
  it("shows a failure from outside as a diagnostic on its line", async () => {
    const parent = document.createElement("div");
    document.body.appendChild(parent);
    const editor = await mountEditor(parent, { doc: "let a = 1;\nboom();", lang: "rune", minLines: 2, onChange: () => {} });
    editor.setMarks([{ line: 2, column: 1, message: "runtime error: boom" }]);
    const view = EditorView.findFromDOM(parent.querySelector<HTMLElement>(".cm-editor")!)!;
    const found: { from: number; to: number; message: string }[] = [];
    forEachDiagnostic(view.state, (d, from, to) => found.push({ from, to, message: d.message }));
    expect(found).toEqual([{ from: 11, to: 18, message: "runtime error: boom" }]);
    editor.setMarks([]);
    let left = 0;
    forEachDiagnostic(view.state, () => left++);
    expect(left).toBe(0);
    editor.destroy();
    parent.remove();
  });
});

describe("cspNonce", () => {
  it("puts the page's CSP nonce on the editor's style element", async () => {
    const meta = Object.assign(document.createElement("meta"), { name: "csp-nonce", content: "n0nce-from-server" });
    document.head.appendChild(meta);
    const parent = document.createElement("div");
    document.body.appendChild(parent);
    const editor = await mountEditor(parent, { doc: "a", lang: "structured", minLines: 2, onChange: () => {} });
    const view = EditorView.findFromDOM(parent.querySelector<HTMLElement>(".cm-editor")!)!;
    expect(view.state.facet(EditorView.cspNonce)).toBe("n0nce-from-server");
    // style-mod's one <style> for the document, holding the base theme and ours.
    const style = [...document.head.querySelectorAll("style")].find((s) => s.textContent?.includes(".cm-gutters"));
    expect(style?.getAttribute("nonce")).toBe("n0nce-from-server");
    editor.destroy();
    parent.remove();
    meta.remove();
  });

  it("is empty without the meta (vite dev sends no CSP)", () => {
    expect(cspNonce()).toBe("");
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
