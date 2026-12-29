// An error with a position that comes from outside the editor (#59): a script test's failure,
// shown as a CodeMirror diagnostic on the line it names. Kept apart from codemirror.ts so the
// pages that hand a failure over never load the editor chunk.
import type { ScriptFailure } from "@/api";

export interface EditorMark {
  /** 1-based. */
  line: number;
  /** 1-based, in characters (Unicode scalar values) as the server counts them; absent = the whole line. */
  column?: number;
  message: string;
}

/** The `history.state` key a failure travels under from the test panel to the edit form. */
export const FAILURE_STATE_KEY = "scriptFailure";

/** A failure as a mark, when it carries a line. */
export function failureMark(f: ScriptFailure): EditorMark | null {
  if (!f.line || f.line < 1) return null;
  const message = `${f.kind.replace(/_/g, " ")}: ${f.message}`;
  return f.column && f.column >= 1 ? { line: f.line, column: f.column, message } : { line: f.line, message };
}

/** The mark a navigation's `history.state` carries, if a well-formed one. */
export function markFromState(state: unknown): EditorMark | null {
  const m = (state as Record<string, unknown> | null)?.[FAILURE_STATE_KEY] as Record<string, unknown> | undefined;
  if (!m || typeof m.line !== "number" || m.line < 1 || typeof m.message !== "string") return null;
  return typeof m.column === "number" && m.column >= 1
    ? { line: m.line, column: m.column, message: m.message }
    : { line: m.line, message: m.message };
}

/** The UTF-16 offset of 1-based character `column` in `lineText`, clamped to the line's end. */
export function columnOffset(lineText: string, column: number): number {
  let offset = 0;
  let chars = 1;
  for (const ch of lineText) {
    if (chars >= column) break;
    offset += ch.length;
    chars++;
  }
  return offset;
}

/** A mark as a range of `doc` (UTF-16 offsets): from its column (or the line's start) to the
 * line's end. Null for a line `doc` lacks. */
export function markRange(doc: string, mark: EditorMark): { from: number; to: number } | null {
  const lines = doc.split("\n");
  if (mark.line > lines.length) return null;
  const start = lines.slice(0, mark.line - 1).reduce((n, l) => n + l.length + 1, 0);
  const text = lines[mark.line - 1]!;
  const from = start + (mark.column ? columnOffset(text, mark.column) : 0);
  const end = start + text.length;
  return { from: Math.min(from, end), to: end };
}
