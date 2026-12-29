// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import { formatStructured, parseJsonField, parseStructured, structuredError } from "./structured";
import { setDataFormat } from "@/composables/useDataFormat";
import { memoryStorage, throwingStorage } from "@/test/storage";

describe("parseStructured", () => {
  it("reads JSON", () => {
    expect(parseStructured('{"a": [1, "x"]}')).toEqual({ value: { a: [1, "x"] } });
  });

  it("reads YAML into the same JSON value", () => {
    expect(parseStructured("type: object\nrequired:\n  - name\n")).toEqual({
      value: { type: "object", required: ["name"] },
    });
    expect(parseStructured("run: |\n  echo a\n  echo b\n")).toEqual({ value: { run: "echo a\necho b\n" } });
  });

  it("keeps YAML 1.1 words as strings (core schema)", () => {
    expect(parseStructured("a: yes\nb: on")).toEqual({ value: { a: "yes", b: "on" } });
  });

  it("reports where a YAML error is", () => {
    const r = parseStructured("a: 1\nb: [unclosed\n");
    expect("error" in r && r.error.line).toBeTruthy();
    const dup = parseStructured("a: 1\na: 2\n");
    expect("error" in dup).toBe(true);
  });

  it("refuses what has no JSON form and empty text", () => {
    expect("error" in parseStructured("a: .inf")).toBe(true);
    expect("error" in parseStructured("   ")).toBe(true);
  });

  it("refuses a JSON number out of range rather than reading it as null", () => {
    expect(parseStructured('{"max": 1e999}')).toEqual({ error: { message: "Infinity is not a JSON number" } });
    expect(parseStructured("[1, -1e999]")).toEqual({ error: { message: "-Infinity is not a JSON number" } });
    expect(parseStructured('{"max": 1e308}')).toEqual({ value: { max: 1e308 } });
  });

  it("feeds the forms' shape check", () => {
    expect(parseJsonField("setup", "- run: make\n", "array")).toEqual({ value: [{ run: "make" }] });
    const bad = parseJsonField("schema", "a: [", "schema");
    expect("error" in bad && bad.error).toMatch(/^schema: not valid YAML or JSON at line/);
  });

  it("parses JSON fields by shape", () => {
    expect(parseJsonField("schema", '{"type":"object"}', "object")).toEqual({ value: { type: "object" } });
    expect(parseJsonField("setup", "[]", "array")).toEqual({ value: [] });
    expect("error" in parseJsonField("schema", "[]", "object")).toBe(true);
    expect("error" in parseJsonField("schema", "{", "object")).toBe(true);
    expect("error" in parseJsonField("schema", "true", "object")).toBe(true);
  });

  it("accepts a boolean JSON Schema", () => {
    expect(parseJsonField("schema", "true", "schema")).toEqual({ value: true });
    expect(parseJsonField("schema", "false", "schema")).toEqual({ value: false });
    expect(parseJsonField("schema", "{}", "schema")).toEqual({ value: {} });
    expect(parseJsonField("schema", "[]", "schema")).toEqual({ error: "schema: must be an object or boolean" });
    expect("error" in parseJsonField("schema", "null", "schema")).toBe(true);
  });

  it("words a parse error the same for every field", () => {
    expect(structuredError("body", { message: "bad", line: 3 })).toBe("body: not valid YAML or JSON at line 3 (bad)");
    expect(structuredError("headers", { message: "empty" })).toBe("headers: not valid YAML or JSON (empty)");
  });
});

describe("formatStructured", () => {
  afterEach(() => setDataFormat("yaml"));

  it("writes the viewer's format and reads back the same value", () => {
    const value = { type: "object", properties: { n: { type: "integer" } }, description: "two\nlines" };
    setDataFormat("yaml");
    const yaml = formatStructured(value);
    expect(yaml).toContain("description: |-");
    expect(parseStructured(yaml)).toEqual({ value });
    setDataFormat("json");
    expect(formatStructured(value)).toBe(JSON.stringify(value, null, 2));
  });
});

describe("data format persistence", () => {
  afterEach(() => {
    vi.unstubAllGlobals();
    vi.resetModules();
  });

  it("remembers the choice", async () => {
    const storage = memoryStorage();
    vi.stubGlobal("localStorage", storage);
    vi.resetModules();
    const first = await import("@/composables/useDataFormat");
    expect(first.readDataFormat()).toBe("yaml");
    first.setDataFormat("json");
    expect(storage.getItem("sy.dataFormat")).toBe("json");
    vi.resetModules();
    const reloaded = await import("@/composables/useDataFormat");
    expect(reloaded.readDataFormat()).toBe("json");
  });

  it("works when storage throws", async () => {
    vi.stubGlobal("localStorage", throwingStorage());
    vi.resetModules();
    const mod = await import("@/composables/useDataFormat");
    expect(mod.readDataFormat()).toBe("yaml");
    mod.setDataFormat("json");
    expect(mod.readDataFormat()).toBe("json");
  });
});
