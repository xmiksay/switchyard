// The server's clock, ticking while the calling component is mounted (#66): a report carries the
// server's `now`; the offset to the browser's clock is taken whenever that `now` changes (each
// read), and the returned time advances every `TICK_MS`, so relative times and buckets on an open
// page do not go stale between reads. No polling: reads still follow the #47 freshness rules.
import { onScopeDispose, ref, watch } from "vue";
import type { Ref } from "vue";

export const TICK_MS = 30_000;

/** Milliseconds since the epoch on the server's clock; `serverNow` is an ISO time or nothing yet. */
export function useServerClock(serverNow: () => string | undefined): Ref<number> {
  let offset = 0;
  const now = ref(Date.now());

  watch(
    serverNow,
    (s) => {
      const at = s ? Date.parse(s) : NaN;
      offset = Number.isNaN(at) ? 0 : at - Date.now();
      now.value = Date.now() + offset;
    },
    { immediate: true },
  );

  const timer = setInterval(() => (now.value = Date.now() + offset), TICK_MS);
  onScopeDispose(() => clearInterval(timer));
  return now;
}
