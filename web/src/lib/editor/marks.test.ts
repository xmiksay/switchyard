import { describe, expect, it } from "vitest";
import { columnOffset, failureMark, handOverMark, markRange, takeHandedMark } from "./marks";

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

  it("hands a mark to its edit form once, never to another or a later visit", () => {
    handOverMark("/scripts/s/edit", { line: 2, message: "m" });
    expect(takeHandedMark("/scripts/s/edit")).toEqual({ line: 2, message: "m" });
    // A reload or back/forward to the form after the fix was saved finds nothing.
    expect(takeHandedMark("/scripts/s/edit")).toBeNull();

    handOverMark("/scripts/s/edit", { line: 2, message: "m" });
    expect(takeHandedMark("/scripts/other/edit")).toBeNull(); // the navigation went elsewhere
    expect(takeHandedMark("/scripts/s/edit")).toBeNull();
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
