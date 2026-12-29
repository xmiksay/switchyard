// The run log. Unlike the definition stores, the list is filtered/paged server-side
// (`RunFilter` in `src/store/run.rs`) rather than fetched whole and cached — a growing audit
// trail is exactly the case a full-list cache doesn't scale to.
import { reactive, ref } from "vue";
import { defineStore } from "pinia";
import { errorMessage, runsApi } from "@/api";
import type { RunDetailView, RunFilterParams, RunStatus, RunSummaryView } from "@/api";

const PAGE_SIZE = 50;


export const useRunsStore = defineStore("runs", () => {
  const items = ref<RunSummaryView[]>([]);
  const loading = ref(false);
  const error = ref<string | null>(null);
  const filter = reactive<{ endpoint: string; status: RunStatus | ""; offset: number }>({
    endpoint: "",
    status: "",
    offset: 0,
  });
  /** One past the end of the current page implies more; the API returns no total count. */
  const hasMore = ref(false);

  // A filter or page change may overtake a read in flight; only the latest read is applied.
  let latest = 0;

  /** `quiet`: a refresh when the tab comes back — the page stays shown, a failure keeps it. */
  async function fetchList(quiet = false): Promise<void> {
    const seq = ++latest;
    if (!quiet) {
      loading.value = true;
      error.value = null;
    }
    try {
      const params: RunFilterParams = {
        limit: PAGE_SIZE + 1,
        offset: filter.offset,
      };
      if (filter.endpoint) params.endpoint = filter.endpoint;
      if (filter.status) params.status = filter.status;
      const rows = await runsApi.list(params);
      if (seq !== latest) return;
      error.value = null;
      hasMore.value = rows.length > PAGE_SIZE;
      items.value = rows.slice(0, PAGE_SIZE);
    } catch (e) {
      if (seq === latest && !quiet) error.value = errorMessage(e);
    } finally {
      if (seq === latest) loading.value = false;
    }
  }

  function resetAndFetch(): Promise<void> {
    filter.offset = 0;
    return fetchList();
  }

  function nextPage(): Promise<void> {
    filter.offset += PAGE_SIZE;
    return fetchList();
  }

  function prevPage(): Promise<void> {
    filter.offset = Math.max(0, filter.offset - PAGE_SIZE);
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
    hasMore,
    pageSize: PAGE_SIZE,
    fetchList,
    resetAndFetch,
    nextPage,
    prevPage,
    detail,
    detailLoading,
    detailError,
    cancelError,
    fetchOne,
    refreshOne,
    cancel,
  };
});
