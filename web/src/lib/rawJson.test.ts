import { describe, expect, it } from "vitest";
import { hasUnsafeInteger, integerBeyond64, jsonMember, prettyJsonSource } from "./rawJson";

const BIG = "12345678901234567891";

describe("raw JSON", () => {
  it("cuts a top-level member out of the source, as written", () => {
    const src = `{"key":"k","value":{"id":${BIG},"s":"a\\"},b","l":[1,{"x":[]}]},"version":3}`;
    expect(jsonMember(src, "value")).toBe(`{"id":${BIG},"s":"a\\"},b","l":[1,{"x":[]}]}`);
    expect(jsonMember(src, "version")).toBe("3");
    expect(jsonMember(src, "id")).toBeUndefined();
    expect(jsonMember('{"a":{"value":1}}', "value")).toBeUndefined();
    expect(jsonMember('{ "value" : null }', "value")).toBe("null");
    expect(jsonMember(`{"value":-${BIG}}`, "value")).toBe(`-${BIG}`);
  });

  it("indents without touching a token", () => {
    expect(prettyJsonSource(`{"a":[${BIG},1.50,{}],"b":{"c":"x, y"},"d":[]}`)).toBe(
      `{\n  "a": [\n    ${BIG},\n    1.50,\n    {}\n  ],\n  "b": {\n    "c": "x, y"\n  },\n  "d": []\n}`,
    );
    expect(prettyJsonSource("true")).toBe("true");
  });

  it("finds integers a JS number would round", () => {
    expect(hasUnsafeInteger(`{"id":${BIG}}`)).toBe(true);
    expect(hasUnsafeInteger("[-9007199254740993]")).toBe(true);
    expect(hasUnsafeInteger(`{"id":9007199254740991,"f":1e300,"s":"${BIG}"}`)).toBe(false);
  });

  it("finds integers outside i64..=u64", () => {
    expect(integerBeyond64(`[${BIG},18446744073709551615,-9223372036854775808,1e30,"${BIG}0"]`)).toBeUndefined();
    expect(integerBeyond64('{"a":1,"b":18446744073709551616}')).toBe("18446744073709551616");
    expect(integerBeyond64("-9223372036854775809")).toBe("-9223372036854775809");
  });
});
