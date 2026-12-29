import { describe, expect, it } from "vitest";
import { AGENT_RUNTIMES, blankAgent, runtimeLabel, unknownPlaceholders } from "./agents";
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

  it("starts on Claude Code, the one runtime the server takes, and labels it", () => {
    expect(blankAgent().runtime).toBe("claude_code");
    expect(AGENT_RUNTIMES).toEqual([{ value: "claude_code", label: "Claude Code" }]);
    expect(runtimeLabel(undefined)).toBe("Claude Code");
    expect(runtimeLabel("claude_code")).toBe("Claude Code");
    expect(runtimeLabel("other")).toBe("other");
  });
});
