// The CodeMirror 6 editor behind components/code/CodeEditor.vue (#50). Only ever loaded through a
// dynamic import, so it and the grammars stay out of the main bundle; each grammar is a chunk of
// its own, loaded for the field that needs it.
import { Annotation, EditorState, Transaction, type Extension, type TransactionSpec } from "@codemirror/state";
import { EditorView, drawSelection, highlightActiveLine, highlightActiveLineGutter, keymap, lineNumbers, placeholder } from "@codemirror/view";
import { defaultKeymap, history, historyKeymap, indentWithTab } from "@codemirror/commands";
import {
  Language,
  LanguageSupport,
  StreamLanguage,
  bracketMatching,
  defineLanguageFacet,
  indentOnInput,
  indentUnit,
  syntaxHighlighting,
} from "@codemirror/language";
import { linter, lintGutter, setDiagnostics, type Diagnostic } from "@codemirror/lint";
import { classHighlighter } from "@lezer/highlight";
import { parseStructured } from "@/lib/structured";
import type { EditorLang } from "./lang";
import { markRange, type EditorMark } from "./marks";

export interface EditorOptions {
  doc: string;
  lang: EditorLang;
  minLines: number;
  placeholder?: string;
  label?: string;
  onChange: (value: string) => void;
}

export interface EditorHandle {
  setValue(value: string): void;
  /** Show errors from outside (a script test's failure) on their lines, scrolled to the first. */
  setMarks(marks: EditorMark[]): void;
  destroy(): void;
}

async function language(lang: EditorLang): Promise<Extension> {
  switch (lang) {
    case "rune":
      // Rune has no grammar of its own; Rust's is close enough. The lint gutter shows a script
      // test's failure (`setMarks`).
      return [(await import("@codemirror/lang-rust")).rust(), lintGutter()];
    case "shell":
      return StreamLanguage.define((await import("@codemirror/legacy-modes/mode/shell")).shell);
    case "markdown": {
      // The bare lezer grammar: @codemirror/lang-markdown would also pull in the HTML, CSS and
      // JavaScript modes for embedded blocks (~150 kB) that a prompt does not need.
      const { parser, GFM } = await import("@lezer/markdown");
      const md = new Language(defineLanguageFacet(), parser.configure(GFM), [], "markdown");
      return [new LanguageSupport(md), EditorView.lineWrapping];
    }
    case "structured":
      return [(await import("@codemirror/lang-yaml")).yaml(), linter(structuredLint, { delay: 300 }), lintGutter()];
  }
}

/** A YAML/JSON field's parse error as an editor marker. */
function structuredLint(view: EditorView): Diagnostic[] {
  const text = view.state.doc.toString();
  if (text.trim() === "") return [];
  const r = parseStructured(text);
  if (!("error" in r)) return [];
  const len = view.state.doc.length;
  const from = Math.min(r.error.from ?? 0, len);
  const to = Math.min(Math.max(r.error.to ?? from, from), len);
  return [{ from, to, severity: "error", message: r.error.message }];
}

const theme = (minLines: number) =>
  EditorView.theme(
    {
      "&": {
        fontSize: "12px",
        color: "var(--color-ink)",
        backgroundColor: "var(--color-surface)",
        border: "1px solid var(--color-border-strong)",
      },
      "&.cm-focused": { outline: "none", borderColor: "var(--color-read)" },
      ".cm-scroller": { fontFamily: "var(--font-mono)", lineHeight: "1.6", maxHeight: "36rem", overflow: "auto" },
      ".cm-content": { minHeight: `${minLines * 1.6}em`, caretColor: "var(--color-ink)" },
      ".cm-cursor": { borderLeftColor: "var(--color-ink)" },
      ".cm-gutters": { backgroundColor: "var(--color-surface-raised)", color: "var(--color-ink-faint)", border: "none" },
      ".cm-activeLine": { backgroundColor: "color-mix(in srgb, var(--color-surface-raised) 60%, transparent)" },
      ".cm-activeLineGutter": { backgroundColor: "var(--color-surface-raised)", color: "var(--color-ink-dim)" },
      "&.cm-focused .cm-selectionBackground, .cm-selectionBackground": { backgroundColor: "var(--color-read-dim)" },
      ".cm-placeholder": { color: "var(--color-ink-faint)" },
      ".cm-tooltip": { backgroundColor: "var(--color-surface-raised)", border: "1px solid var(--color-border-strong)" },
    },
    { dark: true },
  );

/** The page's CSP nonce for `<style>`: the server injects it into every `index.html` it serves (#59).
 * CodeMirror mounts its styles as one `<style>` element (style-mod), which the production CSP blocks
 * unless it carries this nonce — without it the gutter renders above the text. Empty under vite dev,
 * which sends no CSP. */
export function cspNonce(): string {
  return document.querySelector<HTMLMetaElement>('meta[name="csp-nonce"]')?.content ?? "";
}

/** Marks a value set from outside (a form loaded from a fetch): not the user's edit. */
const external = Annotation.define<boolean>();

/** The transaction that puts `value` in the editor from outside, or null when it is already there.
 * It stays out of undo history (Ctrl+Z right after a load must not empty the field) and is not
 * reported back as a change. */
export function externalSet(state: EditorState, value: string): TransactionSpec | null {
  if (value === state.doc.toString()) return null;
  return {
    changes: { from: 0, to: state.doc.length, insert: value },
    annotations: [Transaction.addToHistory.of(false), external.of(true)],
  };
}

export async function mountEditor(parent: HTMLElement, opts: EditorOptions): Promise<EditorHandle> {
  const lang = await language(opts.lang);
  const view = new EditorView({
    parent,
    state: EditorState.create({
      doc: opts.doc,
      extensions: [
        EditorView.cspNonce.of(cspNonce()),
        lineNumbers(),
        highlightActiveLineGutter(),
        highlightActiveLine(),
        drawSelection(),
        history(),
        indentOnInput(),
        bracketMatching(),
        indentUnit.of(opts.lang === "rune" ? "    " : "  "),
        // Tab indents; Escape then Tab leaves the editor (CodeMirror's own keyboard-trap escape).
        keymap.of([indentWithTab, ...defaultKeymap, ...historyKeymap]),
        syntaxHighlighting(classHighlighter),
        theme(opts.minLines),
        lang,
        opts.placeholder ? placeholder(opts.placeholder) : [],
        EditorView.contentAttributes.of(opts.label ? { "aria-label": opts.label } : {}),
        EditorView.updateListener.of((u) => {
          if (u.docChanged && !u.transactions.every((t) => t.annotation(external))) opts.onChange(u.state.doc.toString());
        }),
      ],
    }),
  });
  return {
    setValue(value: string) {
      const spec = externalSet(view.state, value);
      if (spec) view.dispatch(spec);
    },
    setMarks(marks: EditorMark[]) {
      const doc = view.state.doc.toString();
      const diagnostics: Diagnostic[] = [];
      for (const m of marks) {
        const r = markRange(doc, m);
        if (r) diagnostics.push({ ...r, severity: "error", message: m.message });
      }
      view.dispatch(setDiagnostics(view.state, diagnostics));
      if (diagnostics[0]) view.dispatch({ effects: EditorView.scrollIntoView(diagnostics[0].from, { y: "center" }) });
    },
    destroy: () => view.destroy(),
  };
}
