// The revalidation every cached store shares (#47): stale-while-revalidate over one value — a
// whole list (`cachedList`) or one endpoint's plan (`stores/endpoints`). The value is read in full
// on every `fetch` (a view's mount, which the keyed `RouterView` makes every navigation), on a
// write's invalidation and when the tab comes back. `loading` is set only by an explicit fetch
// while nothing is loaded, so a background refresh never flashes a spinner, never replaces a
// shown error with one, and a transient failure keeps the good value it had.
import { ref, shallowRef } from "vue";
import { errorMessage } from "@/api";
import { MIN_RETURN_AGE_MS, type RefreshReason } from "@/lib/freshness";

/** `mount`: a view needs it (spinner while nothing is loaded). `force`: also show this read's
 * failure over a value already held. `background`: no visible state until the answer. */
export type FetchMode = "mount" | "force" | "background";

/** How a failed read is taken: `transient` (offline, 5xx) keeps a loaded value; `definitive` (the
 * server refuses it now, a 422) drops it and shows the error; `gone` (a 404) also stops the
 * background refreshes until the next explicit fetch. */
export type FailureKind = "transient" | "definitive" | "gone";

export function cachedValue<T>(load: () => Promise<T>, empty: T, classify: (e: unknown) => FailureKind = () => "transient") {
  // `shallowRef`, not `ref`: with a generic `T`, `ref<T>` collides with Vue's `UnwrapRefSimple<T>`
  // machinery; every update replaces the value wholesale anyway.
  const data = shallowRef<T>(empty);
  const loaded = ref(false);
  const loading = ref(false);
  const error = ref<string | null>(null);

  let inFlight: Promise<void> | null = null;
  let again = false;
  let loud = false;
  /** Someone fetched it (and it is not gone): background refreshes keep it fresh. */
  let asked = false;
  let settledAt = -Infinity;
  // Bumped by every local write: a read that started before one is stale and is read again
  // rather than applied over it.
  let epoch = 0;

  function drop(message: string): void {
    data.value = empty;
    loaded.value = false;
    error.value = message;
  }

  async function readOnce(): Promise<void> {
    const started = epoch;
    try {
      const fresh = await load();
      if (!asked) return; // retired meanwhile
      if (started !== epoch) {
        again = true;
        return;
      }
      data.value = fresh;
      loaded.value = true;
      error.value = null;
    } catch (e) {
      if (!asked) return;
      if (started !== epoch) {
        again = true;
        return;
      }
      const kind = classify(e);
      if (kind === "transient") {
        if (!loaded.value || loud) error.value = errorMessage(e);
        return;
      }
      drop(errorMessage(e));
      if (kind === "gone") asked = false;
    }
  }

  /** Concurrent calls share the one request in flight (a `force` makes its failure visible). */
  function fetch(mode: FetchMode = "mount"): Promise<void> {
    if (mode !== "background") {
      asked = true;
      if (mode === "force") loud = true;
      if (!loaded.value) loading.value = true;
      if (!loaded.value || mode === "force") error.value = null;
    }
    if (inFlight) return inFlight;
    inFlight = (async () => {
      try {
        do {
          again = false;
          await readOnce();
        } while (again);
      } finally {
        loading.value = false;
        loud = false;
        inFlight = null;
        settledAt = Date.now();
      }
    })();
    return inFlight;
  }

  /** Something may have changed on the server. A write's invalidation re-reads (once more after a
   * read in flight, which may predate it); a `return` one is satisfied by a read in flight or
   * settled within `MIN_RETURN_AGE_MS`. A value never asked for (or gone) stays unasked. */
  function invalidate(reason: RefreshReason = "write"): void {
    if (inFlight) {
      if (reason === "write") again = true;
      return;
    }
    if (!asked) return;
    if (reason === "return" && Date.now() - settledAt < MIN_RETURN_AGE_MS) return;
    void fetch("background");
  }

  /** A local write's result, applied at once (the refresh it triggers confirms it); a read in
   * flight is read again rather than applied over it. */
  function mutate(next: (current: T) => T): void {
    epoch += 1;
    data.value = next(data.value);
  }

  /** A fresher copy of part of the value read from the server (a detail GET): applied without
   * superseding a read in flight, which is no older than it. */
  function patch(next: (current: T) => T): void {
    data.value = next(data.value);
  }

  /** It no longer exists (its endpoint was deleted): drop it and stop refreshing it. */
  function retire(message: string): void {
    asked = false;
    drop(message);
  }

  return { data, loaded, loading, error, fetch, invalidate, mutate, patch, retire };
}
