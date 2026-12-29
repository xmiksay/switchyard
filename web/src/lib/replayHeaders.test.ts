import { describe, expect, it } from "vitest";
import { replayHeaders } from "./replayHeaders";

describe("replayHeaders", () => {
  it("sends numbers and bools as the text they were written as", () => {
    expect(replayHeaders("x-github-hook-id: 123456789\nx-flag: true\nx-ver: 1.0\nx-id: 007\nx-event: push\n")).toEqual({
      value: { "x-github-hook-id": "123456789", "x-flag": "true", "x-ver": "1.0", "x-id": "007", "x-event": "push" },
    });
  });

  it("reads JSON the same way", () => {
    expect(replayHeaders('{"x-github-hook-id": 123456789, "x-event": "push"}')).toEqual({
      value: { "x-github-hook-id": "123456789", "x-event": "push" },
    });
  });

  it("keeps quoted strings as they are", () => {
    expect(replayHeaders('x-a: "null"\nx-b: "42"\n')).toEqual({ value: { "x-a": "null", "x-b": "42" } });
  });

  it("refuses nulls, lists, maps and a non-map", () => {
    expect(replayHeaders("x-a:\n")).toEqual({ error: expect.stringContaining("x-a has no value") });
    expect(replayHeaders("x-a: null\n")).toEqual({ error: expect.stringContaining("x-a has no value") });
    expect(replayHeaders("x-a: [1, 2]\n")).toEqual({ error: expect.stringContaining("x-a must be one value") });
    expect(replayHeaders("x-a:\n  b: c\n")).toEqual({ error: expect.stringContaining("x-a must be one value") });
    expect(replayHeaders("- a\n")).toEqual({ error: expect.stringContaining("must be a map") });
    expect(replayHeaders("x-a: [\n")).toEqual({ error: expect.stringContaining("not valid YAML or JSON") });
  });
});
