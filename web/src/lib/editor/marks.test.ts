import { describe, expect, it } from "vitest";
import { FAILURE_STATE_KEY, columnOffset, failureMark, markFromState, markRange } from "./marks";

describe("editor marks", () => {
  it("makes a mark of a failure with a position only", () => {
    expect(failureMark({ kind: "runtime_error", message: "boom", line: 3, column: 5 })).toEqual({
      line: 3,
      column: 5,
      message: "runtime error: boom",
    });
    expect(failureMark({ kind: "compile_error", message: "x", line: 2 })).toEqual({ line: 2, message: "compile error: x" });
    expect(failureMark({ kind: "budget", message: "too many calls" })).toBeNull();
  });

  it("reads a well-formed mark from history state, nothing else", () => {
    expect(markFromState({ [FAILURE_STATE_KEY]: { line: 2, column: 1, message: "m" } })).toEqual({ line: 2, column: 1, message: "m" });
    expect(markFromState({ [FAILURE_STATE_KEY]: { line: 2, column: "1", message: "m" } })).toEqual({ line: 2, message: "m" });
    for (const bad of [null, undefined, {}, { [FAILURE_STATE_KEY]: { line: 0, message: "m" } }, { [FAILURE_STATE_KEY]: { line: 1 } }]) {
      expect(markFromState(bad)).toBeNull();
    }
  });

  it("counts a column in characters, as the server does, not UTF-16 units", () => {
    expect(columnOffset("abc", 1)).toBe(0);
    expect(columnOffset("abc", 3)).toBe(2);
    expect(columnOffset("abc", 99)).toBe(3);
    // "😀" is one character but two UTF-16 units.
    expect(columnOffset("😀x", 2)).toBe(2);
  });

  it("covers the column to the line's end, or the whole line", () => {
    const doc = "let a = 1;\nlet b = 😀 + c;\n";
    expect(markRange(doc, { line: 2, column: 11, message: "" })).toEqual({ from: 11 + 11, to: 11 + 15 });
    expect(markRange(doc, { line: 1, message: "" })).toEqual({ from: 0, to: 10 });
    expect(markRange(doc, { line: 9, message: "" })).toBeNull();
  });
});
