import { describe, expect, it } from "vitest";
import { blankAgent, unknownPlaceholders } from "./agents";
import { formatCost } from "./format";

describe("agents lib", () => {
  it("finds placeholders without a param", () => {
    expect(unknownPlaceholders("PR {{number}} in {{ repo }} {{x}}", ["number", "repo"])).toEqual(["x"]);
    expect(unknownPlaceholders("no placeholders", [])).toEqual([]);
  });

  it("formats costs and starts from a schema", () => {
    expect(formatCost(0.0123)).toBe("$0.0123");
    expect(formatCost(null)).toBe("—");
    expect(blankAgent().output_schema).toEqual({ type: "object" });
  });
});
