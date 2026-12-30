// One list's filter and page (#53, #64): its state lives in the route query, so a filtered page is
// a shareable link and the back button undoes a filter. A facet click, "clear", the tag mode and a
// page button are a `router.push` (one history entry per decision); typing in the search box is a
// `router.replace` (no entry per key), and its request waits until the typing pauses. A filter
// change goes back to the first page.
//
// `useListFilter` reads the page from the server with the query's filter (`lib/listFilter::
// toParams`): on mount, on every change of its own query, on every write (`invalidateLists`) and
// when the tab comes back — the latest load wins, so an older read never overwrites the page of a
// newer query, and a refresh never overtakes a load the user started (`useLatestLoad`).
// `useLocalFilter` filters rows a view already holds (the expiring report, not paged).
import { computed, onMounted, onUnmounted, shallowRef, watch, type Ref } from "vue";
import { useRoute, useRouter } from "vue-router";
import type { ListParams, Page, ReadOpts } from "@/api";
import { useTagsStore } from "@/stores/tags";
import { addListRefresh } from "@/lib/freshness";
import { useLatestLoad } from "./useLatestLoad";
import {
  applyFilter,
  facetViews,
  fromQuery,
  isActive,
  pageFromQuery,
  toggled,
  toParams,
  toQuery,
  wantsFacets,
  withOffset,
  type FacetDef,
  type FacetView,
  type FilterState,
  type Query,
  type TagMode,
} from "@/lib/listFilter";
import { tagFacet } from "@/lib/facets";

/** How long typing pauses before the search is sent. */
export const TYPING_DEBOUNCE_MS = 300;

/** What `ListFilters` renders and drives — the same shape whatever the row type. */
export interface ListFilter {
  q: string;
  facets: FacetView[];
  tagMode: TagMode;
  /** Faceted panel (a long list or a facet with many values), else one row of chips. */
  faceted: boolean;
  active: boolean;
  /** Every matching row (the server's `total`). */
  total: number;
  /** Rows on this page. */
  shown: number;
  offset: number;
  /** Page size; `Infinity` for a list that is not paged. */
  limit: number;
  /** The first read has answered (before it, a spinner; after, the filter bar stays). */
  loaded: boolean;
  loading: boolean;
  error: string | null;
  retry(): void;
  setQ(q: string): void;
  toggle(key: string, value: string): void;
  setTagMode(mode: TagMode): void;
  clear(): void;
  /** Show the page starting at `offset`. */
  page(offset: number): void;
}

export interface ListFilterOptions<T> {
  facets: readonly FacetDef<T>[];
  /** Namespaces the query keys when one page holds two filtered lists (`space_q`, `space_tag`). */
  prefix?: string;
  /** More request parameters from the route (a sort, `useListSort`): a change reloads the page. */
  params?: () => ListParams;
}

/** The query half both variants share: the state, and the navigation that changes it. */
function useQueryState<T>(opts: ListFilterOptions<T>) {
  const route = useRoute();
  const router = useRouter();
  const prefix = opts.prefix ?? "";
  const keys = opts.facets.map((f) => f.key);
  const query = () => route.query as Query;
  const state = computed<FilterState>(() => fromQuery(query(), keys, prefix));
  const page = computed(() => pageFromQuery(query(), prefix));

  function go(next: FilterState, replace = false): void {
    const q = toQuery(query(), keys, next, prefix);
    void (replace ? router.replace({ query: q }) : router.push({ query: q }));
  }
  const actions = {
    setQ: (q: string) => go({ ...state.value, q }, true),
    toggle: (key: string, value: string) => go({ ...state.value, selected: toggled(state.value.selected, key, value) }),
    setTagMode: (tagMode: TagMode) => go({ ...state.value, tagMode }),
    clear: () => go({ q: "", selected: {}, tagMode: "any" }),
    page: (offset: number) => void router.push({ query: withOffset(query(), Math.max(0, offset), prefix) }),
  };
  return { route, keys, state, page, actions };
}

/** A server-paged list: `read` gets the request of the query's filter and page. */
export function useListFilter<T>(read: (params: ListParams, opts: ReadOpts) => Promise<Page<T>>, opts: ListFilterOptions<T>) {
  const { route, keys, state, page, actions } = useQueryState(opts);
  const params = computed(() => ({ ...toParams(keys, state.value, page.value), ...opts.params?.() }));

  const rows = shallowRef<T[]>([]);
  const total = shallowRef(0);
  const loaded = shallowRef(false);
  const latest = useLatestLoad(
    (o) => read(params.value, o),
    (p) => {
      rows.value = p.items;
      total.value = p.total;
      loaded.value = true;
    },
    { loading: true },
  );

  onMounted(() => void latest.load());
  // The `RouterView` is keyed by path: a query change on another path is a navigation away.
  const path = route.path;
  let typing: ReturnType<typeof setTimeout> | undefined;
  watch(
    () => JSON.stringify(params.value),
    (next, prev) => {
      if (route.path !== path) return;
      clearTimeout(typing);
      const { q: a, ...restNext } = JSON.parse(next) as ListParams;
      const { q: b, ...restPrev } = JSON.parse(prev) as ListParams;
      const onlyText = a !== b && JSON.stringify(restNext) === JSON.stringify(restPrev);
      if (onlyText) typing = setTimeout(() => void latest.load(), TYPING_DEBOUNCE_MS);
      else void latest.load();
    },
  );
  let remove: (() => void) | null = null;
  onMounted(() => (remove = addListRefresh((reason) => (reason === "write" ? latest.reload() : latest.load(true)))));
  onUnmounted(() => {
    clearTimeout(typing);
    remove?.();
  });

  const facets = computed(() => facetViews(opts.facets, rows.value, state.value).filter((f) => f.options.length > 0));
  const filter = computed<ListFilter>(() => ({
    q: state.value.q,
    facets: facets.value,
    tagMode: state.value.tagMode,
    faceted: wantsFacets(total.value, facets.value),
    active: isActive(state.value),
    total: total.value,
    shown: rows.value.length,
    offset: page.value.offset,
    limit: page.value.limit,
    loaded: loaded.value,
    loading: latest.loading.value,
    error: latest.error.value,
    retry: () => void latest.load(),
    ...actions,
  }));

  return { filter, rows, total, load: latest.load };
}

/** A list the view holds whole (the expiring report): filtered here, not paged. */
export function useLocalFilter<T>(rows: Ref<readonly T[]>, opts: ListFilterOptions<T> & { text: (row: T) => readonly string[] }) {
  const { state, actions } = useQueryState(opts);
  const shown = computed(() => applyFilter(rows.value, opts.text, opts.facets, state.value));
  const facets = computed(() => facetViews(opts.facets, rows.value, state.value).filter((f) => f.options.length > 0));
  const filter = computed<ListFilter>(() => ({
    q: state.value.q,
    facets: facets.value,
    tagMode: state.value.tagMode,
    faceted: wantsFacets(rows.value.length, facets.value),
    active: isActive(state.value),
    total: shown.value.length,
    shown: shown.value.length,
    offset: 0,
    limit: Infinity,
    loaded: true,
    loading: false,
    error: null,
    retry: () => undefined,
    ...actions,
  }));
  return { filter, rows: shown };
}

/** The tag facet over the tag store (unknown slugs hidden); reads the store while mounted. */
export function useTagFacet<T extends { tags?: readonly string[] }>(): FacetDef<T> {
  const tags = useTagsStore();
  onMounted(() => void tags.fetchList());
  return tagFacet<T>(
    () => tags.items.map((t) => t.slug),
    (s) => tags.bySlug.get(s),
  );
}
