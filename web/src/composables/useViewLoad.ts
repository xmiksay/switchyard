// The loading block of a view whose list is not a cached store: `useLatestLoad`, a load on mount
// and a quiet (background) one when the tab comes back, for as long as the view is mounted.
import { onMounted } from "vue";
import type { ReadOpts } from "@/api";
import { useLatestLoad, type LatestLoadOptions } from "./useLatestLoad";
import { useRefreshOnReturn } from "./useRefreshOnReturn";

export function useViewLoad<T>(read: (opts: ReadOpts) => Promise<T>, apply: (value: T) => void, opts: LatestLoadOptions = {}) {
  const latest = useLatestLoad(read, apply, opts);
  onMounted(() => latest.load());
  useRefreshOnReturn(() => latest.load(true));
  return latest;
}
