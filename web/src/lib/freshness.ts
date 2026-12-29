// Keeps every cached list fresh (#47): lists are created over MCP in another client while the tab
// stays open, and a write or a Changes decision here moves other lists too (a space write re-pins
// dependents, an approval materializes a whole set). Stores register how to revalidate themselves
// by id (a new Pinia instance replaces the entry); a mounted view may register its own loader.
// Nothing here knows a store, so the API layer and the stores can both reach it.

type Refresh = () => unknown;

const lists = new Map<string, Refresh>();
const views = new Set<Refresh>();

/** Called by a cached store once it exists; `refresh` revalidates it if it holds anything. */
export function registerList(id: string, refresh: Refresh): void {
  lists.set(id, refresh);
}

/** After any create, update, delete, save-and-apply or Changes decision: every cached list may
 * have moved, so each one that was loaded refreshes in the background. */
export function invalidateLists(): void {
  for (const refresh of lists.values()) refresh();
}

/** Registers a mounted view's own loader for focus refreshes; returns its removal. */
export function addViewRefresh(refresh: Refresh): () => void {
  views.add(refresh);
  return () => views.delete(refresh);
}

// `focus` and `visibilitychange` usually fire together; one refresh serves both.
const COALESCE_MS = 1000;
let lastRefresh = -Infinity;

/** The tab came back: revalidate every loaded list and every mounted view's loader, once. */
export function refreshOnReturn(now = Date.now()): void {
  if (now - lastRefresh < COALESCE_MS) return;
  lastRefresh = now;
  invalidateLists();
  for (const refresh of views) refresh();
}

/** Installed once in `main.ts`. */
export function installRefreshOnReturn(win: Window = window, doc: Document = document): void {
  win.addEventListener("focus", () => refreshOnReturn());
  doc.addEventListener("visibilitychange", () => {
    if (doc.visibilityState === "visible") refreshOnReturn();
  });
}

/** Tests only: forget every registration and the coalescing clock. */
export function resetFreshness(): void {
  lists.clear();
  views.clear();
  lastRefresh = -Infinity;
}
