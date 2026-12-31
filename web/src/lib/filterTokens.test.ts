import { describe, expect, it } from "vitest";
import { barFacets, isSlug, parseText, stateFromTokens, suggest, tokenLabel, tokensFromState, withKey, withToken, type BarFacet } from "./filterTokens";
import { fromQuery, toQuery, type FacetView, type Query } from "./listFilter";

const view = (key: string, values: string[], extra: Partial<FacetView> = {}): FacetView => ({
  key,
  label: key,
  tags: false,
  open: false,
  truncated: false,
  options: values.map((value) => ({ value, label: value, selected: false })),
  ...extra,
});
const tag = view("tag", ["crm", "mail"], { tags: true, options: [{ value: "crm", label: "CRM", selected: false }, { value: "mail", label: "Mail", selected: false }] });
const scope = view("scope", ["space", "personal"]);
const model = view("model", ["opus", "sonnet"], { open: true, options: [{ value: "opus", label: "opus", selected: false, count: 7 }, { value: "sonnet", label: "sonnet", selected: false, count: 2 }] });
const keys = ["tag", "scope", "model"];

describe("tokens ↔ query", () => {
  it("round-trips the URL query through tokens, tag mode and prefix included", () => {
    const queries: Query[] = [
      {},
      { q: "crm list", tag: ["crm", "mail"], tag_mode: "all", scope: "space" },
      { model: ["opus", "my model"], other: "kept" },
    ];
    for (const query of queries) {
      const state = fromQuery(query, keys);
      const tokens = tokensFromState(state, keys);
      expect(toQuery(query, keys, stateFromTokens(state.q, tokens))).toEqual(query);
    }
    const prefixed = { space_tag: "crm", space_scope: ["space", "personal"], tag: "other" };
    const state = fromQuery(prefixed, keys, "space_");
    expect(toQuery(prefixed, keys, stateFromTokens("", tokensFromState(state, keys)), "space_")).toEqual(prefixed);
  });

  it("orders tokens by facet, then tag_mode, and folds repeats", () => {
    const tokens = tokensFromState(fromQuery({ scope: "space", tag: ["a", "b"], tag_mode: "all" }, keys), keys);
    expect(tokens).toEqual([
      { key: "tag", value: "a" },
      { key: "tag", value: "b" },
      { key: "scope", value: "space" },
      { key: "tag_mode", value: "all" },
    ]);
    expect(stateFromTokens("x", [...tokens, { key: "tag", value: "a" }, { key: "tag_mode", value: "any" }])).toEqual({
      q: "x",
      selected: { tag: ["a", "b"], scope: ["space"] },
      tagMode: "any",
    });
  });
});

describe("parseText", () => {
  it("reads free text, completing its last word to a key", () => {
    expect(parseText("crm sc", keys)).toEqual({ q: "crm sc", key: null, value: "", word: "sc" });
    expect(parseText("crm ", keys).word).toBe("");
  });
  it("reads a known key's token in progress, its value spaces and all", () => {
    expect(parseText("crm scope:spa", keys)).toEqual({ q: "crm ", key: "scope", value: "spa", word: "" });
    expect(parseText("model:my model", keys)).toMatchObject({ q: "", key: "model", value: "my model" });
    // An unknown key is free text.
    expect(parseText("a:b", keys)).toMatchObject({ q: "a:b", key: null });
  });
  it("completes a word to its key", () => {
    expect(withKey("crm sc", "scope")).toBe("crm scope:");
    expect(withKey("", "tag")).toBe("tag:");
  });
});

describe("suggest", () => {
  const facets = barFacets([tag, scope, model], [{ key: "tag", value: "crm" }]);

  it("offers tag_mode once a tag is picked", () => {
    expect(barFacets([tag, scope], []).map((f) => f.key)).toEqual(["tag", "scope"]);
    expect(facets.map((f) => f.key)).toEqual(["tag", "scope", "model", "tag_mode"]);
  });
  it("offers the keys the last word starts", () => {
    expect(suggest(parseText("", keys), facets, []).map((s) => s.kind === "key" && s.key)).toEqual(["tag", "scope", "model", "tag_mode"]);
    expect(suggest(parseText("crm t", keys), facets, [])).toEqual([
      { kind: "key", key: "tag", label: "tag" },
      { kind: "key", key: "tag_mode", label: "tag mode" },
    ]);
  });
  it("offers a key's values matching the typed text by value or label, not those already picked", () => {
    const tokens = [{ key: "tag", value: "crm" }];
    expect(suggest(parseText("tag:", keys), facets, tokens).map((s) => s.kind === "value" && s.value)).toEqual(["mail"]);
    expect(suggest(parseText("tag:MA", keys), facets, [])).toEqual([{ kind: "value", key: "tag", value: "mail", label: "Mail", count: undefined }]);
  });
  it("offers an open facet's typed value last unless it is offered, an enum's never", () => {
    // Last, so a value list's first option (the one Enter takes) is a real matching value.
    expect(suggest(parseText("model:op", keys), facets, [])).toEqual([
      { kind: "value", key: "model", value: "opus", label: "opus", count: 7 },
      { kind: "value", key: "model", value: "op", label: "op", free: true },
    ]);
    expect(suggest(parseText("model:opus", keys), facets, []).filter((s) => s.kind === "value" && s.free)).toEqual([]);
    expect(suggest(parseText("scope:nope", keys), facets, [])).toEqual([]);
  });
  it("offers a slug facet's typed value only when it is a slug", () => {
    const endpoint = view("endpoint", [], { open: true, slug: true });
    const free = (text: string) => suggest(parseText(text, ["endpoint"]), [endpoint], []).map((s) => s.kind === "value" && s.value);
    expect(free("endpoint:my-endpoint_2")).toEqual(["my-endpoint_2"]);
    expect(free("endpoint:My Endpoint")).toEqual([]);
    expect(free(`endpoint:${"a".repeat(65)}`)).toEqual([]);
    expect(isSlug("a".repeat(64))).toBe(true);
  });
  it("offers every value while an edited token's value is untouched, its own included", () => {
    const tokens = [{ key: "scope", value: "space" }];
    const values = (pristine: boolean, text: string) =>
      suggest(parseText(text, keys), facets, tokens, { index: 0, pristine }).map((s) => s.kind === "value" && s.value);
    expect(values(true, "scope:space")).toEqual(["space", "personal"]);
    expect(values(false, "scope:pers")).toEqual(["personal"]);
  });
});

describe("withToken", () => {
  const facets: BarFacet[] = barFacets([tag, scope], [{ key: "tag", value: "crm" }]);
  const tokens = [
    { key: "tag", value: "crm" },
    { key: "scope", value: "space" },
  ];
  it("appends a token, replaces an edited one in place, and drops a repeat", () => {
    expect(withToken(tokens, { key: "tag", value: "mail" }, facets, null)).toEqual([...tokens, { key: "tag", value: "mail" }]);
    expect(withToken(tokens, { key: "tag", value: "mail" }, facets, 0)).toEqual([{ key: "tag", value: "mail" }, tokens[1]]);
    expect(withToken(tokens, { key: "scope", value: "space" }, facets, 0)).toEqual([{ key: "scope", value: "space" }]);
  });
  it("keeps one tag_mode token", () => {
    const on = withToken(tokens, { key: "tag_mode", value: "all" }, facets, null);
    expect(withToken(on, { key: "tag_mode", value: "any" }, facets, null)).toEqual([...tokens, { key: "tag_mode", value: "any" }]);
  });
  it("labels a token by its facet and value", () => {
    expect(tokenLabel({ key: "tag", value: "crm" }, facets)).toEqual({ key: "tag", value: "CRM" });
    expect(tokenLabel({ key: "tag", value: "gone" }, facets)).toEqual({ key: "tag", value: "gone" });
  });
});
