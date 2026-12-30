// The facets most lists share (#53): tag, scope and version state. A list adds its own beside
// them: `enumFacet` for a fixed set of values (access, kind, state, a cached list's slugs),
// `fieldFacet` for an open one offered from the shown rows (model, time zone, client, …).
import type { ScopeFields, Tag } from "@/api";
import type { FacetDef } from "./listFilter";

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

export function scopeFacet<T extends { scope: ScopeFields["scope"] }>(): FacetDef<T> {
  return { key: "scope", label: "scope", options: () => ["space", "personal"], values: (r) => [r.scope] };
}

/** Space objects only: `pending` (a draft awaits approval) or `approved`. */
export function versionFacet<T extends ScopeFields>(): FacetDef<T> {
  return { key: "version", label: "version", options: () => ["pending", "approved"] };
}

/** A facet over a fixed set of values (or a cached list's, read when the filter renders). */
export function enumFacet<T>(
  key: string,
  label: string,
  options: readonly string[] | (() => readonly string[]),
  valueLabel?: (value: string) => string,
): FacetDef<T> {
  return { key, label, options: typeof options === "function" ? options : () => options, valueLabel };
}

/** A facet over one field's value (`null`/`undefined`/`""` → `none`), offered from the rows. */
export function fieldFacet<T>(key: string, label: string, value: (row: T) => string | null | undefined): FacetDef<T> {
  return { key, label, values: (r) => [value(r) || "none"] };
}

/** A script's, command's or api_call's declared access (#52). */
export const ACCESS = ["read", "write"] as const;
