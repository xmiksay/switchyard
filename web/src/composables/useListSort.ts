// A list's sort in the route query (#64, `lib/listSort`): pass `sorting.params` to
// `useListFilter`'s `params`, so a new sort reloads the page; `set` navigates (one history entry).
import { computed } from "vue";
import { useRoute, useRouter } from "vue-router";
import type { Query } from "@/lib/listFilter";
import { sortFromQuery, sortQuery, type SortOrder, type SortSpec } from "@/lib/listSort";

export function useListSort<S extends string>(spec: SortSpec<S>) {
  const route = useRoute();
  const router = useRouter();
  const sorting = computed(() => sortFromQuery(route.query, spec));
  function set(next: { sort?: S; order?: SortOrder }): void {
    const { sort, order } = sorting.value;
    void router.push({ query: sortQuery(route.query as Query, { sort, order, ...next }, spec) });
  }
  return { sorting, set };
}
