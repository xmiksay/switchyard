// A list a view (or `useListFilter`) reads itself rather than through a cached store. The latest
// load wins — a filter change or an action's reload may overtake a read in flight — and a quiet
// load (the tab came back, `useRefreshOnReturn`) shows no spinner and no transient failure, and
// never supersedes a load the user started: while one is in flight it is skipped, so its answer
// (for the new filter) is the one applied. `reload` (a write elsewhere moved the server) is quiet
// too, but never lost: while a load is in flight, it runs once that load is done, since the
// load's answer may predate the write. `returned` is the tab's return for a paged list: a quiet
// load unless the last applied read settled — a failed one too — less than `MIN_RETURN_AGE_MS` ago (#47's
// rule, #80); the load reads the current filter and page, so both stay.
import { ref } from "vue";
import { errorMessage, type ReadOpts } from "@/api";
import { MIN_RETURN_AGE_MS } from "@/lib/freshness";

export interface LatestLoadOptions {
  /** Start in the loading state, for a view that loads on mount (no empty-state flash). */
  loading?: boolean;
  /** Also called with a non-quiet load's failure (a view that shows `errorMessages`). */
  onError?: (e: unknown) => void;
}

/** `read` gets `{background: true}` on a quiet load: a 401 there fails quietly (`api/client`). */
export function useLatestLoad<T>(read: (opts: ReadOpts) => Promise<T>, apply: (value: T) => void, opts: LatestLoadOptions = {}) {
  const loading = ref(opts.loading ?? false);
  const error = ref<string | null>(null);
  let latest = 0;
  let reloadAfter = false;
  let settledAt = -Infinity;

  async function load(quiet = false): Promise<void> {
    if (quiet && loading.value) return;
    const seq = ++latest;
    if (!quiet) {
      loading.value = true;
      error.value = null;
    }
    try {
      const value = await read({ background: quiet });
      if (seq !== latest) return;
      apply(value);
      error.value = null;
    } catch (e) {
      if (seq !== latest || quiet) return;
      error.value = errorMessage(e);
      opts.onError?.(e);
    } finally {
      // Only the latest load's answer is what the list shows: a superseded one finishing late
      // does not make it fresh.
      if (seq === latest) {
        settledAt = Date.now();
        loading.value = false;
        if (reloadAfter) {
          reloadAfter = false;
          void load(true);
        }
      }
    }
  }

  /** A quiet load after a write: now, or after the load in flight (which it then follows). */
  function reload(): void {
    if (loading.value) reloadAfter = true;
    else void load(true);
  }

  /** The tab came back: a quiet load, unless the last read settled less than
   * `MIN_RETURN_AGE_MS` ago. */
  function returned(): void {
    if (Date.now() - settledAt >= MIN_RETURN_AGE_MS) void load(true);
  }

  return { loading, error, load, reload, returned };
}
