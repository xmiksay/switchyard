// The revalidation every cached store shares (#47): stale-while-revalidate over one value — a
// whole list (`cachedList`) or one endpoint's plan (`stores/endpoints`). The value is read in full
// on every `fetch` (a view's mount, which the keyed `RouterView` makes every navigation), on a
// write's invalidation and when the tab comes back. `loading` is set only by an explicit fetch
// while nothing is loaded, so a background refresh never flashes a spinner, never replaces a
// shown error with one, and a transient failure keeps the good value it had.
//
// Only a value a mounted view holds refreshes in the background (#59): a fetch from a component's
// setup or lifecycle hook holds it until that component unmounts. A fetch after an `await`, in a
// watch callback or an event handler has no scope (Vue carries none across async boundaries): it
// goes through `composables/useHeldReads`, and in dev one that leaves the value unheld warns. An invalidation of a value
// nobody holds only marks it stale — the next mount's fetch (or `ensure`) reads it — so leaving a
// page that loaded every endpoint plan does not make each later write re-read them all.
import { getCurrentScope, onScopeDispose, ref, shallowRef, type EffectScope } from "vue";
import { ApiError, errorMessage, type ReadOpts } from "@/api";
import { MIN_RETURN_AGE_MS, type RefreshReason } from "@/lib/freshness";

/** `mount`: a view needs it (spinner while nothing is loaded). `force`: also show this read's
 * failure over a value already held. `background`: no visible state until the answer. */
export type FetchMode = "mount" | "force" | "background";

/** How a failed read is taken: `transient` (offline, 5xx) keeps a loaded value; `definitive` (the
 * server refuses it now, a 422) drops it and shows the error; `gone` (a 404) also stops the
 * background refreshes until the next explicit fetch. */
export type FailureKind = "transient" | "definitive" | "gone";

export function cachedValue<T>(
  load: (opts: ReadOpts) => Promise<T>,
  empty: T,
  classify: (e: unknown) => FailureKind = () => "transient",
) {
  // `shallowRef`, not `ref`: with a generic `T`, `ref<T>` collides with Vue's `UnwrapRefSimple<T>`
  // machinery; every update replaces the value wholesale anyway.
  const data = shallowRef<T>(empty);
  const loaded = ref(false);
  const loading = ref(false);
  const error = ref<string | null>(null);

  let inFlight: Promise<void> | null = null;
  let again = false;
  let loud = false;
  /** A view waits on the read in flight: its 401 goes to /login, not quietly away. */
  let foreground = false;
  /** Someone fetched it (and it is not gone): background refreshes keep it fresh. */
  let asked = false;
  /** Invalidated while no view held it: the next `ensure` reads it. */
  let stale = false;
  let settledAt = -Infinity;
  // Bumped by every local write: a read that started before one is stale and is read again
  // rather than applied over it.
  let epoch = 0;
  // Server copies `patch`ed in while a read is in flight: that read may predate them (a list read
  // that started before an item was created), so they are applied again over its answer.
  let patches: Array<(current: T) => T> = [];
  /** The mounted components (their effect scopes) that fetched it. */
  const holders = new Set<EffectScope>();

  function hold(): void {
    const scope = getCurrentScope();
    if (!scope) {
      // Nobody will hold it: it would go stale, unrefreshed, under the view that asked (#59).
      if (import.meta.env.DEV && holders.size === 0) {
        console.warn(
          "cachedValue: fetched outside any component scope, so no view holds it and it will not refresh " +
            "in the background — read it in setup / a hook's synchronous part, or through useHeldReads()",
        );
      }
      return;
    }
    if (holders.has(scope)) return;
    holders.add(scope);
    onScopeDispose(() => holders.delete(scope));
  }

  function drop(message: string): void {
    data.value = empty;
    loaded.value = false;
    error.value = message;
  }

  async function readOnce(): Promise<void> {
    const started = epoch;
    const background = !foreground;
    stale = false;
    patches = [];
    try {
      const fresh = await load({ background });
      if (!asked) return; // retired meanwhile
      if (started !== epoch) {
        again = true;
        return;
      }
      data.value = patches.reduce<T>((value, next) => next(value), fresh);
      loaded.value = true;
      error.value = null;
    } catch (e) {
      if (!asked) return;
      // A view joined a quiet read the session ended under: ask once more, as the view's read.
      const quiet401 = background && foreground && e instanceof ApiError && e.status === 401;
      if (started !== epoch || quiet401) {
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
    } finally {
      patches = [];
    }
  }

  /** Concurrent calls share the one request in flight (a `force` makes its failure visible). A
   * call from a component holds the value while that component is mounted. */
  function fetch(mode: FetchMode = "mount"): Promise<void> {
    if (mode !== "background") {
      hold();
      asked = true;
      foreground = true;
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
        foreground = false;
        inFlight = null;
        settledAt = Date.now();
      }
    })();
    return inFlight;
  }

  /** For a component that only shows the value (tag chips): holds it, and reads it if nothing is
   * loaded or it went stale while nobody held it. */
  function ensure(): void {
    hold();
    if (stale || (!loaded.value && !loading.value)) void fetch();
  }

  /** Something may have changed on the server. A write's invalidation re-reads (once more after a
   * read in flight, which may predate it); a `return` one is satisfied by a read in flight or
   * settled within `MIN_RETURN_AGE_MS`. A value never asked for (or gone) stays unasked; one no
   * mounted view holds is only marked stale. */
  function invalidate(reason: RefreshReason = "write"): void {
    if (!asked) return;
    // Checked before a read in flight: its view may have unmounted meanwhile, and an unheld value
    // is never re-read in the background.
    if (holders.size === 0) {
      stale = true;
      return;
    }
    if (inFlight) {
      if (reason === "write") again = true;
      return;
    }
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
   * superseding a read in flight, and applied again over that read's answer, which may be older. */
  function patch(next: (current: T) => T): void {
    data.value = next(data.value);
    if (inFlight) patches.push(next);
  }

  /** It no longer exists (its endpoint was deleted): drop it and stop refreshing it. */
  function retire(message: string): void {
    asked = false;
    drop(message);
  }

  return { data, loaded, loading, error, fetch, ensure, invalidate, mutate, patch, retire };
}
