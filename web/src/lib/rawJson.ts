// JSON handled as source text, never as JS values: an integer beyond 2^53 (a script's `u64` id)
// survives only while nobody turns it into a `number`. Used where a value is shown, edited and
// sent back exactly (the state entry editor, #86). Every function expects valid JSON text.

interface Token {
  /** `{ } [ ] , :`, or `v` for a string, number or literal. */
  t: string;
  start: number;
  end: number;
}

const NUMBER = /-?\d+(?:\.\d+)?(?:[eE][+-]?\d+)?/y;
const LITERAL = /true|false|null/y;

function tokens(src: string): Token[] {
  const out: Token[] = [];
  let i = 0;
  while (i < src.length) {
    const c = src[i]!;
    if (c === " " || c === "\n" || c === "\r" || c === "\t") {
      i++;
    } else if ("{}[],:".includes(c)) {
      out.push({ t: c, start: i, end: ++i });
    } else if (c === '"') {
      let j = i + 1;
      while (j < src.length && src[j] !== '"') j += src[j] === "\\" ? 2 : 1;
      out.push({ t: "v", start: i, end: (i = j + 1) });
    } else {
      const re = c === "-" || (c >= "0" && c <= "9") ? NUMBER : LITERAL;
      re.lastIndex = i;
      if (!re.test(src)) throw new SyntaxError(`unexpected ${c} at ${i}`);
      out.push({ t: "v", start: i, end: (i = re.lastIndex) });
    }
  }
  return out;
}

/** The source text of a top-level object's member `key`, or undefined when it has none. */
export function jsonMember(src: string, key: string): string | undefined {
  const ts = tokens(src);
  let depth = 0;
  for (let i = 0; i < ts.length; i++) {
    const tok = ts[i]!;
    if (tok.t === "{" || tok.t === "[") depth++;
    else if (tok.t === "}" || tok.t === "]") depth--;
    else if (depth === 1 && tok.t === "v" && ts[i + 1]?.t === ":" && JSON.parse(src.slice(tok.start, tok.end)) === key) {
      const from = ts[i + 2];
      if (!from) return undefined;
      let d = 0;
      let j = i + 2;
      for (; j < ts.length; j++) {
        const t = ts[j]!.t;
        if (t === "{" || t === "[") d++;
        else if (t === "}" || t === "]") d--;
        if (d < 0 || (d === 0 && t === ",")) break;
      }
      return src.slice(from.start, ts[j - 1]!.end);
    }
  }
  return undefined;
}

/** `src` indented by two spaces, every token kept as written. */
export function prettyJsonSource(src: string): string {
  const ts = tokens(src);
  let out = "";
  let depth = 0;
  const nl = () => "\n" + "  ".repeat(depth);
  for (let i = 0; i < ts.length; i++) {
    const tok = ts[i]!;
    const next = ts[i + 1]?.t;
    if ((tok.t === "{" && next === "}") || (tok.t === "[" && next === "]")) {
      out += tok.t + next;
      i++;
    } else if (tok.t === "{" || tok.t === "[") {
      depth++;
      out += tok.t + nl();
    } else if (tok.t === "}" || tok.t === "]") {
      depth--;
      out += nl() + tok.t;
    } else if (tok.t === ",") {
      out += "," + nl();
    } else if (tok.t === ":") {
      out += ": ";
    } else {
      out += src.slice(tok.start, tok.end);
    }
  }
  return out;
}

/** Whether `src` holds an integer a JS number cannot represent exactly. */
export function hasUnsafeInteger(src: string): boolean {
  return tokens(src).some((tok) => {
    const text = src.slice(tok.start, tok.end);
    return /^-?\d+$/.test(text) && !Number.isSafeInteger(Number(text));
  });
}

const I64_MIN = -(2n ** 63n);
const U64_MAX = 2n ** 64n - 1n;

/** The first integer in `src` outside `i64..=u64`, which the server could keep only as a float. */
export function integerBeyond64(src: string): string | undefined {
  for (const tok of tokens(src)) {
    const text = src.slice(tok.start, tok.end);
    if (/^-?\d+$/.test(text) && (BigInt(text) < I64_MIN || BigInt(text) > U64_MAX)) return text;
  }
  return undefined;
}
