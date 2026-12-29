// The typed param form of an agent's test panel (#51): one field per param, prefilled with its
// default, checked like `command::render::render_params` checks it on the server — so a mistake
// shows while typing. A missing required value or a wrong type blocks; a `pattern` (matched in
// full against the value's text, every item of a list) only warns, since JavaScript's `\d`, `\w`
// and `\b` are ASCII where Rust's `regex` is Unicode. The server checks again on every preview
// and run.
import type { PackCommandParam } from "@/api";

/** A field's raw state, always text: a text or number input's, a list's (one item per line), a
 * boolean's `"true"` / `"false"` / `""` (unset), an enum member's JSON (`""` = none) — the value
 * itself, not its position, so a reordered `enum_values` never turns it into another member. */
export type ParamField = string;

/** The field a param starts with: its default, else empty. */
export function initialField(p: PackCommandParam): ParamField {
  const d = p.default;
  if (d === undefined || d === null) return "";
  if (p.enum_values?.length) return enumKey(d);
  if (p.type === "boolean") return d === true ? "true" : d === false ? "false" : "";
  if (p.type === "string_array") return Array.isArray(d) ? d.map(String).join("\n") : "";
  return typeof d === "string" ? d : JSON.stringify(d);
}

/** An enum member's field text. */
export function enumKey(v: unknown): string {
  return JSON.stringify(v);
}

export function initialFields(params: PackCommandParam[]): Record<string, ParamField> {
  return Object.fromEntries(params.map((p) => [p.name, initialField(p)]));
}

/** `^(?:pattern)$` as the server builds it; null when JavaScript cannot compile it (Rust's
 * `regex` syntax differs in places) — then only the server checks it. */
function fullMatch(pattern: string | undefined): RegExp | null {
  if (!pattern) return null;
  try {
    return new RegExp(`^(?:${pattern})$`, "u");
  } catch {
    return null;
  }
}

type Converted = { value: unknown } | { omitted: true } | { error: string };

const INTEGER = /^-?\d+$/;
/** Plain decimal notation: no hex, exponent, `Infinity` or blanks, which `Number()` takes. */
const DECIMAL = /^-?(?:\d+(?:\.\d*)?|\.\d+)$/;

function convert(p: PackCommandParam, field: ParamField): Converted {
  if (p.enum_values?.length) {
    if (field === "") return { omitted: true };
    const member = p.enum_values.find((v) => enumKey(v) === field);
    return member === undefined ? { error: "not one of the values" } : { value: member };
  }
  if (p.type === "boolean") {
    if (field === "") return { omitted: true };
    return field === "true" || field === "false" ? { value: field === "true" } : { error: "not true or false" };
  }
  // Values go as typed — the server takes a string verbatim, blanks included: only an empty
  // field (or, in a list, an empty line) is no value.
  if (p.type === "string_array") {
    const items = field.split("\n").filter((s) => s !== "");
    return items.length === 0 ? { omitted: true } : { value: items };
  }
  if (field === "") return { omitted: true };
  // A number's surrounding blanks are no part of it; a blank-only one is no number.
  const text = field.trim();
  if (p.type === "integer") {
    if (!INTEGER.test(text)) return { error: "not a whole number" };
    const n = Number(text);
    return Number.isSafeInteger(n) ? { value: n } : { error: "too large to send exactly" };
  }
  if (p.type === "number") return DECIMAL.test(text) ? { value: Number(text) } : { error: "not a number" };
  return { value: field };
}

function scalarText(v: unknown): string {
  return typeof v === "string" ? v : JSON.stringify(v);
}

export interface ParamFormResult {
  /** The `vars` body: only the params given a value. */
  values: Record<string, unknown>;
  /** Param name → why its value would be refused (blocks preview and run). */
  errors: Record<string, string>;
  /** Param name → a pattern it seems not to match here; the value is still sent. */
  warnings: Record<string, string>;
}

/** The params' values for the API, what the server would refuse, and what it may refuse. */
export function paramValues(params: PackCommandParam[], fields: Record<string, ParamField>): ParamFormResult {
  const values: Record<string, unknown> = {};
  const errors: Record<string, string> = {};
  const warnings: Record<string, string> = {};
  for (const p of params) {
    const c = convert(p, fields[p.name] ?? initialField(p));
    if ("error" in c) {
      errors[p.name] = c.error;
      continue;
    }
    if ("omitted" in c) {
      if (p.required) errors[p.name] = "required";
      continue;
    }
    const re = fullMatch(p.pattern);
    const texts = Array.isArray(c.value) ? c.value.map(scalarText) : [scalarText(c.value)];
    if (re && !p.enum_values?.length && texts.some((t) => !re.test(t))) {
      warnings[p.name] = `may not match ${p.pattern} (the server decides)`;
    }
    values[p.name] = c.value;
  }
  return { values, errors, warnings };
}

/** `prompt_template` with each `{{param}}` replaced by its value (a string verbatim, anything
 * else as JSON, a missing one as nothing) — `agent::prompt::render`'s template part. */
export function renderTemplate(template: string, values: Record<string, unknown>): string {
  return template.replace(/\{\{([\s\S]*?)\}\}/g, (_, raw: string) => {
    const v = values[raw.trim()];
    return v === undefined ? "" : scalarText(v);
  });
}

/** The whole prompt a run gets (`agent::prompt::render`): `/skill ` first, then the rendered
 * template, then the free text as `<input>` data. The server also escapes a closing `</input>`
 * inside the text; this preview does not, as the run's own record shows what was sent. */
export function renderPrompt(template: string, values: Record<string, unknown>, input: string, skill: string): string {
  const head = skill ? `/${skill} ` : "";
  const tail = input ? `\n\n<input>\n${input}\n</input>` : "";
  return `${head}${renderTemplate(template, values)}${tail}`;
}

/** A template cut into text and `{{param}}` placeholders, for highlighting them. */
export function templateParts(template: string): { text: string; placeholder: boolean }[] {
  const out: { text: string; placeholder: boolean }[] = [];
  let last = 0;
  for (const m of template.matchAll(/\{\{[\s\S]*?\}\}/g)) {
    const at = m.index ?? 0;
    if (at > last) out.push({ text: template.slice(last, at), placeholder: false });
    out.push({ text: m[0], placeholder: true });
    last = at + m[0].length;
  }
  if (last < template.length) out.push({ text: template.slice(last), placeholder: false });
  return out;
}
