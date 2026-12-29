// A line diff for the approval screen: the longest common subsequence of two texts' lines, as
// kept / removed / added rows. Hand-written (no dependency): definitions are small, and the
// O(n·m) table is fine for the few hundred lines a pretty-printed definition has.
import { compareKeys, toYaml } from "./yaml";

export type DiffOp = "same" | "removed" | "added";

export interface DiffLine {
  op: DiffOp;
  text: string;
}

/** `text`'s lines. A final `\n` ends the last line instead of starting an empty one — unless
 * `keepEnd` (the other side differs in it), so a missing final newline still shows as a change. */
function lines(text: string, keepEnd: boolean): string[] {
  if (text === "") return [];
  const all = text.split("\n");
  return !keepEnd && all[all.length - 1] === "" ? all.slice(0, -1) : all;
}

/** Split on `\n` only: a CR stays in its line's text (drawn by `visibleWhitespace`), so a CRLF ↔ LF
 * change is a changed line, never silently equal. */
export function lineDiff(before: string, after: string): DiffLine[] {
  const keepEnd = before !== "" && after !== "" && before.endsWith("\n") !== after.endsWith("\n");
  const a = lines(before, keepEnd);
  const b = lines(after, keepEnd);
  const n = a.length;
  const m = b.length;
  // lcs[i][j]: the LCS length of a[i..] and b[j..].
  const lcs: number[][] = Array.from({ length: n + 1 }, () => new Array<number>(m + 1).fill(0));
  for (let i = n - 1; i >= 0; i--) {
    for (let j = m - 1; j >= 0; j--) {
      lcs[i]![j] = a[i] === b[j] ? lcs[i + 1]![j + 1]! + 1 : Math.max(lcs[i + 1]![j]!, lcs[i]![j + 1]!);
    }
  }
  const out: DiffLine[] = [];
  let i = 0;
  let j = 0;
  while (i < n && j < m) {
    if (a[i] === b[j]) {
      out.push({ op: "same", text: a[i]! });
      i++;
      j++;
    } else if (lcs[i + 1]![j]! >= lcs[i]![j + 1]!) {
      out.push({ op: "removed", text: a[i]! });
      i++;
    } else {
      out.push({ op: "added", text: b[j]! });
      j++;
    }
  }
  while (i < n) out.push({ op: "removed", text: a[i++]! });
  while (j < m) out.push({ op: "added", text: b[j++]! });
  return out;
}

export interface DiffPiece {
  text: string;
  /** A tab, CR or trailing space, drawn visibly: a whitespace-only change must not look unchanged. */
  ws: boolean;
}

/** A diff line's text in pieces, with each tab shown as `→`, each CR as `␍` and each trailing
 * space as `·`. */
export function visibleWhitespace(text: string): DiffPiece[] {
  // Spaces before the line's end — or before its CRLF's CR — are trailing.
  const trailing = / +(?=\r*$)/.exec(text)?.index ?? text.length;
  const pieces: DiffPiece[] = [];
  const push = (t: string, ws: boolean) => {
    const last = pieces[pieces.length - 1];
    if (last && last.ws === ws) last.text += t;
    else pieces.push({ text: t, ws });
  };
  for (let i = 0; i < text.length; i++) {
    const c = text[i]!;
    if (c === "\t") push("→", true);
    else if (c === "\r") push("␍", true);
    else if (c === " " && i >= trailing) push("·", true);
    else push(c, false);
  }
  return pieces;
}

/** A value as diffable text in the viewer's format: YAML (a script's source line by line) or
 * canonical JSON — both key-sorted, so a diff shows content changes, not key order. */
export function prettyData(value: unknown, format: "yaml" | "json"): string {
  if (value === null || value === undefined) return "";
  return format === "yaml" ? toYaml(value) : prettyJson(value);
}

/** Canonical pretty JSON with sorted keys, so a diff shows content changes, not key order. */
export function prettyJson(value: unknown): string {
  if (value === null || value === undefined) return "";
  return JSON.stringify(sortKeys(value), null, 2);
}

function sortKeys(value: unknown): unknown {
  if (Array.isArray(value)) return value.map(sortKeys);
  if (value && typeof value === "object") {
    const record = value as Record<string, unknown>;
    return Object.fromEntries(
      Object.keys(record)
        .sort(compareKeys)
        .map((k) => [k, sortKeys(record[k])]),
    );
  }
  return value;
}
