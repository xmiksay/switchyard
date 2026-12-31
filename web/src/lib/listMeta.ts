// The server's list contracts as data (#80, `docs/lists.md`, "The contract as data"):
// `api/listMeta.json` is rendered from the server's `ListSpec`s by a Rust test and compared with
// it byte for byte — never edit it by hand (`LIST_META=overwrite make test-unit`). Facet enums,
// sort keys and the default sort come from here, so the SPA repeats none of them.
import meta from "@/api/listMeta.json";
import type { SortOrder, SortSpec } from "./listSort";

type Lists = typeof meta.lists;
/** A list by its `/api` path (`agents`, `errors/state`, …). */
export type ListName = keyof Lists;
/** A facet key the list's contract declares. */
export type FacetKey<L extends ListName> = keyof Lists[L]["facets"] & string;

interface ListContract {
  tags: boolean;
  text: boolean;
  /** Each key's enum values; `null` for a free value (an open facet, or a picker). */
  facets: Record<string, readonly string[] | null>;
  open_facets: readonly string[];
  sorts: readonly string[];
  default_sort: string;
  default_order: SortOrder;
}

const LISTS = meta.lists as Record<ListName, ListContract>;

/** A facet's enum values, or `null` when it is open-valued. */
export function listEnum<L extends ListName>(list: L, key: FacetKey<L>): readonly string[] | null {
  return LISTS[list].facets[key] ?? null;
}

/** Whether the facet is open-valued (`open_facets`: its values come from the facet route). A
 * `null` enum alone does not say so — a picker (script state's `partition`) is `null` too. */
export function listOpen<L extends ListName>(list: L, key: FacetKey<L>): boolean {
  return LISTS[list].open_facets.includes(key);
}

/** A list's sort fields and default, for `useListSort`. */
export function listSort(list: ListName): SortSpec<string> {
  const c = LISTS[list];
  return { sorts: c.sorts, sort: c.default_sort, order: c.default_order };
}
