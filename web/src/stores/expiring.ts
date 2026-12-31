// The expiry report (#66) behind both the Expiring page and the nav badges: one cached value, so
// the badge needs no fetch of its own. The nav (mounted for the app's life) holds it, so it
// refreshes like a cached list (#47), but only on the writes that may move it (#77: a token, an
// authorization, a runner, an MCP grant, a Changes decision or save-and-apply, a plugin —
// `invalidateLists`' `expiry`) and when the tab comes back; the page's mount re-reads it.
import { computed, ref, watch } from "vue";
import { defineStore } from "pinia";
import { expiringApi } from "@/api";
import type { ExpiringItem, ExpiryReport } from "@/api";
import { registerList } from "@/lib/freshness";
import { cachedValue } from "./cachedValue";
import { useAuthorizationsStore } from "./authorizations";
import { useGrantsStore } from "./grants";
import { useRunnersStore } from "./runners";
import { useTokensStore } from "./tokens";

export const useExpiringStore = defineStore("expiring", () => {
  const report = cachedValue<ExpiryReport | null>((o) => expiringApi.get(o), null);
  registerList("expiring", report.invalidate, "expiry");

  /** The browser's clock when the report arrived, so its `now` can be carried forward from then
   * (`useServerClock`) however long it sat in the cache. */
  const receivedAt = ref(0);
  watch(report.data, () => (receivedAt.value = Date.now()), { flush: "sync" });

  // The server's numbers as is: it alone knows which MCP clients the 30-day badge leaves out.
  const badges = computed(() => report.data.value?.badge ?? { week: 0, month: 0 });

  /** Through each kind's own store, so its state stays consistent; its write refreshes this
   * report too. */
  async function revoke(item: ExpiringItem): Promise<void> {
    switch (item.kind) {
      case "service_token":
      case "space_token":
        return useTokensStore().revoke(item.id);
      case "authorization":
        await useAuthorizationsStore().revoke(item.id);
        return;
      case "runner":
        return useRunnersStore().revoke(item.id);
      case "mcp_client":
        // Always set for this kind (a connection without a grant is not reported).
        if (item.grant_id) return useGrantsStore().revoke(item.grant_id);
    }
  }

  return {
    report: report.data,
    receivedAt,
    loaded: report.loaded,
    loading: report.loading,
    error: report.error,
    badges,
    fetch: (): Promise<void> => report.fetch(),
    revoke,
  };
});
