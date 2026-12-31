import { describe, expect, it } from "vitest";
import {
  applyFilter,
  facetParams,
  facetViews,
  fromQuery,
  isActive,
  onlyTextChanged,
  pageFromQuery,
  SMALL_LIST,
  terms,
  toggled,
  toParams,
  toQuery,
  wantsFacets,
  withOffset,
} from "./listFilter";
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
  { key: "scope", label: "scope", options: () => ["space", "personal"], values: (r) => [r.scope] },
];
const text = (r: Row) => [r.slug];
const st = (q: string, selected: FilterState["selected"] = {}, tagMode: FilterState["tagMode"] = "any"): FilterState => ({ q, selected, tagMode });
const slugs = (s: FilterState) => applyFilter(rows, text, defs, s).map((r) => r.slug);
const page = { offset: 0, limit: 50 };

describe("applyFilter (client-side)", () => {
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
  it("requires every tag in tag mode all", () => {
    expect(slugs(st("", { tag: ["crm", "read"] }, "all"))).toEqual(["crm-list"]);
  });
});

describe("facetViews", () => {
  it("offers the fixed values first, then the rows' and the selected ones by label, without counts", () => {
    const [tag, scope] = facetViews(defs, rows, st("", { tag: ["gone"] }));
    expect(tag.options.map((o) => [o.value, o.selected])).toEqual([
      ["crm", false],
      ["gone", true],
      ["mail", false],
      ["read", false],
    ]);
    expect(scope.options.map((o) => o.value)).toEqual(["space", "personal"]);
    expect(tag.tags).toBe(true);
  });
  it("offers fixed values even with no rows", () => {
    const [tag, scope] = facetViews(defs, [], st(""));
    expect(tag.options).toEqual([]);
    expect(scope.options.map((o) => o.value)).toEqual(["space", "personal"]);
  });
  it("offers an open facet's values from the server, most frequent first with counts, plus the selected ones", () => {
    const model: FacetDef<Row> = { key: "model", label: "model", open: true };
    const counted = { model: [{ value: "opus", count: 12 }, { value: "haiku", count: 3 }] };
    const [view] = facetViews([model], rows, st("", { model: ["gone"] }), counted);
    expect(view.options.map((o) => [o.value, o.count, o.selected])).toEqual([
      ["opus", 12, false],
      ["haiku", 3, false],
      ["gone", undefined, true],
    ]);
    // Before its values arrive it offers only what is selected — never the shown page's values.
    expect(facetViews([model], rows, st(""))[0].options).toEqual([]);
  });
});

describe("thresholds and state", () => {
  it("shows chips only for a small list: its unfiltered total fits one page and at most SMALL_LIST rows", () => {
    expect(wantsFacets(SMALL_LIST, 50)).toBe(false);
    expect(wantsFacets(SMALL_LIST + 1, 50)).toBe(true);
    expect(wantsFacets(15, 10)).toBe(true);
    expect(wantsFacets(0, 50)).toBe(false);
    expect(wantsFacets(null, 50)).toBe(true);
  });
  it("asks for an open facet's values without its own filter, the window or the sort", () => {
    const p = { q: "x", model: ["opus"], mode: ["session"], offset: "50", limit: "20", sort: "slug", order: "desc" };
    expect(facetParams(p, "model")).toEqual({ q: "x", mode: ["session"] });
    expect(facetParams({ tag: ["a"], tag_mode: "all", scope: ["space"] }, "tag")).toEqual({ scope: ["space"] });
  });
  it("treats a search on page 2+ as typing: only the text and the dropped offset changed", () => {
    expect(onlyTextChanged({ q: "ab" }, { q: "a", offset: "50" })).toBe(true);
    expect(onlyTextChanged({ q: "ab" }, { q: "a" })).toBe(true);
    expect(onlyTextChanged({ q: "a", offset: "50" }, { q: "a" })).toBe(false);
    expect(onlyTextChanged({ q: "ab", scope: ["space"] }, { q: "a" })).toBe(false);
  });
  it("toggles a value and knows when a filter is active", () => {
    const s1 = toggled({}, "tag", "crm");
    expect(s1).toEqual({ tag: ["crm"] });
    expect(toggled(s1, "tag", "crm")).toEqual({ tag: [] });
    expect(isActive(st(" "))).toBe(false);
    expect(isActive(st("", { tag: [] }, "all"))).toBe(false);
    expect(isActive(st("", s1))).toBe(true);
  });
});

describe("URL query", () => {
  const keys = ["tag", "scope"];
  it("reads repeated keys, the text and the tag mode", () => {
    expect(fromQuery({ q: "crm", tag: ["a", "b"], scope: "space", tag_mode: "all", other: "x" }, keys)).toEqual(
      st("crm", { tag: ["a", "b"], scope: ["space"] }, "all"),
    );
    expect(fromQuery({ tag: [null, ""] }, keys)).toEqual(st(""));
    // A malformed mode, or one on a list without tags, is the default.
    expect(fromQuery({ tag_mode: "some" }, keys).tagMode).toBe("any");
    expect(fromQuery({ tag_mode: "all" }, ["scope"]).tagMode).toBe("any");
  });
  it("writes only its own keys, keeps the rest and goes back to the first page", () => {
    const q = toQuery({ other: "x", tag: "old", q: "old", offset: "50", limit: "100" }, keys, st("new", { tag: ["a", "b"], scope: ["space"] }));
    expect(q).toEqual({ other: "x", q: "new", tag: ["a", "b"], scope: "space", limit: "100" });
    expect(toQuery({ tag: "a", q: "z", tag_mode: "all" }, keys, st(""))).toEqual({});
    expect(toQuery({}, keys, st("", { tag: ["a", "b"] }, "all"))).toEqual({ tag: ["a", "b"], tag_mode: "all" });
  });
  it("namespaces keys with a prefix", () => {
    const q = toQuery({ tag: "page", space_offset: "50" }, keys, st("x", { tag: ["s"] }, "all"), "space_");
    expect(q).toEqual({ tag: "page", space_q: "x", space_tag: "s", space_tag_mode: "all" });
    expect(fromQuery(q, keys, "space_")).toEqual(st("x", { tag: ["s"] }, "all"));
    expect(withOffset(q, 100, "space_")).toMatchObject({ space_offset: "100", tag: "page" });
  });
  it("round-trips", () => {
    const s = st("a b", { tag: ["x", "y"] }, "all");
    expect(fromQuery(toQuery({}, keys, s), keys)).toEqual(s);
  });
  it("reads the page, a malformed value as the default", () => {
    expect(pageFromQuery({ offset: "100", limit: "20" })).toEqual({ offset: 100, limit: 20 });
    expect(pageFromQuery({ offset: "-1", limit: "9999" })).toEqual(page);
    expect(pageFromQuery({ space_offset: "50" }, "space_")).toEqual({ offset: 50, limit: 50 });
    expect(withOffset({ offset: "50", q: "x" }, 0)).toEqual({ q: "x" });
  });
});

describe("request parameters", () => {
  const keys = ["tag", "scope"];
  it("sends the filter under the server's names, defaults left out", () => {
    expect(toParams(keys, st(""), page)).toEqual({});
    expect(toParams(keys, st(" crm ", { tag: ["a", "b"], scope: ["space"] }, "all"), { offset: 50, limit: 20 })).toEqual({
      q: "crm",
      tag: ["a", "b"],
      scope: ["space"],
      tag_mode: "all",
      offset: "50",
      limit: "20",
    });
    // `all` without a tag selected narrows nothing.
    expect(toParams(keys, st("", {}, "all"), page)).toEqual({});
  });
  it("strips a prefix: the URL's space_ keys are the request's plain ones", () => {
    const query = { tag: "personal-only", space_q: "ci", space_tag: ["a", "b"], space_tag_mode: "all", space_offset: "50" };
    const params = toParams(keys, fromQuery(query, keys, "space_"), pageFromQuery(query, "space_"));
    expect(params).toEqual({ q: "ci", tag: ["a", "b"], tag_mode: "all", offset: "50" });
  });
});
