// The server's clock, ticking while the calling component is mounted (#66): a report carries the
// server's `now` and the store records the browser's time it arrived; their difference is the
// offset to the browser's clock, so a report read long ago (cached by the nav) still yields the
// server's current time. The returned time advances every `TICK_MS`, so relative times and
// buckets on an open page do not go stale between reads. No polling: reads still follow the #47
// freshness rules.
import { onScopeDispose, ref, watch } from "vue";
import type { Ref } from "vue";

export const TICK_MS = 30_000;

/** A report's `now` (ISO) and the browser's `Date.now()` when it arrived. */
export interface ServerTime {
  serverNow: string;
  receivedAt: number;
}

/** Milliseconds since the epoch on the server's clock; nothing read yet is the browser's clock. */
export function useServerClock(source: () => ServerTime | undefined): Ref<number> {
  let offset = 0;
  const now = ref(Date.now());

  watch(
    source,
    (s) => {
      const at = s ? Date.parse(s.serverNow) : NaN;
      offset = s && !Number.isNaN(at) ? at - s.receivedAt : 0;
      now.value = Date.now() + offset;
    },
    { immediate: true },
  );

  const timer = setInterval(() => (now.value = Date.now() + offset), TICK_MS);
  onScopeDispose(() => clearInterval(timer));
  return now;
}
