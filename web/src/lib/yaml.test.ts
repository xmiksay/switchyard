import { describe, expect, it } from "vitest";
import { parse } from "yaml";
import { compareKeys, toYaml, toYamlSegments } from "./yaml";

/** What a YAML 1.1 reader would also have to see as a string: parse with both schemas. */
function roundTrips(value: unknown): void {
  const text = toYaml(value);
  expect(parse(text), text).toEqual(value);
  expect(parse(text, { version: "1.1" }), text).toEqual(value);
}

describe("toYaml", () => {
  it("renders a multi-line string as a literal block scalar", () => {
    const source = 'let x = api("crm", "get", #{}).await?;\n#{ "x": x }';
    expect(toYaml({ source })).toBe('source: |-\n  let x = api("crm", "get", #{}).await?;\n  #{ "x": x }\n');
    expect(toYaml({ out: "a\nb\n" })).toBe("out: |\n  a\n  b\n");
    expect(toYaml({ out: "a\n\n\n" })).toBe("out: |+\n  a\n\n\n");
  });

  it("sorts keys at every depth", () => {
    expect(toYaml({ b: 1, a: { d: [{ z: 1, x: 2 }], c: true } })).toBe(
      "a:\n  c: true\n  d:\n    - x: 2\n      z: 1\nb: 1\n",
    );
  });

  it("sorts keys by UTF-8 bytes like serde's BTreeMap, not by UTF-16 code units", () => {
    const astral = "\u{1F600}";
    const privateUse = "\uE000";
    expect(Object.keys(parse(toYaml({ [astral]: 1, [privateUse]: 2, ab: 3, a: 4 })))).toEqual(["a", "ab", privateUse, astral]);
    expect([astral, privateUse].sort(compareKeys)).toEqual([privateUse, astral]);
    expect(["ab", "a", ""].sort(compareKeys)).toEqual(["", "a", "ab"]);
  });

  it("quotes every string a reader could take for something else", () => {
    const ambiguous = [
      "", "true", "False", "yes", "No", "on", "OFF", "y", "n", "null", "Null", "~",
      "1", "-1", "+1", "1.5", ".5", "1e3", "0x1F", "0o17", "0b101", ".inf", "-.Inf", ".NaN",
      "2024-01-01", "12:30", "1:20:30", "1_000", "<<", "=", "---", "...", " lead", "trail ",
      "a: b", "a #c", "end:", "- item", "? q", "[x]", "{x}", "#c", "&a", "*a", "!t", "|", ">",
      "'q", '"q', "%d", "@x", "`x", "tab\there", "cr\rhere", "nul\u0000", "del\u007f", "nel\u0085",
      "ls\u2028", "bom\ufeff", "lone\ud800",
    ];
    for (const s of ambiguous) {
      const text = toYaml({ k: s });
      expect(text.startsWith('k: "'), text).toBe(true);
      roundTrips({ k: s });
    }
    expect(toYaml({ k: "plain text" })).toBe("k: plain text\n");
  });

  it("keeps numbers, bools and null as such", () => {
    expect(toYaml({ a: 1, b: 1.5, c: false, d: null, e: -0 })).toBe("a: 1\nb: 1.5\nc: false\nd: null\ne: 0\n");
  });

  it("writes exponent floats with a dot so a YAML 1.1 reader keeps them numbers", () => {
    expect(toYaml({ big: 1e21, small: 1e-7, neg: -2e-9, frac: 1.5e300 })).toBe(
      "big: 1.0e+21\nfrac: 1.5e+300\nneg: -2.0e-9\nsmall: 1.0e-7\n",
    );
    roundTrips({ big: 1e21, small: 1e-7, neg: -2e-9, frac: 1.5e300, max: Number.MAX_VALUE, min: Number.MIN_VALUE });
    roundTrips([1e21, 1e-7]);
  });

  it("renders empty collections inline", () => {
    expect(toYaml({ a: {}, b: [] })).toBe("a: {}\nb: []\n");
    expect(toYaml({})).toBe("{}\n");
    expect(toYaml([])).toBe("[]\n");
    expect(toYaml(null)).toBe("null\n");
  });

  it("round-trips without loss", () => {
    const cases: unknown[] = [
      { source: "fn main() {\n    let a = 1;\n}\n", n: 3, nested: [[1, [2, "x"]], { k: ["a\nb", "c"] }] },
      { indented: "  starts indented\nnext", spacesOnly: "a\n  \nb", trailingSpaces: "a\n  ", tabs: "\tx\ny" },
      { leadingBlank: "\nafter", manyTrailing: "x\n\n", crlf: "a\r\nb", ctl: "a\u0001\nb" },
      ["- not an item\nline", "  indented item\nline", { "": "empty key", "a: b": 1, "1": "num key" }],
      "top\nlevel",
      "  top indented\nlevel",
      "x",
      42,
      { "emoji 😀": "😀\nsecond", unicode: "žluťoučký kůň\núpěl" },
      { [`k${"x".repeat(1200)}`]: "long key" },
    ];
    for (const c of cases) roundTrips(c);
  });

  it("drops undefined members like JSON does", () => {
    expect(toYaml({ a: undefined, b: 1 })).toBe("b: 1\n");
  });
});

describe("toYamlSegments", () => {
  it("marks a script source as Rust and a setup step's run as shell", () => {
    const segs = toYamlSegments({ script: { source: "let a = 1;\na" }, setup: [{ run: "echo a\necho b" }] });
    expect(segs.find((s) => s.lang === "rust")?.text).toBe("    let a = 1;\n    a\n");
    expect(segs.find((s) => s.lang === "bash")?.text).toBe("      echo a\n      echo b\n");
    expect(segs.map((s) => s.text).join("")).toBe(toYaml({ script: { source: "let a = 1;\na" }, setup: [{ run: "echo a\necho b" }] }));
  });

  it("marks a command's script lines as shell", () => {
    const segs = toYamlSegments({ script: ["echo $A", "true"] });
    expect(segs.filter((s) => s.lang === "bash").map((s) => s.text)).toEqual(["echo $A"]);
  });
});
