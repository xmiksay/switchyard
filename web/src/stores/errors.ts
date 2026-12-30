// The Errors badge (#67): `GET /api/errors/count` as one cached value, refreshed like the expiry
// report (#66) — the nav holds it for the app's life, so every write's `invalidateLists` and the
// tab's return re-read it, and opening the Errors section re-reads it too. No polling.
import { computed } from "vue";
import { defineStore } from "pinia";
import { errorsApi } from "@/api";
import type { ErrorCounts } from "@/api";
import { registerList } from "@/lib/freshness";
import { cachedValue } from "./cachedValue";

export const useErrorsStore = defineStore("errors", () => {
  const counts = cachedValue<ErrorCounts>((o) => errorsApi.count(o), { state: 0, events: 0 });
  registerList("errors", counts.invalidate);

  /** What the nav shows: broken state plus recorded failures. */
  const badge = computed(() => counts.data.value.state + counts.data.value.events);

  return {
    counts: counts.data,
    badge,
    fetch: (): Promise<void> => counts.fetch(),
  };
});
