// One list's filter and page (#53, #64): its state lives in the route query, so a filtered page is
// a shareable link and the back button undoes a filter. A facet click, "clear", the tag mode and a
// page button are a `router.push` (one history entry per decision); typing in the search box is a
// `router.replace` (no entry per key), and its request waits until the typing pauses. A filter
// change goes back to the first page.
//
// `useListFilter` reads the page from the server with the query's filter (`lib/listFilter::
// toParams`): on mount, on every change of its own query, on every write (`invalidateLists`) and
// when the tab comes back unless read less than `MIN_RETURN_AGE_MS` ago (#47's rule, #80) — the
// latest load wins, so an older read never overwrites the page of a newer query, and a refresh
// never overtakes a load the user started (`useLatestLoad`). The same load reads, beside the page,
// each open facet's values whose request moved (`facetParams`: not on paging or sorting; every
// one on a refresh) and, while a filter is on, the unfiltered total (`limit=0`) that picks chips or
// the panel (`wantsFacets`) — when not known yet and on every refresh. Neither failing fails the
// page; a facet whose moved request failed shows no stale values.
// `useLocalFilter` filters rows a view already holds (the expiring report, not paged).
import { computed, onMounted, onUnmounted, shallowRef, watch, type Ref } from "vue";
import { useRoute, useRouter } from "vue-router";
import type { FacetCount, FacetRead, FacetValues, ListParams, Page, ReadOpts } from "@/api";
import { useTagsStore } from "@/stores/tags";
import { addListRefresh } from "@/lib/freshness";
import { useLatestLoad } from "./useLatestLoad";
import {
  applyFilter,
  facetParams,
  facetViews,
  fromQuery,
  isActive,
  onlyTextChanged,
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
  /** Faceted panel, else (a small list, `wantsFacets`) one row of chips. */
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
  /** Reads an open facet's values (the list API's `facet`); without it an open facet offers
   * only its selected values. */
  facetRead?: FacetRead;
}

/** One load's answer: the page, and what was read beside it. */
interface Loaded<T> {
  page: Page<T>;
  active: boolean;
  /** The unfiltered total, when read (`null`: not read, or failed). */
  base: number | null;
  /** Each open facet read: its key, its request and its values (`null`: failed). */
  facets: Array<{ key: string; request: string; values: FacetValues | null }>;
}

const orNull = <V>(p: Promise<V>): Promise<V | null> => p.catch(() => null);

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

  const facetRead = opts.facetRead;
  const openKeys = facetRead ? opts.facets.filter((f) => f.open).map((f) => f.key) : [];

  const rows = shallowRef<T[]>([]);
  const total = shallowRef(0);
  const unfiltered = shallowRef<number | null>(null);
  const openValues = shallowRef<Record<string, readonly FacetCount[]>>({});
  const loaded = shallowRef(false);
  /** The request each open facet's shown values answer. */
  const valuesFor = new Map<string, string>();

  async function readLoad(o: ReadOpts): Promise<Loaded<T>> {
    const p = params.value;
    const active = isActive(state.value);
    const due = openKeys
      .map((key) => ({ key, request: JSON.stringify(facetParams(p, key)) }))
      .filter((f) => o.background || valuesFor.get(f.key) !== f.request);
    // It only picks the layout and any unfiltered load renews it: read while unknown, and again
    // on a write's or the tab's (background) reload — the list may have grown meanwhile — but not
    // per keystroke or page.
    const wantBase = active && (unfiltered.value === null || o.background === true);
    const [page, base, ...values] = await Promise.all([
      read(p, o),
      wantBase ? orNull(read({ limit: "0" }, o)) : null,
      ...due.map((f) => orNull(facetRead!(f.key, facetParams(p, f.key), o))),
    ]);
    return { page, active, base: base?.total ?? null, facets: due.map((f, i) => ({ ...f, values: values[i] ?? null })) };
  }

  const latest = useLatestLoad(
    readLoad,
    (l) => {
      rows.value = l.page.items;
      total.value = l.page.total;
      loaded.value = true;
      if (!l.active) unfiltered.value = l.page.total;
      else if (l.base !== null) unfiltered.value = l.base;
      // A failed read of a moved request drops the facet's values (they counted other filters; it
      // then offers only the selected ones and is asked again next load); a failed refresh of the
      // same request keeps them.
      const moved = l.facets.filter((f) => f.values || valuesFor.get(f.key) !== f.request);
      if (moved.length === 0) return;
      const next = { ...openValues.value };
      for (const f of moved) {
        if (f.values) {
          next[f.key] = f.values.values;
          valuesFor.set(f.key, f.request);
        } else {
          next[f.key] = [];
          valuesFor.delete(f.key);
        }
      }
      openValues.value = next;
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
      if (onlyTextChanged(JSON.parse(next) as ListParams, JSON.parse(prev) as ListParams)) {
        typing = setTimeout(() => void latest.load(), TYPING_DEBOUNCE_MS);
      } else void latest.load();
    },
  );
  let remove: (() => void) | null = null;
  onMounted(
    () =>
      (remove = addListRefresh((reason) => {
        if (reason === "write") latest.reload();
        else latest.returned();
      })),
  );
  onUnmounted(() => {
    clearTimeout(typing);
    remove?.();
  });

  const facets = computed(() => facetViews(opts.facets, rows.value, state.value, openValues.value).filter((f) => f.options.length > 0));
  const filter = computed<ListFilter>(() => ({
    q: state.value.q,
    facets: facets.value,
    tagMode: state.value.tagMode,
    faceted: wantsFacets(unfiltered.value, page.value.limit),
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
    faceted: wantsFacets(rows.value.length, Infinity),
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
