// The pure half of the Expiring page and its nav badges (#66): what a bucket looks like, how far
// off an expiry is, and where each kind is renewed. Revoking lives in `stores/expiring`.
import type { RouteLocationRaw } from "vue-router";
import type { ExpiringItem, ExpiringKind, ExpiryBucket, ExpiryReport } from "@/api";
import type { Tone } from "./tone";

/** The nav badges: "< 7 days" counts what already expired too, "< 30 days" everything listed. */
export function badgeCounts(counts: ExpiryReport["counts"]): { week: number; month: number } {
  const week = counts.expired + counts.week;
  return { week, month: week + counts.month };
}

export const BUCKET_LABELS: Record<ExpiryBucket, string> = {
  expired: "expired",
  week: "< 7 days",
  month: "< 30 days",
};

export const KIND_LABELS: Record<ExpiringKind, string> = {
  service_token: "token",
  space_token: "space token",
  authorization: "authorization",
  runner: "runner token",
  mcp_client: "mcp client",
};

/** An MCP client's connection lives at most 30 days and renews whenever the client signs in
 * again, so every active one sits in `month` — routine, not a warning. */
export function isRoutine(item: ExpiringItem): boolean {
  return item.kind === "mcp_client" && item.bucket === "month";
}

export function itemTone(item: ExpiringItem): Tone {
  if (isRoutine(item)) return "neutral";
  return item.bucket === "expired" ? "error" : item.bucket === "week" ? "budget" : "partial";
}

/** A row's highlight; literal class names, so Tailwind sees them. */
export function rowHighlight(item: ExpiringItem): string {
  if (isRoutine(item)) return "";
  return item.bucket === "expired" ? "bg-error/5" : item.bucket === "week" ? "bg-budget/5" : "";
}

const MINUTE = 60_000;
const HOUR = 60 * MINUTE;
const DAY = 24 * HOUR;

/** A row's identity: an `mcp_client` item is one per (client, grant), so the client id repeats. */
export function rowKey(item: ExpiringItem): string {
  return `${item.kind}:${item.id}:${item.grant_id ?? ""}`;
}

/** The item's bucket at `nowMs`, by the server's rule (`expiring_view::Bucket::of`), so an open page
 * moves a row on as time passes. Time only moves forward, so this never widens a bucket. */
export function bucketAt(expiresAt: string, nowMs: number): ExpiryBucket {
  const diff = Date.parse(expiresAt) - nowMs;
  if (diff <= 0) return "expired";
  return diff <= 7 * DAY ? "week" : "month";
}

function span(ms: number): string {
  const [n, unit] = ms < HOUR ? [Math.floor(ms / MINUTE), "minute"] : ms < 2 * DAY ? [Math.floor(ms / HOUR), "hour"] : [Math.floor(ms / DAY), "day"];
  return `${n} ${unit}${n === 1 ? "" : "s"}`;
}

/** "in 3 days", "expired 2 hours ago" — against `nowMs` (the server's clock, `useServerClock`). */
export function relativeExpiry(expiresAt: string, nowMs: number): string {
  const diff = Date.parse(expiresAt) - nowMs;
  if (Number.isNaN(diff)) return "";
  if (diff <= 0) return -diff < MINUTE ? "expired just now" : `expired ${span(-diff)} ago`;
  return diff < MINUTE ? "in under a minute" : `in ${span(diff)}`;
}

export interface RenewLink {
  to: RouteLocationRaw;
  label: string;
}

/** Where an item is renewed or rotated — every kind's own existing page. */
export function renewLinks(item: ExpiringItem): RenewLink[] {
  switch (item.kind) {
    case "service_token":
    case "space_token":
      return [{ to: { name: "tokens" }, label: "mint a new one" }];
    case "authorization": {
      const edit = { name: "authorization-edit", params: { slug: item.id } };
      if (item.draft) return [{ to: edit, label: "edit draft" }, { to: { name: "changes" }, label: "changes" }];
      return [{ to: edit, label: item.authorization_kind === "token" ? "new credential" : "edit" }];
    }
    case "runner":
      return [{ to: { name: "runners" }, label: "re-register" }];
    case "mcp_client":
      return [{ to: { name: "mcp-clients" }, label: "delegation" }];
  }
}

/** A draft has nothing approved to revoke; an MCP client only through its grant. */
export function canRevoke(item: ExpiringItem): boolean {
  if (item.kind === "authorization") return !item.draft;
  if (item.kind === "mcp_client") return item.grant_id !== undefined;
  return true;
}
