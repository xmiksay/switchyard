// A run's streamed output lines as blocks for the read-only code viewer (#59): consecutive lines
// of one stream form a block, so the order stays as streamed and each block says whose it is. A
// block whose every line is a JSON object or array (an agent's stream-json) shows as JSON.
import type { RunOutputLine } from "@/api";

export interface OutputBlock {
  /** The first line's seq: stable while more lines arrive. */
  key: number;
  stream: RunOutputLine["stream"];
  lang: "json" | "text";
  text: string;
}

function isJsonLine(line: string): boolean {
  const t = line.trimStart();
  if (t[0] !== "{" && t[0] !== "[") return false;
  try {
    JSON.parse(line);
    return true;
  } catch {
    return false;
  }
}

export function outputBlocks(lines: RunOutputLine[]): OutputBlock[] {
  const groups: RunOutputLine[][] = [];
  for (const l of lines) {
    const last = groups[groups.length - 1];
    if (last && last[0]!.stream === l.stream) last.push(l);
    else groups.push([l]);
  }
  return groups.map((g) => ({
    key: g[0]!.seq,
    stream: g[0]!.stream,
    lang: g.every((l) => isJsonLine(l.line)) ? "json" : "text",
    text: g.map((l) => l.line).join("\n"),
  }));
}
