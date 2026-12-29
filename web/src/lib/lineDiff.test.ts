import { describe, expect, it } from "vitest";
import { lineDiff, prettyData, prettyJson, visibleWhitespace } from "./lineDiff";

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

  it("adds no empty row for a created or deleted entry's final newline", () => {
    const yaml = prettyData({ a: 1, b: 2 }, "yaml");
    expect(yaml.endsWith("\n")).toBe(true);
    expect(lineDiff("", yaml)).toEqual([
      { op: "added", text: "a: 1" },
      { op: "added", text: "b: 2" },
    ]);
    expect(lineDiff(yaml, "").map((l) => l.text)).toEqual(["a: 1", "b: 2"]);
    expect(lineDiff("a\n", "b\n")).toEqual([
      { op: "removed", text: "a" },
      { op: "added", text: "b" },
    ]);
  });

  it("still shows a final newline only one side has", () => {
    expect(lineDiff("a", "a\n")).toEqual([
      { op: "same", text: "a" },
      { op: "added", text: "" },
    ]);
  });

  it("keeps a CR, so CRLF against LF is a change that shows", () => {
    const d = lineDiff("a\nb", "a\r\nb");
    expect(d).toEqual([
      { op: "removed", text: "a" },
      { op: "added", text: "a\r" },
      { op: "same", text: "b" },
    ]);
    expect(visibleWhitespace(d[1]!.text)).toEqual([
      { text: "a", ws: false },
      { text: "␍", ws: true },
    ]);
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

describe("visibleWhitespace", () => {
  it("draws tabs and trailing spaces, so a spaces-to-tabs change is visible", () => {
    expect(visibleWhitespace("  echo a")).toEqual([{ text: "  echo a", ws: false }]);
    expect(visibleWhitespace("\techo a")).toEqual([
      { text: "→", ws: true },
      { text: "echo a", ws: false },
    ]);
    expect(visibleWhitespace("a\t\tb  ")).toEqual([
      { text: "a", ws: false },
      { text: "→→", ws: true },
      { text: "b", ws: false },
      { text: "··", ws: true },
    ]);
    expect(visibleWhitespace("a b  \r")).toEqual([
      { text: "a b", ws: false },
      { text: "··␍", ws: true },
    ]);
    expect(visibleWhitespace("a\rb")).toEqual([
      { text: "a", ws: false },
      { text: "␍", ws: true },
      { text: "b", ws: false },
    ]);
    expect(visibleWhitespace("")).toEqual([]);
    const spaces = lineDiff("run: |\n  echo a", "run: |\n\techo a").filter((l) => l.op !== "same");
    expect(spaces.map((l) => visibleWhitespace(l.text).map((p) => p.text).join(""))).toEqual(["  echo a", "→echo a"]);
  });
});
