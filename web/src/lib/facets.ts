// The facets most lists share (#53): tag, scope and version state. A list adds its own beside
// them (service, access, enabled, …) as plain `FacetDef`s.
import type { ScopeFields, Tag } from "@/api";
import type { FacetDef } from "./listFilter";

/** Tag slugs the store holds; an unknown slug is hidden everywhere, filters included. */
export function tagFacet<T extends { tags?: readonly string[] }>(known: (slug: string) => Tag | undefined): FacetDef<T> {
  return {
    key: "tag",
    label: "tag",
    tags: true,
    values: (r) => (r.tags ?? []).filter((s) => known(s) !== undefined),
    valueLabel: (s) => known(s)?.name ?? s,
  };
}

export function scopeFacet<T extends { scope: ScopeFields["scope"] }>(): FacetDef<T> {
  return { key: "scope", label: "scope", values: (r) => [r.scope] };
}

/** Space objects only: `pending` (a draft awaits approval) or `approved`. */
export function versionFacet<T extends ScopeFields>(): FacetDef<T> {
  return {
    key: "version",
    label: "version",
    values: (r) => (r.pending ? ["pending"] : r.scope === "space" ? ["approved"] : []),
  };
}

/** A facet over one field's value (`null`/`undefined`/`""` → `none`). */
export function fieldFacet<T>(key: string, label: string, value: (row: T) => string | null | undefined): FacetDef<T> {
  return { key, label, values: (r) => [value(r) || "none"] };
}
