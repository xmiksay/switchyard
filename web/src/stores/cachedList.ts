// The list half every cached store shares (definitions, tags, tokens): a `cachedValue` over the
// whole list, registered by store id for `lib/freshness`'s invalidations.
import type { ReadOpts } from "@/api";
import { cachedValue } from "./cachedValue";
import { registerList } from "@/lib/freshness";

/** Call inside a `defineStore` setup; `id` is the store's id (one registry entry per store). */
export function cachedList<T>(id: string, load: (opts: ReadOpts) => Promise<T[]>) {
  const list = cachedValue<T[]>(load, []);
  registerList(id, list.invalidate);
  return {
    items: list.data,
    loaded: list.loaded,
    loading: list.loading,
    error: list.error,
    /** A view's mount (or its retry button): re-read, a spinner only while nothing is loaded.
     * Called from a component, it keeps the list fresh while that component is mounted. */
    fetchList: (): Promise<void> => list.fetch(),
    ensure: list.ensure,
    invalidate: list.invalidate,
    mutate: list.mutate,
    patch: list.patch,
  };
}
