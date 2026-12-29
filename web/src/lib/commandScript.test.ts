import { describe, expect, it } from "vitest";
import { isReserved, scriptLines, scriptProblems } from "./commandScript";

describe("scriptProblems", () => {
  it("accepts a plain command", () => {
    expect(scriptProblems(['dig +short "$name"'], [{ name: "name", type: "string" }], {}, [], ["linux"])).toEqual([]);
  });

  it("flags empty scripts, bad and shadowed params, reserved variables and bad labels", () => {
    const p = scriptProblems(
      ["", "ok"],
      [{ name: "TOKEN", type: "string" }, { name: "PATH", type: "string" }, { name: "1x", type: "string" }],
      { SY_X: "v", TOKEN: "x" },
      ["TOKEN", "lower"],
      ["Bad Label"],
    );
    expect(p.some((e) => e.includes("line 1 is empty"))).toBe(true);
    expect(p.some((e) => e.includes("TOKEN has the name"))).toBe(true);
    expect(p.some((e) => e.includes("PATH is a reserved"))).toBe(true);
    expect(p.some((e) => e.includes("1x must match"))).toBe(true);
    expect(p.some((e) => e.includes("SY_X is reserved"))).toBe(true);
    expect(p.some((e) => e.includes("vars: TOKEN is also set"))).toBe(true);
    expect(p.some((e) => e.includes("variable lower must match"))).toBe(true);
    expect(p.some((e) => e.includes("runner label"))).toBe(true);
    expect(scriptProblems([], [], {}, [], [])).toContain("the script needs at least one line");
  });

  it("knows the reserved names in any case", () => {
    expect(isReserved("ld_preload")).toBe(true);
    expect(isReserved("home")).toBe(true);
    expect(isReserved("name")).toBe(false);
  });
});

describe("scriptLines", () => {
  it("splits the editor's text into lines, dropping blank ones anywhere", () => {
    expect(scriptLines("\necho a\n\n \t\necho b\n\n  \n")).toEqual(["echo a", "echo b"]);
    expect(scriptLines("  indented\n")).toEqual(["  indented"]);
    expect(scriptLines("")).toEqual([]);
  });
});
