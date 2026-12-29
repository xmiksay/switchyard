// A small, deterministic YAML emitter for showing JSON values (#50). Own code rather than the
// `yaml` package's stringify because the viewer needs two things it does not give: keys sorted
// exactly like the server's JSON, and the text split into segments so a block scalar holding code
// (a script's `source`, a setup step's `run`) can be highlighted in its own language.
//
// Never lossy: every string that a YAML 1.1 or 1.2 reader could take for something else (a
// number, a bool, null, a date, a sexagesimal) is quoted; a string a block scalar cannot carry
// exactly (control characters, a CR, a lone surrogate) is double-quoted with escapes. The tests
// round-trip every case through the `yaml` parser.

/** A highlighting language: `yaml` for the structure, the others for a block scalar's body. */
export type SegmentLang = "yaml" | "rust" | "bash" | "markdown" | "text";

export interface Segment {
  text: string;
  lang: SegmentLang;
}

/** What a block scalar under a key holds, by the key's name (the definitions' own field names). */
const CODE_KEYS: Record<string, SegmentLang> = {
  source: "rust",
  run: "bash",
  script: "bash",
  prompt: "markdown",
  prompt_template: "markdown",
  system_prompt: "markdown",
  body: "markdown",
  text: "markdown",
  last_text: "markdown",
};

/** `value` as YAML text. */
export function toYaml(value: unknown): string {
  return toYamlSegments(value)
    .map((s) => s.text)
    .join("");
}

/** `value` as YAML, split into highlighting segments. */
export function toYamlSegments(value: unknown): Segment[] {
  const out = new Out();
  emitTop(out, value);
  return out.segments;
}

class Out {
  segments: Segment[] = [];
  push(text: string, lang: SegmentLang = "yaml"): void {
    const last = this.segments[this.segments.length - 1];
    if (last && last.lang === lang) last.text += text;
    else this.segments.push({ text, lang });
  }
}

type Json = null | boolean | number | string | Json[] | { [k: string]: Json };

function isMap(v: unknown): v is Record<string, Json> {
  return typeof v === "object" && v !== null && !Array.isArray(v);
}

/** Code point order, which is UTF-8 byte order: serde's `BTreeMap<String, _>` order. A plain
 * `.sort()` compares UTF-16 code units and puts an astral key (a surrogate pair, 0xD800…) before
 * one at U+E000–U+FFFF. */
export function compareKeys(a: string, b: string): number {
  let i = 0;
  let j = 0;
  while (i < a.length && j < b.length) {
    const x = a.codePointAt(i)!;
    const y = b.codePointAt(j)!;
    if (x !== y) return x - y;
    i += x > 0xffff ? 2 : 1;
    j += y > 0xffff ? 2 : 1;
  }
  return a.length - i - (b.length - j);
}

function sortedKeys(m: Record<string, unknown>): string[] {
  // Keys of a JSON object; `undefined` values are dropped exactly as JSON.stringify drops them.
  return Object.keys(m)
    .filter((k) => m[k] !== undefined)
    .sort(compareKeys);
}

function emitTop(out: Out, v: unknown): void {
  if (isMap(v) && sortedKeys(v).length > 0) emitMap(out, v, 0);
  else if (Array.isArray(v) && v.length > 0) emitSeq(out, v, 0, null);
  else if (typeof v === "string" && blockable(v, false)) emitBlock(out, v, 0, false, "text");
  else out.push(`${scalar(v)}\n`);
}

function emitMap(out: Out, m: Record<string, unknown>, indent: number, firstInline = false): void {
  sortedKeys(m).forEach((k, i) => {
    const pad = i === 0 && firstInline ? "" : " ".repeat(indent);
    const key = scalar(k);
    // An implicit key is limited to 1024 characters; a longer one needs the explicit form.
    out.push(key.length > 1000 ? `${pad}? ${key}\n${" ".repeat(indent)}:` : `${pad}${key}:`);
    emitValue(out, m[k], indent, CODE_KEYS[k] ?? "text");
  });
}

function emitSeq(out: Out, items: unknown[], indent: number, itemLang: SegmentLang | null, firstInline = false): void {
  items.forEach((item, i) => {
    const pad = i === 0 && firstInline ? "" : " ".repeat(indent);
    out.push(`${pad}- `);
    if (isMap(item) && sortedKeys(item).length > 0) emitMap(out, item, indent + 2, true);
    else if (Array.isArray(item) && item.length > 0) emitSeq(out, item, indent + 2, null, true);
    else if (typeof item === "string" && blockable(item, true)) emitBlock(out, item, indent, true, itemLang ?? "text");
    else if (typeof item === "string" && itemLang && plainSafe(item)) {
      out.push(item, itemLang);
      out.push("\n");
    } else out.push(`${scalar(item)}\n`);
  });
}

/** The value of a `key:` already written at `indent`. */
function emitValue(out: Out, v: unknown, indent: number, lang: SegmentLang): void {
  if (isMap(v) && sortedKeys(v).length > 0) {
    out.push("\n");
    emitMap(out, v, indent + 2);
  } else if (Array.isArray(v) && v.length > 0) {
    out.push("\n");
    // Lines of a command's `script` are shell, one per item.
    emitSeq(out, v, indent + 2, lang === "text" ? null : lang);
  } else if (typeof v === "string" && blockable(v, true)) {
    out.push(" ");
    emitBlock(out, v, indent, true, lang);
  } else {
    out.push(` ${scalar(v)}\n`);
  }
}

/** A literal block scalar whose header is being written after `key: ` / `- ` at `indent`. */
function emitBlock(out: Out, s: string, indent: number, nested: boolean, lang: SegmentLang): void {
  const trailing = /\n*$/.exec(s)?.[0].length ?? 0;
  const chomp = trailing === 0 ? "-" : trailing === 1 ? "" : "+";
  const lines = (trailing > 0 ? s.slice(0, -1) : s).split("\n");
  const firstContent = lines.find((l) => l.length > 0) ?? "";
  // Content indentation is auto-detected from the first non-empty line; one starting with a
  // space needs an explicit indicator (only nested, where it is relative to the key's column).
  const indicator = nested && firstContent.startsWith(" ") ? "2" : "";
  out.push(`|${indicator}${chomp}\n`);
  const pad = " ".repeat(indent + 2);
  out.push(lines.map((l) => (l.length > 0 ? pad + l : "")).join("\n") + "\n", lang);
}

// C0/C1 controls except tab and LF, DEL, NEL, the BOM, the Unicode line/paragraph separators
// (line breaks to a YAML 1.1 reader) and lone surrogates.
// eslint-disable-next-line no-control-regex -- matching control characters is the point
const UNSAFE = /[\x00-\x08\x0b-\x1f\x7f-\x9f\ufeff\u2028\u2029]|[\ud800-\udbff](?![\udc00-\udfff])|(?<![\ud800-\udbff])[\udc00-\udfff]/;
const UNSAFE_ALL = new RegExp(UNSAFE.source, "g");

/** Whether `s` goes out as a literal block scalar: multi-line and exactly representable. */
function blockable(s: string, nested: boolean): boolean {
  if (!s.includes("\n") || UNSAFE.test(s) || s.trim() === "") return false;
  const first = s.split("\n").find((l) => l.length > 0) ?? "";
  // A top-level block has no parent column for an indentation indicator; quote it instead.
  // Every non-empty line is padded past the content indentation, so a line of only spaces stays
  // content rather than becoming an empty line.
  return nested || !first.startsWith(" ");
}

const AMBIGUOUS = [
  /^(?:~|null|true|false|yes|no|on|off|y|n|<<|=)$/i,
  /^[-+]?\.?\d/, // anything a reader could take for a number, date, time or sexagesimal
  /^[-+]?\.(?:inf|nan)$/i,
  /^0[xob]/i,
  /^(?:---|\.\.\.)/, // document markers
];

/** Whether `s` can be written as a plain (unquoted) scalar and read back as the same string. */
function plainSafe(s: string): boolean {
  if (s === "" || s !== s.trim() || /[\n\t]/.test(s) || UNSAFE.test(s)) return false;
  if (/^[-?:,[\]{}#&*!|>'"%@`]/.test(s)) return false;
  if (s.includes(": ") || s.includes(" #") || s.endsWith(":")) return false;
  return !AMBIGUOUS.some((re) => re.test(s));
}

/** One scalar on a line: a JSON number/bool/null, a plain string, or a double-quoted one. */
function scalar(v: unknown): string {
  if (v === null || v === undefined) return "null";
  if (typeof v === "boolean") return String(v);
  if (typeof v === "number") return number(v);
  if (isMap(v)) return "{}";
  if (Array.isArray(v)) return "[]";
  const s = String(v);
  if (plainSafe(s)) return s;
  // A string with a CR (or another control in UNSAFE) lands here on purpose rather than in a block
  // scalar: a block scalar normalises line breaks and cannot carry one. JSON's escapes are valid
  // YAML double-quoted escapes; escape what JSON leaves raw but YAML must not see raw.
  return JSON.stringify(s).replace(UNSAFE_ALL, (c) => `\\u${c.charCodeAt(0).toString(16).padStart(4, "0")}`);
}

/** A JSON number as both YAML 1.1 and 1.2 read it back: JS writes `1e+21` and `1e-7`, which a
 * YAML 1.1 reader takes for strings, since its float needs a dot. */
function number(n: number): string {
  const s = String(n);
  return s.includes("e") && !s.includes(".") ? s.replace("e", ".0e") : s;
}
