// The Errors section (#67) — mirrors `src/server/api/errors_view.rs`: `GET /api/errors/state`
// (what is broken now, gone once fixed), `GET /api/errors/events` (what failed, gone with
// `SY_RETENTION_DAYS`) and `GET /api/errors/count` (the nav badges, per kind). Read-only, nothing to
// acknowledge; the server decides whose items are listed.
import { api } from "./client";
import type { ReadOpts } from "./client";
import { readPage, type ListParams, type Page } from "./pages";
import type { ScopeKind } from "./types";

/** Every badge kind can be broken: a definition by a pack rule or its plan, an instance by its
 * deleted service, a trigger by its problems, a runner offline; plus `agent_memory` (#65), an
 * agent's memory file merged from concurrent runs, counted on the agent's badge. */
export type ErrorStateKind = ErrorBadgeKind | "agent_memory";
/** `pack_rule`: what a save would refuse it for; `protocol_refused`: a runner whose last `hello`
 * was refused for its protocol; `check_failed`: the store failed while checking it (transient). */
export type ErrorStateCode =
  | "plan_failed"
  | "service_deleted"
  | "trigger_problems"
  | "offline"
  | "token_expired"
  | "pack_rule"
  | "protocol_refused"
  | "check_failed"
  | "memory_conflict";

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
  /** Runners only: their last contact (or creation, if they never connected), when their token
   * expired, or when their protocol was refused. */
  since: string | null;
  tags: string[];
}

export type ErrorEventKind = "run" | "firing" | "delivery";
export type ErrorEventStatus = "failed" | "timed_out" | "interrupted" | "expired" | "refused" | "missed";

export interface ErrorEventItem {
  kind: ErrorEventKind;
  /** The run's, firing's or delivery's id. */
  id: string;
  /** When it failed: a run's end (else its creation), a delivery's end (else its receipt), a firing's time. */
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
export type ErrorBadgeKind =
  | "endpoint"
  | "script"
  | "command"
  | "agent"
  | "instance"
  | "hook"
  | "schedule"
  | "runner"
  | "service"
  | "api_call"
  | "skill";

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
