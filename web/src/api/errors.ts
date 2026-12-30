// The Errors section (#67) — mirrors `src/server/api/errors_view.rs`: `GET /api/errors/state`
// (what is broken now, gone once fixed), `GET /api/errors/events` (what failed, gone with
// `SY_RETENTION_DAYS`) and `GET /api/errors/count` (the nav badges, per kind). Read-only, nothing to
// acknowledge; the server decides whose items are listed.
import { api } from "./client";
import type { ReadOpts } from "./client";
import { readPage, type ListParams, type Page } from "./pages";
import type { ScopeKind } from "./types";

export type ErrorStateKind = "endpoint" | "command" | "agent" | "instance" | "hook" | "schedule" | "runner";
export type ErrorStateCode = "plan_failed" | "service_deleted" | "trigger_problems" | "offline" | "token_expired";

export interface ErrorStateItem {
  kind: ErrorStateKind;
  scope: ScopeKind;
  owner_id?: string;
  /** What the object's own routes take: a slug, a runner's id. */
  key: string;
  /** A slug, a runner's name. */
  name: string;
  code: ErrorStateCode;
  message: string;
  /** Runners only: their last contact (or creation, if they never connected). */
  since: string | null;
  tags: string[];
}

export type ErrorEventKind = "run" | "firing" | "delivery";
export type ErrorEventStatus = "failed" | "timed_out" | "interrupted" | "expired" | "refused" | "missed";

export interface ErrorEventItem {
  kind: ErrorEventKind;
  /** The run's, firing's or delivery's id. */
  id: string;
  at: string;
  scope: ScopeKind;
  owner_id?: string;
  status: ErrorEventStatus;
  /** A run's target slug, a firing's schedule slug, a delivery's hook slug. */
  subject: string;
  /** A run's first error kind (`missing_var`, `runner_lost`, …); `null` for firings and deliveries. */
  code: string | null;
  message: string | null;
  /** The run itself, or the run a firing or delivery started. */
  run_id: string | null;
  endpoint_slug?: string;
  target_kind?: string;
  tool_name?: string;
  channel?: string;
  parent_run_id?: string;
  event_type?: string;
}

/** The object kinds a badge counts on (`ErrorTarget` on the server); also the events list's `target` facet. */
export type ErrorBadgeKind = "endpoint" | "script" | "command" | "agent" | "instance" | "hook" | "schedule" | "runner";

/** One kind's badge: its broken state items and its failed events. */
export interface ErrorKindCount {
  state: number;
  events: number;
}

/** `state` and `events` are each the total of its unfiltered list; `kinds` holds every badge kind (zeros included). */
export interface ErrorCounts {
  kinds: Record<ErrorBadgeKind, ErrorKindCount>;
  state: number;
  events: number;
}

export const errorsApi = {
  state: (params: ListParams, opts?: ReadOpts): Promise<Page<ErrorStateItem>> => readPage("/api/errors/state", params, opts),
  events: (params: ListParams, opts?: ReadOpts): Promise<Page<ErrorEventItem>> => readPage("/api/errors/events", params, opts),
  count: (opts?: ReadOpts): Promise<ErrorCounts> => api.get("/api/errors/count", opts),
};
