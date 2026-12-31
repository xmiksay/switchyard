// The facets of a list (#53, #80). A server list declares each one in its contract
// (`lib/listMeta`): `listFacet` offers an enum's values from there, and an open-valued one (model,
// time zone, client, author, …) the values the facet route counts across the whole list
// (`useListFilter`). `tagFacet` is the tag store's; `enumFacet` and `fieldFacet` serve the lists
// the server does not describe (the expiring report, filtered here).
import type { ScopeFields, Tag } from "@/api";
import type { FacetDef } from "./listFilter";
import { listEnum, listOpen, type FacetKey, type ListName } from "./listMeta";

/** Every tag the store holds; an unknown slug is hidden everywhere, filters included. */
export function tagFacet<T extends { tags?: readonly string[] }>(
  all: () => readonly string[],
  known: (slug: string) => Tag | undefined,
): FacetDef<T> {
  return {
    key: "tag",
    label: "tag",
    tags: true,
    options: all,
    values: (r) => (r.tags ?? []).filter((s) => known(s) !== undefined),
    valueLabel: (s) => known(s)?.name ?? s,
  };
}

/** Facet `key` of `list` as its contract declares it: an open one (`open_facets`) is `open` (its
 * values come from the facet route), any other offers its enum values (none for a picker). */
export function listFacet<L extends ListName>(list: L, key: FacetKey<L>, label: string = key, valueLabel?: (value: string) => string): FacetDef<unknown> {
  if (listOpen(list, key)) return { key, label, open: true, valueLabel };
  const values = listEnum(list, key) ?? [];
  return { key, label, options: () => values, valueLabel };
}

/** The expiring report's scope (a client-side list, not in the contract). */
export function scopeFacet<T extends { scope: ScopeFields["scope"] }>(): FacetDef<T> {
  return { key: "scope", label: "scope", options: () => ["space", "personal"], values: (r) => [r.scope] };
}

/** A facet over a fixed set of values. */
export function enumFacet<T>(
  key: string,
  label: string,
  options: readonly string[] | (() => readonly string[]),
  valueLabel?: (value: string) => string,
): FacetDef<T> {
  return { key, label, options: typeof options === "function" ? options : () => options, valueLabel };
}

/** A client-side facet over one field's value (`null`/`undefined`/`""` → `none`), offered from the rows. */
export function fieldFacet<T>(key: string, label: string, value: (row: T) => string | null | undefined): FacetDef<T> {
  return { key, label, values: (r) => [value(r) || "none"] };
}
