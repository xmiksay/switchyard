import { describe, expect, it } from "vitest";
import { outputBlocks } from "./runOutput";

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
      { key: 1, stream: "agent", lang: "json", text: '{"type":"system"}\n[1, 2]' },
      { key: 3, stream: "stderr", lang: "text", text: "warning: x" },
      { key: 4, stream: "agent", lang: "text", text: '{"type":"result"}\nnot json {' },
    ]);
  });

  it("takes a bare JSON scalar for text and nothing for nothing", () => {
    expect(outputBlocks([{ seq: 1, stream: "stdout", line: "42" }])[0]!.lang).toBe("text");
    expect(outputBlocks([])).toEqual([]);
  });
});
