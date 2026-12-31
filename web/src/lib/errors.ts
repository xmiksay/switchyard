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
} from "@/api";
import type { SortSpec } from "./listSort";
import { listEnum, listSort } from "./listMeta";
import type { Tone } from "./tone";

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
/** Kinds that only break, never fail an event: instances, runners, services, api_calls (a
 * method's runs count on their endpoint) and skills. */
const NEVER_EVENT_TARGETS: readonly ErrorBadgeKind[] = ["instance", "runner", "service", "api_call", "skill"];
/** The events list's `target` facet as offered: its contract's enum without `NEVER_EVENT_TARGETS`. */
export const EVENT_TARGETS = ((listEnum("errors/events", "target") ?? []) as readonly ErrorBadgeKind[]).filter((k) => !NEVER_EVENT_TARGETS.includes(k));

/** The counts before the first read: every kind at zero, like the server's answer with nothing wrong. */
export function noErrors(): ErrorCounts {
  const kinds = Object.fromEntries(BADGE_KINDS.map((k) => [k, { state: 0, events: 0 }])) as Record<ErrorBadgeKind, ErrorKindCount>;
  return { kinds, state: 0, events: 0 };
}

/** A nav badge opens the Errors page filtered to what it counts — both lists' `target` facet:
 * what is broken when anything is (it stays until repaired, and explains the failures it causes;
 * an agent's memory conflicts count on `agent`), else the failures. */
export function badgeLink(kind: ErrorBadgeKind, count: ErrorKindCount): RouteLocationRaw {
  return { path: count.state > 0 ? "/errors/state" : "/errors/events", query: { target: kind } };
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
  memory_conflict: "memory conflict",
};

export const EVENT_KIND_LABELS: Record<ErrorEventKind, string> = {
  run: "run",
  firing: "schedule firing",
  delivery: "hook delivery",
};

/** The lists' sorts from their contract (`lib/listMeta`): state by kind (then name) ascending,
 * events by `at` newest first. */
export const STATE_SORT: SortSpec<string> = listSort("errors/state");
export const EVENTS_SORT: SortSpec<string> = listSort("errors/events");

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

/** A broken state item's kind in words: `agent_memory` reads "agent memory", `api_call` "api call". */
export function stateKindLabel(kind: string): string {
  return kind.replace(/_/g, " ");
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
    // An agent's memory file merged from concurrent runs (#65): its agent's memory section.
    case "agent_memory":
      return { name: "agent-detail", params: slug, hash: "#memory" };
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
