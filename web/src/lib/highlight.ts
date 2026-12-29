// Syntax highlighting for read-only code and data views (#50). The grammars load on first use
// in a chunk of their own, so a view renders its plain text at once and swaps in the highlighted
// HTML when it arrives; a failed load just leaves the plain text.
import type { Segment, SegmentLang } from "./yaml";

export type CodeLang = SegmentLang | "json";

type Highlighter = (code: string, lang: string) => string;
let loading: Promise<Highlighter> | null = null;

function load(): Promise<Highlighter> {
  loading ??= import("./hljs").then((m) => m.highlightHtml);
  return loading;
}

export function escapeHtml(s: string): string {
  return s.replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;");
}

/** HTML of the segments, each in its own language (`text` stays plain). */
export async function highlightSegments(segments: Segment[] | { text: string; lang: CodeLang }[]): Promise<string> {
  const highlight = await load();
  return segments.map((s) => (s.lang === "text" ? escapeHtml(s.text) : highlight(s.text, s.lang))).join("");
}
