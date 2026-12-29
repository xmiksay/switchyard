// A run's streamed output lines as blocks for the read-only code viewer (#59): consecutive lines
// of one stream form a block, so the order stays as streamed and each block says whose it is. A
// block whose every line is a JSON object or array (an agent's stream-json) shows as JSON. A block
// holds at most `BLOCK_LINES` lines; the stream's next line opens a new block of the same stream.
import type { RunOutputLine } from "@/api";

export interface OutputBlock {
  /** The first line's seq: stable while more lines arrive. */
  key: number;
  stream: RunOutputLine["stream"];
  lang: "json" | "text";
  text: string;
  /** Lines in `text`. */
  lines: number;
}

/** A live block is replaced, and so re-highlighted in full, by every poll that extends it: the cap
 * bounds that work per poll, so a long transcript costs linear rendering, not quadratic. */
export const BLOCK_LINES = 200;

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

/** Append `more` to `blocks` in place: each line is parsed once and only the last block can grow.
 * A block it extends is replaced by a new object (an earlier block keeps its identity, so its
 * viewer is not redrawn); the replaced block's viewer re-highlights it whole, which `BLOCK_LINES`
 * bounds. Regrouping and re-parsing every line on each poll would be quadratic. */
export function appendOutput(blocks: OutputBlock[], more: RunOutputLine[]): void {
  for (const l of more) {
    const last = blocks[blocks.length - 1];
    if (last && last.stream === l.stream && last.lines < BLOCK_LINES) {
      blocks[blocks.length - 1] = {
        ...last,
        // Once a line is not JSON the block is text: the rest need no parsing.
        lang: last.lang === "json" && isJsonLine(l.line) ? "json" : "text",
        text: `${last.text}\n${l.line}`,
        lines: last.lines + 1,
      };
    } else {
      blocks.push({ key: l.seq, stream: l.stream, lang: isJsonLine(l.line) ? "json" : "text", text: l.line, lines: 1 });
    }
  }
}

export function outputBlocks(lines: RunOutputLine[]): OutputBlock[] {
  const blocks: OutputBlock[] = [];
  appendOutput(blocks, lines);
  return blocks;
}
