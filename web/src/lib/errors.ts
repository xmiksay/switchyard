// The pure half of the Errors section (#67): labels, tones, sorts and where each item links to.
// Whose items are listed is the server's decision; nothing here filters.
import type { RouteLocationRaw } from "vue-router";
import type {
  ErrorBadgeKind,
  ErrorCounts,
  ErrorEventItem,
  ErrorEventKind,
  ErrorEventStatus,
  ErrorKindCount,
  ErrorStateCode,
  ErrorStateItem,
  ErrorStateKind,
} from "@/api";
import type { SortSpec } from "./listSort";
import type { Tone } from "./tone";

export const STATE_KINDS: readonly ErrorStateKind[] = [
  "endpoint",
  "command",
  "agent",
  "instance",
  "hook",
  "schedule",
  "runner",
  "script",
  "service",
  "api_call",
  "skill",
];
export const STATE_CODES: readonly ErrorStateCode[] = [
  "plan_failed",
  "service_deleted",
  "trigger_problems",
  "offline",
  "token_expired",
  "pack_rule",
  "protocol_refused",
  "check_failed",
];
export const EVENT_KINDS: readonly ErrorEventKind[] = ["run", "firing", "delivery"];
export const EVENT_STATUSES: readonly ErrorEventStatus[] = ["failed", "timed_out", "interrupted", "expired", "refused", "missed"];

/** The kinds a nav badge counts on, in `GET /api/errors/count`'s `kinds`. */
export const BADGE_KINDS: readonly ErrorBadgeKind[] = [
  "endpoint",
  "script",
  "command",
  "agent",
  "instance",
  "hook",
  "schedule",
  "runner",
  "service",
  "api_call",
  "skill",
];
/** The events list's `target` facet as offered: instances, runners, services, api_calls (a
 * method's runs count on their endpoint) and skills only break, they never fail an event. */
export const EVENT_TARGETS: readonly ErrorBadgeKind[] = ["endpoint", "script", "command", "agent", "hook", "schedule"];

/** The counts before the first read: every kind at zero, like the server's answer with nothing wrong. */
export function noErrors(): ErrorCounts {
  const kinds = Object.fromEntries(BADGE_KINDS.map((k) => [k, { state: 0, events: 0 }])) as Record<ErrorBadgeKind, ErrorKindCount>;
  return { kinds, state: 0, events: 0 };
}

/** A nav badge opens the Errors page filtered to its kind: what is broken when anything is (it
 * stays until repaired, and explains the failures it causes), else the failures. */
export function badgeLink(kind: ErrorBadgeKind, count: ErrorKindCount): RouteLocationRaw {
  return count.state > 0 ? { path: "/errors/state", query: { kind } } : { path: "/errors/events", query: { target: kind } };
}

/** A section badge's accessible name: its count and the section it counts for. */
export function badgeLabel(n: number, section: string): string {
  return `${n} errors in ${section}`;
}

export function badgeTitle(count: ErrorKindCount): string {
  return `${count.state} broken, ${count.events} failed`;
}

export const CODE_LABELS: Record<ErrorStateCode, string> = {
  plan_failed: "fails to plan",
  service_deleted: "service deleted",
  trigger_problems: "trigger problems",
  offline: "offline",
  token_expired: "token expired",
  pack_rule: "breaks a pack rule",
  protocol_refused: "protocol refused",
  check_failed: "check failed",
};

export const EVENT_KIND_LABELS: Record<ErrorEventKind, string> = {
  run: "run",
  firing: "schedule firing",
  delivery: "hook delivery",
};

/** `docs/lists.md`: state sorts by kind (then name) ascending, events by `at` newest first. */
export const STATE_SORT: SortSpec<"kind" | "name" | "since"> = { sorts: ["kind", "name", "since"], sort: "kind", order: "asc" };
export const EVENTS_SORT: SortSpec<"at"> = { sorts: ["at"], sort: "at", order: "desc" };

/** An offline runner may just be stopped and a failed check is retried by the next read;
 * everything else is broken. */
export function codeTone(code: ErrorStateCode): Tone {
  return code === "offline" || code === "check_failed" ? "partial" : "error";
}

export function eventTone(status: ErrorEventStatus): Tone {
  switch (status) {
    case "failed":
      return "error";
    case "timed_out":
      return "timeout";
    case "missed":
      return "partial";
    case "interrupted":
    case "expired":
    case "refused":
      return "denied";
  }
}

/** The broken object's own page, where it is repaired. */
export function stateLink(item: ErrorStateItem): RouteLocationRaw {
  const slug = { slug: item.key };
  switch (item.kind) {
    case "endpoint":
      return { name: "endpoint-detail", params: slug };
    case "command":
      return { name: "command-detail", params: slug };
    case "agent":
      return { name: "agent-detail", params: slug };
    case "instance":
      return { name: "instance-edit", params: slug };
    case "hook":
      return { name: "hook-detail", params: slug };
    case "schedule":
      return { name: "schedule-detail", params: slug };
    case "runner":
      return { name: "runners" };
    case "script":
      return { name: "script-detail", params: slug };
    case "service":
      return { name: "service-detail", params: slug };
    case "api_call":
      return { name: "api-call-detail", params: slug };
    case "skill":
      return { name: "skill-edit", params: slug };
  }
}

export interface EventLink {
  to: RouteLocationRaw;
  label: string;
}

/** A run links to itself; a firing to its schedule, a delivery to its hook — and each to the
 * run it started, if any. */
export function eventLinks(item: ErrorEventItem): EventLink[] {
  const run = item.run_id ? [{ to: { name: "run-detail", params: { id: item.run_id } }, label: "run" }] : [];
  switch (item.kind) {
    case "run":
      return run;
    case "firing":
      return [{ to: { name: "schedule-detail", params: { slug: item.subject } }, label: "schedule" }, ...run];
    case "delivery":
      return [{ to: { name: "hook-detail", params: { slug: item.subject } }, label: "hook" }, ...run];
  }
}

/** Where a run came from, beside its target: the endpoint and tool, or its channel. */
export function eventContext(item: ErrorEventItem): string {
  if (item.kind === "delivery") return item.event_type ?? "";
  if (item.kind === "firing") return "";
  const parts = [item.target_kind, item.endpoint_slug && item.tool_name ? `${item.endpoint_slug} · ${item.tool_name}` : item.endpoint_slug, item.channel];
  return parts.filter(Boolean).join(" · ");
}
