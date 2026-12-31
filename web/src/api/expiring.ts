// `GET /api/expiring` (#66) — what expires within 30 days or already has — mirrors
// `src/server/api/expiring_view.rs`. Read-only: renewing and revoking go through each kind's own
// routes. The server decides whose items are listed (yours; the space's too for an admin).
import { api } from "./client";
import type { ReadOpts } from "./client";
import type { ScopeKind } from "./types";

/** Disjoint: `expired` (at or before `now`), `week` (within 7 days), `month` (within 30 days). */
export type ExpiryBucket = "expired" | "week" | "month";

export type ExpiringKind = "service_token" | "space_token" | "authorization" | "runner" | "mcp_client";

export interface ExpiringItem {
  kind: ExpiringKind;
  /** What the kind's own routes take: a token's, runner's or OAuth client's uuid, an authorization's slug. */
  id: string;
  name: string;
  scope: ScopeKind;
  expires_at: string;
  bucket: ExpiryBucket;
  /** Nothing to act on, by the server's rule (an MCP client in `month`: its connection lives at
   * most 30 days and renews on each sign-in) — left out of the `month` badge, shown calm. */
  routine: boolean;
  /** `authorization` only. */
  authorization_kind?: "token" | "app" | "delegated";
  /** `authorization` only: a never-approved space draft (its expiry is the draft's). */
  draft?: boolean;
  /** `mcp_client` only, always set there: revoking this MCP grant ends the connection. */
  grant_id?: string;
}

/** The nav badges, cumulative: `week` = expired + within 7 days; `month` = that plus within 30
 * days, except `routine` items. */
export interface ExpiryBadge {
  week: number;
  month: number;
}

export interface ExpiryReport {
  now: string;
  /** Items per bucket, every kind. */
  counts: Record<ExpiryBucket, number>;
  badge: ExpiryBadge;
  /** Soonest first. */
  items: ExpiringItem[];
}

export const expiringApi = {
  get: (opts?: ReadOpts): Promise<ExpiryReport> => api.get("/api/expiring", opts),
};
