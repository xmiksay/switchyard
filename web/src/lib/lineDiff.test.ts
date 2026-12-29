import { describe, expect, it } from "vitest";
import { lineDiff, prettyData, prettyJson } from "./lineDiff";

describe("lineDiff", () => {
  it("keeps common lines and marks the rest", () => {
    expect(lineDiff("a\nb\nc", "a\nx\nc")).toEqual([
      { op: "same", text: "a" },
      { op: "removed", text: "b" },
      { op: "added", text: "x" },
      { op: "same", text: "c" },
    ]);
  });

  it("treats a missing side as all added or all removed", () => {
    expect(lineDiff("", "a\nb").map((l) => l.op)).toEqual(["added", "added"]);
    expect(lineDiff("a", "").map((l) => l.op)).toEqual(["removed"]);
  });

  it("finds the longest common run", () => {
    const ops = lineDiff("1\n2\n3\n4", "0\n1\n2\n4").map((l) => `${l.op}:${l.text}`);
    expect(ops).toEqual(["added:0", "same:1", "same:2", "removed:3", "same:4"]);
  });
});

describe("prettyJson", () => {
  it("sorts keys so order never shows up as a change", () => {
    expect(prettyJson({ b: 1, a: { d: 2, c: 3 } })).toBe(prettyJson({ a: { c: 3, d: 2 }, b: 1 }));
    expect(prettyJson(null)).toBe("");
  });
});

describe("prettyData", () => {
  it("diffs a script source line by line in YAML", () => {
    const before = prettyData({ source: "let a = 1;\na" }, "yaml");
    const after = prettyData({ source: "let a = 2;\na" }, "yaml");
    const changed = lineDiff(before, after).filter((l) => l.op !== "same");
    expect(changed.map((l) => l.text.trim())).toEqual(["let a = 1;", "let a = 2;"]);
    expect(prettyData(null, "yaml")).toBe("");
    expect(prettyData({ b: 1, a: 2 }, "json")).toBe(prettyJson({ a: 2, b: 1 }));
  });
});
