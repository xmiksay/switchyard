// The open run (`RunDetailView`): read, polled while live, and cancelled. The run log itself is a
// #64 list (`views/RunsView`, `useListFilter`), not held here.
import { ref } from "vue";
import { defineStore } from "pinia";
import { errorMessage, runsApi } from "@/api";
import type { RunDetailView } from "@/api";

export const useRunsStore = defineStore("runs", () => {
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
    detail,
    detailLoading,
    detailError,
    cancelError,
    fetchOne,
    refreshOne,
    cancel,
  };
});
