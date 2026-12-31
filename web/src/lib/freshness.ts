// Keeps every cached list fresh (#47): lists are created over MCP in another client while the tab
// stays open, and a write or a Changes decision here moves other lists too (a space write re-pins
// dependents, an approval materializes a whole set). Stores register how to revalidate themselves
// by id (a new Pinia instance replaces the entry); a mounted view may register its own loader.
// Nothing here knows a store, so the stores and the views can both reach it. A store refreshes
// only while a mounted view holds it (`stores/cachedValue`); the others are marked stale.

/** Why a refresh was asked: a write or Changes decision here (`write`, always re-read — the
 * server moved for sure), or the tab came back (`return`, re-read unless read just now). */
export type RefreshReason = "write" | "return";

/** Fan-out bound: a `return` refresh skips a store whose last read settled (a failed one too)
 * less than this long ago — tab switching re-reads each loaded list at most once per window, and
 * a failing backend is asked again no more often than that. */
export const MIN_RETURN_AGE_MS = 10_000;

type Refresh = (reason: RefreshReason) => unknown;

/** Which writes a cached list follows: `every` one, or only those that may move the expiry
 * report (`expiry`, #77) — the tab's return refreshes both. */
export type Follows = "every" | "expiry";

/** What a write may have moved beyond the definitions: `expiry` — a token, an authorization or
 * its credential, a runner, an MCP grant, or an approval that may materialize one. */
export interface WriteTouches {
  expiry?: boolean;
}

const lists = new Map<string, { refresh: Refresh; follows: Follows }>();
const viewLists = new Set<Refresh>();
const views = new Set<() => unknown>();

/** Called by a cached store once it exists; `refresh` revalidates it if it holds anything. */
export function registerList(id: string, refresh: Refresh, follows: Follows = "every"): void {
  lists.set(id, { refresh, follows });
}

/** After any create, update, delete, save-and-apply or Changes decision: every cached list may
 * have moved, so each one a mounted view holds refreshes in the background, the rest go stale. A
 * list that follows only `expiry` writes refreshes when `touches.expiry` says the write was one. */
export function invalidateLists(reason: RefreshReason = "write", touches: WriteTouches = {}): void {
  for (const { refresh, follows } of lists.values()) {
    if (reason === "return" || follows === "every" || touches.expiry) refresh(reason);
  }
  for (const refresh of viewLists) refresh(reason);
}

/** Registers a mounted view's paged list (#64, `useListFilter`): refreshed like a cached list on
 * every invalidation and when the tab comes back. Returns its removal. */
export function addListRefresh(refresh: Refresh): () => void {
  viewLists.add(refresh);
  return () => viewLists.delete(refresh);
}

/** Registers a mounted view's own loader for focus refreshes; returns its removal. The loader
 * reads in the background (`ReadOpts.background`): a 401 there fails quietly. */
export function addViewRefresh(refresh: () => unknown): () => void {
  views.add(refresh);
  return () => views.delete(refresh);
}

// `focus` and `visibilitychange` usually fire together; one refresh serves both.
const COALESCE_MS = 1000;
let lastRefresh = -Infinity;

/** The tab came back: revalidate every held list and every mounted view's loader, once. These
 * are background reads — a 401 among them fails quietly instead of leaving the page. */
export function refreshOnReturn(now = Date.now()): void {
  if (now - lastRefresh < COALESCE_MS) return;
  lastRefresh = now;
  invalidateLists("return");
  for (const refresh of views) refresh();
}

const installed: Array<() => void> = [];

/** Installed once in `main.ts`; returns the removal of its listeners. */
export function installRefreshOnReturn(win: EventTarget = window, doc: Document = document): () => void {
  const onFocus = () => refreshOnReturn();
  const onVisibility = () => {
    if (doc.visibilityState === "visible") refreshOnReturn();
  };
  win.addEventListener("focus", onFocus);
  doc.addEventListener("visibilitychange", onVisibility);
  const remove = () => {
    win.removeEventListener("focus", onFocus);
    doc.removeEventListener("visibilitychange", onVisibility);
  };
  installed.push(remove);
  return remove;
}

/** Tests only: forget every registration, installed listener and the coalescing clock. */
export function resetFreshness(): void {
  lists.clear();
  viewLists.clear();
  views.clear();
  while (installed.length > 0) installed.pop()?.();
  lastRefresh = -Infinity;
}
