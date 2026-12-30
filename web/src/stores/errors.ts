// The Errors badges (#67): `GET /api/errors/count` as one cached value, refreshed like the expiry
// report (#66) — the nav holds it for the app's life, so every write's `invalidateLists` and the
// tab's return re-read it, and opening the Errors section re-reads it too. No polling.
import { computed } from "vue";
import { defineStore } from "pinia";
import { errorsApi } from "@/api";
import type { ErrorBadgeKind, ErrorCounts } from "@/api";
import { registerList } from "@/lib/freshness";
import { BADGE_KINDS, noErrors } from "@/lib/errors";
import { cachedValue } from "./cachedValue";

export const useErrorsStore = defineStore("errors", () => {
  const counts = cachedValue<ErrorCounts>((o) => errorsApi.count(o), noErrors());
  registerList("errors", counts.invalidate);

  /** The Errors item's badge: broken state plus recorded failures, the tabs' totals. */
  const badge = computed(() => counts.data.value.state + counts.data.value.events);

  /** One badge per nav section: that kind's broken state plus its failed events. */
  const kindBadges = computed(() => {
    const kinds = counts.data.value.kinds;
    return Object.fromEntries(BADGE_KINDS.map((k) => [k, kinds[k].state + kinds[k].events])) as Record<ErrorBadgeKind, number>;
  });

  return {
    counts: counts.data,
    badge,
    kindBadges,
    fetch: (): Promise<void> => counts.fetch(),
  };
});
