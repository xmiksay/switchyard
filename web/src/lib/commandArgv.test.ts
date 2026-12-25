import { describe, expect, it } from "vitest";
import { argvProblems, parseElement, programProblem } from "./commandArgv";
import type { PackCommandParam } from "@/api";

const p = (name: string, type: PackCommandParam["type"] = "string"): PackCommandParam => ({ name, type });

describe("argv elements", () => {
  it("splits placeholders and keeps escaped braces literal", () => {
    expect(parseElement("--x={a}-{b}")).toEqual([{ literal: "--x=" }, { param: "a" }, { literal: "-" }, { param: "b" }]);
    expect(parseElement("{{lit}}")).toEqual([{ literal: "{lit}" }]);
  });

  it("refuses a broken brace", () => {
    expect(typeof parseElement("{oops")).toBe("string");
    expect(typeof parseElement("a}b")).toBe("string");
    expect(typeof parseElement("{bad name}")).toBe("string");
  });
});

describe("the program", () => {
  it("must be an absolute normalized literal path", () => {
    expect(programProblem("/usr/bin/dig")).toBeNull();
    for (const bad of ["dig", "/usr/bin/../sbin/x", "/usr//bin", "/usr/bin/", "/x/{y}", undefined]) {
      expect(programProblem(bad)).not.toBeNull();
    }
  });
});

describe("argv problems", () => {
  it("accepts a sound template", () => {
    expect(argvProblems(["/usr/bin/dig", "+short", "{name}", "--type={kind}"], [p("name"), p("kind")])).toEqual([]);
  });

  it("allows a string_array only as a whole element", () => {
    expect(argvProblems(["/bin/ls", "{paths}"], [p("paths", "string_array")])).toEqual([]);
    expect(argvProblems(["/bin/ls", "x{paths}"], [p("paths", "string_array")])).toHaveLength(1);
  });

  it("names undeclared and unused params", () => {
    const problems = argvProblems(["/bin/echo", "{missing}"], [p("unused")]);
    expect(problems.join("\n")).toContain("{missing}");
    expect(problems.join("\n")).toContain("unused");
  });
});
