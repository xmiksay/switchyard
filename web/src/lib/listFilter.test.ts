import { describe, expect, it } from "vitest";
import { applyFilter, facetViews, fromQuery, isActive, terms, toggled, toQuery, wantsFacets } from "./listFilter";
import type { FacetDef, FilterState } from "./listFilter";

interface Row {
  slug: string;
  scope: string;
  tags: string[];
}

const rows: Row[] = [
  { slug: "crm-list", scope: "space", tags: ["crm", "read"] },
  { slug: "crm-write", scope: "personal", tags: ["crm"] },
  { slug: "mail-send", scope: "space", tags: ["mail"] },
  { slug: "misc", scope: "personal", tags: [] },
];
const defs: FacetDef<Row>[] = [
  { key: "tag", label: "tag", values: (r) => r.tags, tags: true },
  { key: "scope", label: "scope", values: (r) => [r.scope] },
];
const text = (r: Row) => [r.slug];
const st = (q: string, selected: FilterState["selected"] = {}): FilterState => ({ q, selected });
const slugs = (s: FilterState) => applyFilter(rows, text, defs, s).map((r) => r.slug);

describe("applyFilter", () => {
  it("passes everything without a filter", () => {
    expect(slugs(st(""))).toEqual(["crm-list", "crm-write", "mail-send", "misc"]);
  });
  it("matches every text term, case-insensitively", () => {
    expect(slugs(st("CRM"))).toEqual(["crm-list", "crm-write"]);
    expect(slugs(st("crm  list"))).toEqual(["crm-list"]);
    expect(terms("  a  B ")).toEqual(["a", "b"]);
  });
  it("ORs values within a facet and ANDs facets", () => {
    expect(slugs(st("", { tag: ["crm", "mail"] }))).toEqual(["crm-list", "crm-write", "mail-send"]);
    expect(slugs(st("", { tag: ["crm"], scope: ["space"] }))).toEqual(["crm-list"]);
    expect(slugs(st("mail", { tag: ["crm"] }))).toEqual([]);
  });
});

describe("facetViews", () => {
  it("counts disjunctively and sorts by count", () => {
    const [tag, scope] = facetViews(rows, text, defs, st("", { tag: ["crm"] }));
    // The tag facet ignores its own selection: every tag keeps its count.
    expect(tag.options.map((o) => [o.value, o.count, o.selected])).toEqual([
      ["crm", 2, true],
      ["mail", 1, false],
      ["read", 1, false],
    ]);
    // The scope facet counts only rows tagged crm.
    expect(scope.options.map((o) => [o.value, o.count])).toEqual([
      ["personal", 1],
      ["space", 1],
    ]);
  });
  it("keeps a selected value no row carries, with count 0", () => {
    const [tag] = facetViews(rows, text, defs, st("", { tag: ["gone"] }));
    expect(tag.options.find((o) => o.value === "gone")).toMatchObject({ count: 0, selected: true });
  });
  it("applies the text to every count", () => {
    const [, scope] = facetViews(rows, text, defs, st("mail"));
    expect(scope.options.map((o) => [o.value, o.count])).toEqual([
      ["space", 1],
      ["personal", 0],
    ]);
  });
});

describe("thresholds and state", () => {
  it("wants facets for many rows or many values", () => {
    const few = facetViews(rows, text, defs, st(""));
    expect(wantsFacets(rows.length, few)).toBe(false);
    expect(wantsFacets(13, few)).toBe(true);
    const many = [{ ...few[0], options: Array.from({ length: 9 }, (_, i) => ({ value: `${i}`, label: `${i}`, count: 1, selected: false })) }];
    expect(wantsFacets(3, many)).toBe(true);
  });
  it("toggles a value and knows when a filter is active", () => {
    const s1 = toggled({}, "tag", "crm");
    expect(s1).toEqual({ tag: ["crm"] });
    expect(toggled(s1, "tag", "crm")).toEqual({ tag: [] });
    expect(isActive(st(" "))).toBe(false);
    expect(isActive(st("", { tag: [] }))).toBe(false);
    expect(isActive(st("", s1))).toBe(true);
  });
});

describe("URL query", () => {
  const keys = ["tag", "scope"];
  it("reads repeated keys and the text", () => {
    expect(fromQuery({ q: "crm", tag: ["a", "b"], scope: "space", other: "x" }, keys)).toEqual({
      q: "crm",
      selected: { tag: ["a", "b"], scope: ["space"] },
    });
    expect(fromQuery({ tag: [null, ""] }, keys)).toEqual({ q: "", selected: {} });
  });
  it("writes only its own keys and keeps the rest", () => {
    const q = toQuery({ other: "x", tag: "old", q: "old" }, keys, st("new", { tag: ["a", "b"], scope: ["space"] }));
    expect(q).toEqual({ other: "x", q: "new", tag: ["a", "b"], scope: "space" });
    expect(toQuery({ tag: "a", q: "z" }, keys, st(""))).toEqual({});
  });
  it("namespaces keys with a prefix", () => {
    const q = toQuery({ tag: "page" }, keys, st("x", { tag: ["s"] }), "space_");
    expect(q).toEqual({ tag: "page", space_q: "x", space_tag: "s" });
    expect(fromQuery(q, keys, "space_")).toEqual({ q: "x", selected: { tag: ["s"] } });
  });
  it("round-trips", () => {
    const s = st("a b", { tag: ["x", "y"] });
    expect(fromQuery(toQuery({}, keys, s), keys)).toEqual(s);
  });
});
