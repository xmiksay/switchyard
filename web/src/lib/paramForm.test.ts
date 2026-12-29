import { describe, expect, it } from "vitest";
import type { PackCommandParam } from "@/api";
import { initialFields, paramValues, renderPrompt, renderTemplate, templateParts } from "./paramForm";

const p = (name: string, extra: Partial<PackCommandParam> = {}): PackCommandParam => ({ name, type: "string", ...extra });

describe("paramForm", () => {
  it("prefills defaults and sends them typed", () => {
    const params = [
      p("word", { default: "kolecko" }),
      p("n", { type: "integer", default: 3 }),
      p("ratio", { type: "number", default: 0.5 }),
      p("flag", { type: "boolean", default: true }),
      p("tags", { type: "string_array", default: ["a", "b"] }),
      p("color", { enum_values: ["red", "green"], default: "green" }),
    ];
    const fields = initialFields(params);
    expect(fields).toEqual({ word: "kolecko", n: "3", ratio: "0.5", flag: true, tags: "a\nb", color: "1" });
    expect(paramValues(params, fields)).toEqual({
      values: { word: "kolecko", n: 3, ratio: 0.5, flag: true, tags: ["a", "b"], color: "green" },
      errors: {},
    });
  });

  it("converts typed text and refuses what is not a number", () => {
    const params = [p("n", { type: "integer" }), p("x", { type: "number" }), p("tags", { type: "string_array" })];
    expect(paramValues(params, { n: "7", x: "1.25", tags: " a \n\n b " }).values).toEqual({ n: 7, x: 1.25, tags: ["a", "b"] });
    expect(paramValues(params, { n: "1.5", x: "abc", tags: "" }).errors).toEqual({ n: "not a whole number", x: "not a number" });
  });

  it("omits an empty optional param and refuses an empty required one", () => {
    const params = [p("opt"), p("req", { required: true }), p("pick", { required: true, enum_values: [1, 2] })];
    expect(paramValues(params, initialFields(params))).toEqual({
      values: {},
      errors: { req: "required", pick: "required" },
    });
    expect(paramValues(params, { opt: "", req: "x", pick: "0" })).toEqual({ values: { req: "x", pick: 1 }, errors: {} });
  });

  it("matches a pattern in full, every item of a list", () => {
    const params = [p("slug", { pattern: "[a-z]+" }), p("ids", { type: "string_array", pattern: "[0-9]+" })];
    expect(paramValues(params, { slug: "abc", ids: "1\n22" }).errors).toEqual({});
    expect(paramValues(params, { slug: "abc1", ids: "1\nx" }).errors).toEqual({
      slug: "does not match [a-z]+",
      ids: "does not match [0-9]+",
    });
  });

  it("leaves a pattern JavaScript cannot compile to the server", () => {
    expect(paramValues([p("s", { pattern: "(?P<x>a)" })], { s: "b" }).errors).toEqual({});
  });

  it("renders the template like the server", () => {
    expect(renderTemplate("Word {{ word }}, n={{n}}, gone={{missing}}, open {{", { word: "w", n: 2 })).toBe(
      "Word w, n=2, gone=, open {{",
    );
    expect(renderPrompt("Do {{a}}", { a: "x" }, "", "")).toBe("Do x");
    expect(renderPrompt("Do {{a}}", { a: "x" }, "more", "review")).toBe("/review Do x\n\n<input>\nmore\n</input>");
  });

  it("cuts a template into text and placeholders", () => {
    expect(templateParts("a {{x}} b")).toEqual([
      { text: "a ", placeholder: false },
      { text: "{{x}}", placeholder: true },
      { text: " b", placeholder: false },
    ]);
  });
});
