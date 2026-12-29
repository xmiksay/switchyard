// A list a view (or the runs store) reads itself rather than through a cached store. The latest
// load wins — a filter change or an action's reload may overtake a read in flight — and a quiet
// load (the tab came back, `useRefreshOnReturn`) shows no spinner and no transient failure, and
// never supersedes a load the user started: while one is in flight it is skipped, so its answer
// (for the new filter) is the one applied.
import { ref } from "vue";
import { errorMessage, type ReadOpts } from "@/api";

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
      if (seq === latest) loading.value = false;
    }
  }

  return { loading, error, load };
}
