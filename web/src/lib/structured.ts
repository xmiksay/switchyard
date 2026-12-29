// Structured inputs (#50): a field that takes data (a schema, test args, setup steps) accepts YAML
// or JSON and the API still gets JSON. JSON is tried first so its exact semantics hold for JSON
// text; YAML 1.2 (core schema) is a superset of it for everything else.
import { parse, YAMLParseError } from "yaml";
import { toYaml } from "./yaml";
import { readDataFormat } from "@/composables/useDataFormat";

export interface StructuredError {
  message: string;
  /** 1-based, when the parser knows where. */
  line?: number;
  column?: number;
  /** Offsets into the text, for an editor's marker. */
  from?: number;
  to?: number;
}

export type StructuredResult = { value: unknown } | { error: StructuredError };

/** `text` as a JSON value, read as JSON or YAML. Empty text is an error, not `null`. */
export function parseStructured(text: string): StructuredResult {
  if (text.trim() === "") return { error: { message: "empty" } };
  let value: unknown;
  try {
    // `1e999` is valid JSON that parses to Infinity, which has no JSON form: checked below too.
    value = JSON.parse(text);
    return jsonValue(value);
  } catch {
    // Not JSON: read it as YAML below.
  }
  try {
    value = parse(text, { schema: "core", uniqueKeys: true, maxAliasCount: 100 });
  } catch (e) {
    if (e instanceof YAMLParseError) {
      const at = e.linePos?.[0];
      return {
        error: { message: e.message.split("\n")[0] ?? "parse error", line: at?.line, column: at?.col, from: e.pos[0], to: e.pos[1] },
      };
    }
    return { error: { message: e instanceof Error ? e.message : "parse error" } };
  }
  return jsonValue(value);
}

function jsonValue(value: unknown): StructuredResult {
  const bad = nonJson(value);
  return bad ? { error: { message: bad } } : { value };
}

/** A structured field's parse error as one message, worded the same for every field. */
export function structuredError(label: string, error: StructuredError): string {
  const at = error.line ? ` at line ${error.line}` : "";
  return `${label}: not valid YAML or JSON${at} (${error.message})`;
}

/** `text` (YAML or JSON) as a JSON value of the wanted shape, or the problem. A `schema` is a JSON
 * Schema: an object or a boolean (`true` accepts anything, `false` nothing). */
export function parseJsonField<T>(
  label: string,
  text: string,
  shape: "object" | "array" | "schema",
): { value: T } | { error: string } {
  const parsed = parseStructured(text);
  if ("error" in parsed) return { error: structuredError(label, parsed.error) };
  const value = parsed.value;
  const isObject = typeof value === "object" && value !== null && !Array.isArray(value);
  const ok = shape === "array" ? Array.isArray(value) : isObject || (shape === "schema" && typeof value === "boolean");
  const wanted = shape === "schema" ? "an object or boolean" : `an ${shape}`;
  return ok ? { value: value as T } : { error: `${label}: must be ${wanted}` };
}

/** Why a parsed YAML value has no JSON form, or null when it has one. */
function nonJson(v: unknown): string | null {
  if (typeof v === "number" && !Number.isFinite(v)) return `${v} is not a JSON number`;
  if (Array.isArray(v)) {
    for (const item of v) {
      const bad = nonJson(item);
      if (bad) return bad;
    }
  } else if (typeof v === "object" && v !== null) {
    for (const item of Object.values(v)) {
      const bad = nonJson(item);
      if (bad) return bad;
    }
  }
  return null;
}

/** A value as editable text, in the format the viewer prefers (YAML by default). */
export function formatStructured(value: unknown): string {
  return readDataFormat() === "json" ? JSON.stringify(value, null, 2) : toYaml(value);
}
