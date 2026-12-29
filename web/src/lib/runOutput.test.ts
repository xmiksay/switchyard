import { describe, expect, it, vi } from "vitest";
import { appendOutput, BLOCK_LINES, outputBlocks, type OutputBlock } from "./runOutput";

describe("outputBlocks", () => {
  it("groups consecutive lines of a stream, in order, and knows a JSON one", () => {
    const blocks = outputBlocks([
      { seq: 1, stream: "agent", line: '{"type":"system"}' },
      { seq: 2, stream: "agent", line: '[1, 2]' },
      { seq: 3, stream: "stderr", line: "warning: x" },
      { seq: 4, stream: "agent", line: '{"type":"result"}' },
      { seq: 5, stream: "agent", line: "not json {" },
    ]);
    expect(blocks).toEqual([
      { key: 1, stream: "agent", lang: "json", text: '{"type":"system"}\n[1, 2]', lines: 2 },
      { key: 3, stream: "stderr", lang: "text", text: "warning: x", lines: 1 },
      { key: 4, stream: "agent", lang: "text", text: '{"type":"result"}\nnot json {', lines: 2 },
    ]);
  });

  it("takes a bare JSON scalar for text and nothing for nothing", () => {
    expect(outputBlocks([{ seq: 1, stream: "stdout", line: "42" }])[0]!.lang).toBe("text");
    expect(outputBlocks([])).toEqual([]);
  });

  it("appends a line in place, parsing only that line and keeping earlier blocks", () => {
    const blocks: OutputBlock[] = [];
    appendOutput(blocks, [
      { seq: 1, stream: "stderr", line: "warn" },
      { seq: 2, stream: "agent", line: '{"a":1}' },
    ]);
    const first = blocks[0];
    const parse = vi.spyOn(JSON, "parse");
    appendOutput(blocks, [{ seq: 3, stream: "agent", line: '{"b":2}' }]);
    expect(parse).toHaveBeenCalledTimes(1);
    expect(blocks[0]).toBe(first);
    expect(blocks[1]).toEqual({ key: 2, stream: "agent", lang: "json", text: '{"a":1}\n{"b":2}', lines: 2 });

    // A text line makes the block text for good; later lines are not parsed at all.
    appendOutput(blocks, [{ seq: 4, stream: "agent", line: "plain" }]);
    parse.mockClear();
    appendOutput(blocks, [{ seq: 5, stream: "agent", line: '{"c":3}' }]);
    expect(parse).not.toHaveBeenCalled();
    expect(blocks[1]!.lang).toBe("text");
    parse.mockRestore();
  });

  it("builds the same blocks a line at a time as all at once", () => {
    const lines = [
      { seq: 1, stream: "agent", line: '{"type":"system"}' },
      { seq: 2, stream: "stderr", line: "x" },
      { seq: 3, stream: "stderr", line: "y" },
      { seq: 4, stream: "agent", line: "[1]" },
    ] as const;
    const one: OutputBlock[] = [];
    for (const l of lines) appendOutput(one, [l]);
    expect(one).toEqual(outputBlocks([...lines]));
  });

  it("caps a block at BLOCK_LINES, so a poll never re-highlights the whole transcript, in order", () => {
    const blocks: OutputBlock[] = [];
    const total = BLOCK_LINES * 2 + 1;
    for (let seq = 1; seq <= total; seq++) appendOutput(blocks, [{ seq, stream: "agent", line: `{"n":${seq}}` }]);
    expect(blocks.map((b) => [b.key, b.lines])).toEqual([
      [1, BLOCK_LINES],
      [BLOCK_LINES + 1, BLOCK_LINES],
      [BLOCK_LINES * 2 + 1, 1],
    ]);
    expect(blocks.every((b) => b.stream === "agent" && b.lang === "json")).toBe(true);
    const all = blocks.flatMap((b) => b.text.split("\n"));
    expect(all).toEqual(Array.from({ length: total }, (_, i) => `{"n":${i + 1}}`));
    // A full block is never replaced again: its viewer is not redrawn.
    const full = blocks[0];
    appendOutput(blocks, [{ seq: total + 1, stream: "agent", line: "x" }]);
    expect(blocks[0]).toBe(full);
  });
});
