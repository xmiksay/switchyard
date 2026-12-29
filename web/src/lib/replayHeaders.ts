// A replayed delivery's headers (#50): the server takes a map of strings, while YAML reads
// `x-github-hook-id: 123456789` as a number and `x-flag: true` as a bool. A scalar goes out as the
// text it was written as (`007` stays `007`, `1.0` stays `1.0`); a null, list or map is refused,
// since no header carries one.
import { parse } from "yaml";
import { parseStructured } from "./structured";

export function replayHeaders(text: string): { value: Record<string, string> } | { error: string } {
  const parsed = parseStructured(text);
  if ("error" in parsed) {
    const at = parsed.error.line ? ` at line ${parsed.error.line}` : "";
    return { error: `headers: not valid YAML or JSON${at} (${parsed.error.message})` };
  }
  const v = parsed.value;
  if (typeof v !== "object" || v === null || Array.isArray(v)) {
    return { error: "headers: must be a map of header name to value" };
  }
  // The failsafe schema reads every scalar as its source text; JSON is YAML flow, so this holds for
  // JSON input too.
  let source: Record<string, unknown> = {};
  try {
    const raw: unknown = parse(text, { schema: "failsafe" });
    if (typeof raw === "object" && raw !== null) source = raw as Record<string, unknown>;
  } catch {
    // Read by the core schema already; the values' own text below will do.
  }
  const out: Record<string, string> = {};
  for (const [name, value] of Object.entries(v as Record<string, unknown>)) {
    if (value === null) return { error: `headers: ${name} has no value (quote it to send the text "null")` };
    if (typeof value === "object") return { error: `headers: ${name} must be one value, not a list or map` };
    const written = source[name];
    out[name] = typeof value === "string" ? value : typeof written === "string" ? written : String(value);
  }
  return { value: out };
}
