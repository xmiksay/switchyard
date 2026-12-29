// One list's filter (#53): its state lives in the route query, so a filtered list is a shareable
// link and the back button undoes a filter. A facet click or "clear" is a `router.push` (one
// history entry per decision); typing in the search box is a `router.replace` (no entry per key).
// The tag store is read on mount, since every list's tag facet and chips need it.
import { computed, onMounted, type Ref } from "vue";
import { useRoute, useRouter } from "vue-router";
import { useTagsStore } from "@/stores/tags";
import {
  applyFilter,
  facetViews,
  fromQuery,
  isActive,
  toggled,
  toQuery,
  wantsFacets,
  type FacetDef,
  type FacetView,
  type FilterState,
  type Query,
} from "@/lib/listFilter";
import { tagFacet } from "@/lib/facets";

/** What `ListFilters` renders and drives — the same shape whatever the row type. */
export interface ListFilter {
  q: string;
  facets: FacetView[];
  /** Faceted panel with counts (a long list or a facet with many values), else one row of chips. */
  faceted: boolean;
  active: boolean;
  total: number;
  shown: number;
  setQ(q: string): void;
  toggle(key: string, value: string): void;
  clear(): void;
}

export interface ListFilterOptions<T> {
  /** The strings the search box matches (slug, description, …). */
  text: (row: T) => readonly string[];
  facets: readonly FacetDef<T>[];
  /** Namespaces the query keys when one page holds two filtered lists (`space_q`, `space_tag`). */
  prefix?: string;
}

export function useListFilter<T>(rows: Ref<readonly T[]>, opts: ListFilterOptions<T>) {
  const route = useRoute();
  const router = useRouter();
  const tags = useTagsStore();
  onMounted(() => void tags.fetchList());

  const prefix = opts.prefix ?? "";
  const keys = opts.facets.map((f) => f.key);
  const state = computed<FilterState>(() => fromQuery(route.query as Query, keys, prefix));
  const rowsFiltered = computed(() => applyFilter(rows.value, opts.text, opts.facets, state.value));
  const facets = computed(() => facetViews(rows.value, opts.text, opts.facets, state.value).filter((f) => f.options.length > 0));

  function go(next: FilterState, replace: boolean): void {
    const query = toQuery(route.query as Query, keys, next, prefix);
    void (replace ? router.replace({ query }) : router.push({ query }));
  }

  const filter = computed<ListFilter>(() => ({
    q: state.value.q,
    facets: facets.value,
    faceted: wantsFacets(rows.value.length, facets.value),
    active: isActive(state.value),
    total: rows.value.length,
    shown: rowsFiltered.value.length,
    setQ: (q) => go({ ...state.value, q }, true),
    toggle: (key, value) => go({ ...state.value, selected: toggled(state.value.selected, key, value) }, false),
    clear: () => go({ q: "", selected: {} }, false),
  }));

  return { filter, rows: rowsFiltered };
}

/** The tag facet over the tag store (unknown slugs hidden). */
export function useTagFacet<T extends { tags?: readonly string[] }>(): FacetDef<T> {
  const tags = useTagsStore();
  return tagFacet<T>((s) => tags.bySlug.get(s));
}
