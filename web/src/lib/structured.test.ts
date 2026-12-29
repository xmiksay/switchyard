// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import { formatStructured, parseStructured } from "./structured";
import { parseJsonField } from "./agents";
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

  it("feeds the forms' shape check", () => {
    expect(parseJsonField("setup", "- run: make\n", "array")).toEqual({ value: [{ run: "make" }] });
    const bad = parseJsonField("schema", "a: [", "schema");
    expect("error" in bad && bad.error).toMatch(/^schema: not valid YAML or JSON at line/);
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
