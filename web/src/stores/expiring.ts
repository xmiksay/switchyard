// The expiry report (#66) behind both the Expiring page and the nav badges: one cached value, so
// the badge needs no fetch of its own. The nav (mounted for the app's life) holds it, so it
// refreshes like every cached list (#47) — on every write's `invalidateLists` (a token mint or
// revoke, an authorization's new credential, …) and when the tab comes back — and the page's
// mount re-reads it.
import { computed, ref, watch } from "vue";
import { defineStore } from "pinia";
import { authorizationsApi, expiringApi, grantsApi, runnersApi, tokensApi } from "@/api";
import type { ExpiringItem, ExpiryReport } from "@/api";
import { invalidateLists, registerList } from "@/lib/freshness";
import { cachedValue } from "./cachedValue";

export const useExpiringStore = defineStore("expiring", () => {
  const report = cachedValue<ExpiryReport | null>((o) => expiringApi.get(o), null);
  registerList("expiring", report.invalidate);

  /** The browser's clock when the report arrived, so its `now` can be carried forward from then
   * (`useServerClock`) however long it sat in the cache. */
  const receivedAt = ref(0);
  watch(report.data, () => (receivedAt.value = Date.now()), { flush: "sync" });

  // The server's numbers as is: it alone knows which MCP clients the 30-day badge leaves out.
  const badges = computed(() => report.data.value?.badge ?? { week: 0, month: 0 });

  /** Through each kind's own route; every cached list (this report too) then refreshes. */
  async function revoke(item: ExpiringItem): Promise<void> {
    switch (item.kind) {
      case "service_token":
      case "space_token":
        await tokensApi.revoke(item.id);
        break;
      case "authorization":
        await authorizationsApi.revoke(item.id);
        break;
      case "runner":
        await runnersApi.revoke(item.id);
        break;
      case "mcp_client":
        if (!item.grant_id) return;
        await grantsApi.revoke(item.grant_id);
        break;
    }
    invalidateLists();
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
