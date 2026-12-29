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
    expect(fields).toEqual({ word: "kolecko", n: "3", ratio: "0.5", flag: "true", tags: "a\nb", color: '"green"' });
    expect(paramValues(params, fields)).toEqual({
      values: { word: "kolecko", n: 3, ratio: 0.5, flag: true, tags: ["a", "b"], color: "green" },
      errors: {},
      warnings: {},
    });
  });

  it("converts typed text and refuses what is not a number", () => {
    const params = [p("n", { type: "integer" }), p("x", { type: "number" }), p("tags", { type: "string_array" })];
    expect(paramValues(params, { n: "7", x: "1.25", tags: "a\n\nb" }).values).toEqual({ n: 7, x: 1.25, tags: ["a", "b"] });
    expect(paramValues(params, { n: "1.5", x: "abc", tags: "" }).errors).toEqual({ n: "not a whole number", x: "not a number" });
  });

  it("sends values as typed: blanks are a value, only an empty field or line is none", () => {
    const params = [p("s", { required: true }), p("tags", { type: "string_array" }), p("n", { type: "integer" })];
    expect(paramValues(params, { s: "  ", tags: " a \n\n  \nb ", n: "" })).toEqual({
      values: { s: "  ", tags: [" a ", "  ", "b "] },
      errors: {},
      warnings: {},
    });
    expect(paramValues(params, { s: " x ", tags: "\n", n: " " })).toEqual({
      values: { s: " x " },
      errors: { n: "not a whole number" },
      warnings: {},
    });
  });

  it("omits an empty optional param and refuses an empty required one", () => {
    const params = [p("opt"), p("req", { required: true }), p("pick", { required: true, enum_values: [1, 2] })];
    expect(paramValues(params, initialFields(params))).toEqual({
      values: {},
      errors: { req: "required", pick: "required" },
      warnings: {},
    });
    expect(paramValues(params, { opt: "", req: "x", pick: "1" })).toEqual({ values: { req: "x", pick: 1 }, errors: {}, warnings: {} });
  });

  it("keeps an enum's value, not its position, across a reorder", () => {
    const before = [p("color", { enum_values: ["red", "green"] })];
    const fields = { color: '"green"' };
    const after = [p("color", { enum_values: ["green", "blue", "red"] })];
    expect(paramValues(after, fields).values).toEqual({ color: "green" });
    expect(paramValues(before, { color: '"blue"' }).errors).toEqual({ color: "not one of the values" });
    const typed = [p("v", { enum_values: [1, "1", true] })];
    expect(paramValues(typed, { v: '"1"' }).values).toEqual({ v: "1" });
    expect(paramValues(typed, { v: "1" }).values).toEqual({ v: 1 });
  });

  it("sends an optional boolean only when set", () => {
    const params = [p("flag", { type: "boolean" }), p("must", { type: "boolean", required: true })];
    expect(initialFields(params)).toEqual({ flag: "", must: "" });
    expect(paramValues(params, initialFields(params))).toEqual({ values: {}, errors: { must: "required" }, warnings: {} });
    expect(paramValues(params, { flag: "false", must: "true" }).values).toEqual({ flag: false, must: true });
    expect(initialFields([p("off", { type: "boolean", default: false })])).toEqual({ off: "false" });
  });

  it("takes only plain decimal numbers and exact integers", () => {
    const params = [p("n", { type: "integer" }), p("x", { type: "number" })];
    for (const bad of ["0x10", "1e3", "Infinity", "1.0", "+1", "1 2"]) {
      expect(paramValues(params, { n: bad, x: "" }).errors, bad).toEqual({ n: "not a whole number" });
    }
    for (const bad of ["0x10", "1e3", "Infinity", "-", ".", "1.2.3"]) {
      expect(paramValues(params, { n: "", x: bad }).errors, bad).toEqual({ x: "not a number" });
    }
    expect(paramValues(params, { n: "9007199254740993", x: "" }).errors).toEqual({ n: "too large to send exactly" });
    expect(paramValues(params, { n: "-9007199254740991", x: "-.5" }).values).toEqual({ n: -9007199254740991, x: -0.5 });
    expect(paramValues(params, { n: " 42 ", x: "3." }).values).toEqual({ n: 42, x: 3 });
  });

  it("warns when a pattern does not match in full, every item of a list, and still sends it", () => {
    const params = [p("slug", { pattern: "[a-z]+" }), p("ids", { type: "string_array", pattern: "[0-9]+" })];
    expect(paramValues(params, { slug: "abc", ids: "1\n22" })).toEqual({ values: { slug: "abc", ids: ["1", "22"] }, errors: {}, warnings: {} });
    expect(paramValues(params, { slug: "abc1", ids: "1\nx" })).toEqual({
      values: { slug: "abc1", ids: ["1", "x"] },
      errors: {},
      warnings: {
        slug: "may not match [a-z]+ (the server decides)",
        ids: "may not match [0-9]+ (the server decides)",
      },
    });
  });

  it("does not block on a pattern JavaScript reads differently from Rust", () => {
    // `\d` is ASCII in JavaScript, Unicode in Rust's `regex`: "٣" (Arabic-Indic three) passes there.
    const r = paramValues([p("n", { pattern: "\\d+" })], { n: "٣" });
    expect(r.errors).toEqual({});
    expect(r.values).toEqual({ n: "٣" });
    expect(Object.keys(r.warnings)).toEqual(["n"]);
  });

  it("still blocks a type error or a missing required value beside a pattern", () => {
    const params = [p("n", { type: "integer", pattern: "[0-9]+" }), p("s", { required: true, pattern: "[a-z]+" })];
    expect(paramValues(params, { n: "x", s: "" })).toEqual({
      values: {},
      errors: { n: "not a whole number", s: "required" },
      warnings: {},
    });
  });

  it("leaves a pattern JavaScript cannot compile to the server", () => {
    expect(paramValues([p("s", { pattern: "(?P<x>a)" })], { s: "b" })).toEqual({ values: { s: "b" }, errors: {}, warnings: {} });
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
