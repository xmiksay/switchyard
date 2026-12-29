// A view whose list is not a cached store (it reads the API itself) re-reads it when the tab comes
// back, for as long as it is mounted — e.g. drafts proposed or runs started over MCP meanwhile.
// `refresh` should be quiet: keep what is shown, no loading state, a background read
// (`ReadOpts.background`). A view that reads one list on mount uses `useViewLoad` instead.
import { onMounted, onUnmounted } from "vue";
import { addViewRefresh } from "@/lib/freshness";

export function useRefreshOnReturn(refresh: () => unknown): void {
  let remove: (() => void) | null = null;
  onMounted(() => (remove = addViewRefresh(refresh)));
  onUnmounted(() => remove?.());
}
