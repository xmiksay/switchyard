// The list half every cached store shares (definitions, tags, tokens): stale-while-revalidate.
// A list is fetched in full on every `fetchList` (a view's mount, which the keyed `RouterView`
// makes every navigation), on `invalidateLists` and when the tab comes back — but `loading` is set
// only while nothing is loaded yet, so a refresh never flashes a spinner or empties the list, and
// a failed refresh keeps the good list it had.
import { ref, shallowRef } from "vue";
import { errorMessage } from "@/api";
import { registerList } from "@/lib/freshness";

/** Call inside a `defineStore` setup; `id` is the store's id (one registry entry per store). */
export function cachedList<T>(id: string, load: () => Promise<T[]>) {
  // `shallowRef`, not `ref`: with a generic element type, `ref<T[]>` collides with Vue's
  // `UnwrapRefSimple<T>` machinery; every update replaces the array wholesale anyway.
  const items = shallowRef<T[]>([]);
  const loaded = ref(false);
  const loading = ref(false);
  const error = ref<string | null>(null);

  let inFlight: Promise<void> | null = null;
  let again = false;
  // Bumped by every local write: a read that started before one is stale and is read again
  // rather than applied over it.
  let epoch = 0;

  async function readOnce(): Promise<void> {
    const started = epoch;
    try {
      const fresh = await load();
      if (started !== epoch) {
        again = true;
        return;
      }
      items.value = fresh;
      loaded.value = true;
      error.value = null;
    } catch (e) {
      if (!loaded.value) error.value = errorMessage(e);
    }
  }

  /** Concurrent calls share the one request in flight. */
  function fetchList(): Promise<void> {
    if (inFlight) return inFlight;
    if (!loaded.value) {
      loading.value = true;
      error.value = null;
    }
    inFlight = (async () => {
      try {
        do {
          again = false;
          await readOnce();
        } while (again);
      } finally {
        loading.value = false;
        inFlight = null;
      }
    })();
    return inFlight;
  }

  /** Something changed on the server: a read in flight may predate it, so it is read once more;
   * a list never asked for stays unasked. */
  function invalidate(): void {
    if (inFlight) again = true;
    else if (loaded.value || error.value) void fetchList();
  }

  /** A local write's result, applied at once (the refresh it triggers confirms it). */
  function mutate(next: (current: T[]) => T[]): void {
    epoch += 1;
    items.value = next(items.value);
  }

  registerList(id, invalidate);

  return { items, loaded, loading, error, fetchList, invalidate, mutate };
}
