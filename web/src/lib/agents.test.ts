import { describe, expect, it } from "vitest";
import { blankAgent, formatCost, parseJsonField, unknownPlaceholders } from "./agents";

describe("agents lib", () => {
  it("parses JSON fields by shape", () => {
    expect(parseJsonField("schema", '{"type":"object"}', "object")).toEqual({ value: { type: "object" } });
    expect(parseJsonField("setup", "[]", "array")).toEqual({ value: [] });
    expect("error" in parseJsonField("schema", "[]", "object")).toBe(true);
    expect("error" in parseJsonField("schema", "{", "object")).toBe(true);
  });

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
