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

/** Append `more` to `blocks` in place, at O(1) amortised per line: each line is parsed once, only
 * the last block can grow, and a block it extends is replaced by a new object (an earlier block
 * keeps its identity, so its viewer is not redrawn). A live run's transcript grows a line at a
 * time; regrouping and re-parsing every line on each poll would be quadratic. */
export function appendOutput(blocks: OutputBlock[], more: RunOutputLine[]): void {
  for (const l of more) {
    const last = blocks[blocks.length - 1];
    if (last && last.stream === l.stream) {
      blocks[blocks.length - 1] = {
        ...last,
        // Once a line is not JSON the block is text: the rest need no parsing.
        lang: last.lang === "json" && isJsonLine(l.line) ? "json" : "text",
        text: `${last.text}\n${l.line}`,
      };
    } else {
      blocks.push({ key: l.seq, stream: l.stream, lang: isJsonLine(l.line) ? "json" : "text", text: l.line });
    }
  }
}

export function outputBlocks(lines: RunOutputLine[]): OutputBlock[] {
  const blocks: OutputBlock[] = [];
  appendOutput(blocks, lines);
  return blocks;
}
