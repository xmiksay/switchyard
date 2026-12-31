// The filter bar's pure half (#80): a list's filter as tokens (`key: value`) plus free text, the
// text typed in the bar parsed into free text and a token in progress, and what the bar offers for
// it. Tokens are the URL's facet keys and values (`lib/listFilter`), one token per selected value,
// plus `tag_mode: all` while the tags are all required — so tokens ↔ `FilterState` ↔ query
// round-trip, and the bar adds no parameter of its own.
import type { FacetView, FilterState } from "./listFilter";

export interface FilterToken {
  key: string;
  value: string;
}

/** The pseudo-facet over `tag_mode`: offered once a tag is picked, one value at a time. */
export const TAG_MODE = "tag_mode";

/** A facet as the bar offers it: the list's facets, plus `tag_mode` while it applies. */
export interface BarFacet extends FacetView {
  /** One value at a time: picking another replaces it. */
  single?: boolean;
}

/** The tokens of a filter: each facet's selected values in the facets' order, then `tag_mode`. */
export function tokensFromState(state: FilterState, keys: readonly string[]): FilterToken[] {
  const tokens = keys.flatMap((key) => (state.selected[key] ?? []).map((value) => ({ key, value })));
  if (keys.includes("tag") && state.tagMode === "all") tokens.push({ key: TAG_MODE, value: "all" });
  return tokens;
}

/** The filter of free text and tokens: values grouped per key (a repeat once), the last
 * `tag_mode` token deciding the mode. */
export function stateFromTokens(q: string, tokens: readonly FilterToken[]): FilterState {
  const selected: Record<string, string[]> = {};
  let tagMode: FilterState["tagMode"] = "any";
  for (const { key, value } of tokens) {
    if (key === TAG_MODE) tagMode = value === "all" ? "all" : "any";
    else if (!(selected[key] ?? []).includes(value)) selected[key] = [...(selected[key] ?? []), value];
  }
  return { q, selected, tagMode };
}

/** The bar's facets: those offering a value or taking any, plus `tag_mode` once a tag is picked
 * (or the mode is on, so it can be undone). */
export function barFacets(views: readonly FacetView[], tokens: readonly FilterToken[]): BarFacet[] {
  const out: BarFacet[] = views.filter((v) => v.open || v.options.length > 0);
  if (views.some((v) => v.tags) && tokens.some((t) => t.key === "tag" || t.key === TAG_MODE)) {
    out.push({
      key: TAG_MODE,
      label: "tag mode",
      tags: false,
      open: false,
      truncated: false,
      single: true,
      options: [
        { value: "any", label: "any tag", selected: false },
        { value: "all", label: "every tag", selected: false },
      ],
    });
  }
  return out;
}

/** The bar's text: free text, then maybe a token in progress (`key:value`, from the last known
 * `key:` that starts a word — its value may hold spaces, `unknown client`). */
export interface Draft {
  /** The free text before the token in progress (all of it when there is none). */
  q: string;
  /** The token in progress's key, or `null` while typing free text. */
  key: string | null;
  /** The token in progress's value as typed. */
  value: string;
  /** Free text only: its last word, which the bar completes to a facet key. */
  word: string;
}

export function parseText(text: string, keys: readonly string[]): Draft {
  const re = /(^|\s)([a-z_]+):/gi;
  let found: { at: number; key: string; end: number } | null = null;
  for (let m = re.exec(text); m; m = re.exec(text)) {
    const key = m[2]!.toLowerCase();
    if (keys.includes(key)) found = { at: m.index + m[1]!.length, key, end: m.index + m[0].length };
  }
  if (found) return { q: text.slice(0, found.at), key: found.key, value: text.slice(found.end), word: "" };
  return { q: text, key: null, value: "", word: /(\S*)$/.exec(text)?.[1] ?? "" };
}

/** `text` with its last word (a key being typed) replaced by `key:`. */
export function withKey(text: string, key: string): string {
  return `${text.replace(/\S*$/, "")}${key}:`;
}

export type Suggestion =
  | { kind: "key"; key: string; label: string }
  | { kind: "value"; key: string; value: string; label: string; count?: number; free?: boolean };

/** While editing a token: which one, and whether its value is still the one it had (the bar then
 * offers every value, the current one first-class, rather than only those matching it). */
export interface Editing {
  index: number;
  pristine: boolean;
}

/** What the bar offers for the draft: the facet keys its last word starts (free text), else the
 * key's values containing what was typed (case-insensitive, value or label) and not already a
 * token — an open facet also the typed value itself, last (Enter takes the first matching value),
 * when no offered value is exactly it and, for a `slug` facet, it is a slug. */
export function suggest(draft: Draft, facets: readonly BarFacet[], tokens: readonly FilterToken[], editing: Editing | null = null): Suggestion[] {
  if (draft.key === null) {
    const word = draft.word.toLowerCase();
    return facets.filter((f) => f.key.startsWith(word)).map((f) => ({ kind: "key", key: f.key, label: f.label }));
  }
  const facet = facets.find((f) => f.key === draft.key);
  if (!facet) return [];
  const typed = draft.value.trim();
  const needle = editing?.pristine ? "" : typed.toLowerCase();
  const own = editing ? tokens[editing.index] : undefined;
  const taken = new Set(tokens.filter((t) => t.key === facet.key && t !== own).map((t) => t.value));
  const values: Suggestion[] = facet.options
    .filter((o) => !taken.has(o.value) && (o.value.toLowerCase().includes(needle) || o.label.toLowerCase().includes(needle)))
    .map((o) => ({ kind: "value", key: facet.key, value: o.value, label: o.label, count: o.count }));
  const exact = facet.options.some((o) => o.value === typed);
  if (facet.open && typed && !exact && !taken.has(typed) && !editing?.pristine && (!facet.slug || isSlug(typed))) {
    values.push({ kind: "value", key: facet.key, value: typed, label: typed, free: true });
  }
  return values;
}

/** The server's slug shape (`model::Slug`): `[a-z0-9_-]{1,64}`. */
export function isSlug(value: string): boolean {
  return /^[a-z0-9_-]{1,64}$/.test(value);
}

/** The tokens after picking `pick`: the edited token replaced in place, else `pick` appended; an
 * equal token elsewhere goes, and so does a `single` facet's other one. */
export function withToken(tokens: readonly FilterToken[], pick: FilterToken, facets: readonly BarFacet[], editing: number | null): FilterToken[] {
  const single = facets.find((f) => f.key === pick.key)?.single ?? false;
  const clashes = (t: FilterToken) => t.key === pick.key && (single || t.value === pick.value);
  const out: FilterToken[] = [];
  tokens.forEach((t, i) => {
    if (i === editing) out.push(pick);
    else if (!clashes(t)) out.push(t);
  });
  if (editing === null) out.push(pick);
  return out;
}

/** How a token reads: its facet's label and its value's. */
export function tokenLabel(token: FilterToken, facets: readonly BarFacet[]): { key: string; value: string } {
  const facet = facets.find((f) => f.key === token.key);
  return { key: facet?.label ?? token.key, value: facet?.options.find((o) => o.value === token.value)?.label ?? token.value };
}
