// The run log. Unlike the definition caches, it is one page read from the server's filter
// (`docs/lists.md`: SQL filter, order, window and count) — a growing audit trail is exactly the
// case a full-list cache doesn't scale to. The envelope's `total` says whether a next page exists.
import { reactive, ref } from "vue";
import { defineStore } from "pinia";
import { errorMessage, runsApi } from "@/api";
import { useLatestLoad } from "@/composables/useLatestLoad";
import type { ListParams, Page, ReadOpts, RunDetailView, RunSummaryView } from "@/api";
import type { RunsFilter } from "@/lib/runsQuery";

export const PAGE_SIZE = 50;

export const useRunsStore = defineStore("runs", () => {
  const items = ref<RunSummaryView[]>([]);
  const filter = reactive<RunsFilter>({
    endpoint: "",
    status: "",
    offset: 0,
  });
  /** Every run matching the filter (the envelope's `total`). */
  const total = ref(0);
  const hasMore = ref(false);

  function readPage(opts: ReadOpts): Promise<Page<RunSummaryView>> {
    const params: ListParams = { limit: String(PAGE_SIZE), offset: String(filter.offset) };
    if (filter.endpoint) params.endpoint = filter.endpoint;
    if (filter.status) params.status = filter.status;
    return runsApi.page(params, opts);
  }

  // A filter or page change may overtake a read in flight; only the latest read is applied, and a
  // quiet refresh never overtakes a filter change's read.
  const { loading, error, load } = useLatestLoad(readPage, (page) => {
    items.value = page.items;
    total.value = page.total;
    hasMore.value = filter.offset + page.items.length < page.total;
  });

  /** `quiet`: a refresh when the tab comes back — a background read; the page stays shown, a
   * failure keeps it. */
  function fetchList(quiet = false): Promise<void> {
    return load(quiet);
  }

  function resetAndFetch(): Promise<void> {
    filter.offset = 0;
    return fetchList();
  }

  /** Applies a filter read from the route query (`lib/runsQuery`) and reads that page. */
  function applyFilter(next: RunsFilter): Promise<void> {
    Object.assign(filter, next);
    return fetchList();
  }

  const detail = ref<RunDetailView | null>(null);
  const detailLoading = ref(false);
  const detailError = ref<string | null>(null);

  /** Why the last stop was refused; the run page shows it beside the button, not instead of it. */
  const cancelError = ref<string | null>(null);

  /** Re-reads the open run without the loading state — the detail view polls a live run. A
   * failed poll keeps what is shown (the next one tries again), and an answer for a run that is
   * no longer open is dropped. */
  async function refreshOne(id: string): Promise<void> {
    try {
      const fresh = await runsApi.get(id);
      if (detail.value?.id === id) detail.value = fresh;
    } catch {
      // Transient: the next poll reads it again.
    }
  }

  /** Requests the stop of the run's tree; the run itself reports when it ended. */
  async function cancel(id: string): Promise<void> {
    cancelError.value = null;
    try {
      await runsApi.cancel(id);
      await refreshOne(id);
    } catch (e) {
      cancelError.value = errorMessage(e);
    }
  }

  async function fetchOne(id: string): Promise<void> {
    detailLoading.value = true;
    detailError.value = null;
    detail.value = null;
    try {
      detail.value = await runsApi.get(id);
    } catch (e) {
      detailError.value = errorMessage(e);
    } finally {
      detailLoading.value = false;
    }
  }

  return {
    items,
    loading,
    error,
    filter,
    total,
    hasMore,
    pageSize: PAGE_SIZE,
    fetchList,
    resetAndFetch,
    applyFilter,
    detail,
    detailLoading,
    detailError,
    cancelError,
    fetchOne,
    refreshOne,
    cancel,
  };
});
