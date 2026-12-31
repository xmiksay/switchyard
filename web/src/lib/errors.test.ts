import { describe, expect, it } from "vitest";
import type { ErrorEventItem, ErrorStateItem } from "@/api";
import {
  BADGE_KINDS,
  badgeLabel,
  badgeLink,
  badgeTitle,
  CODE_LABELS,
  codeTone,
  eventContext,
  eventLinks,
  EVENT_TARGETS,
  noErrors,
  stateKindLabel,
  stateLink,
} from "./errors";
import { listEnum } from "./listMeta";

// The server's contract (`api/listMeta.json`): every value it may send has a label and a link.
const STATE_CODES = (listEnum("errors/state", "code") ?? []) as ErrorStateItem["code"][];
const STATE_KINDS = (listEnum("errors/state", "kind") ?? []) as ErrorStateItem["kind"][];

const state = (kind: ErrorStateItem["kind"]): ErrorStateItem => ({
  kind,
  scope: "space",
  key: kind === "runner" ? "r-uuid" : `a-${kind}`,
  name: `a-${kind}`,
  code: "plan_failed",
  message: "boom",
  since: null,
  tags: [],
});

const event = (over: Partial<ErrorEventItem>): ErrorEventItem => ({
  kind: "run",
  id: "e1",
  at: "2026-01-10T00:00:00Z",
  scope: "space",
  status: "failed",
  subject: "target",
  code: null,
  message: null,
  run_id: null,
  ...over,
});

describe("errors", () => {
  it("label every state code, an expired runner token as broken", () => {
    expect(STATE_CODES.map((c) => CODE_LABELS[c])).toEqual([
      "fails to plan",
      "service deleted",
      "trigger problems",
      "offline",
      "token expired",
      "breaks a pack rule",
      "protocol refused",
      "check failed",
      "memory conflict",
    ]);
    expect(codeTone("token_expired")).toBe("error");
    expect(codeTone("protocol_refused")).toBe("error");
    expect(codeTone("pack_rule")).toBe("error");
    expect(codeTone("offline")).toBe("partial");
    expect(codeTone("check_failed")).toBe("partial");
    expect(codeTone("memory_conflict")).toBe("error");
  });

  it("name each state kind in words", () => {
    expect(stateKindLabel("agent_memory")).toBe("agent memory");
    expect(stateKindLabel("api_call")).toBe("api call");
    expect(stateKindLabel("agent")).toBe("agent");
  });

  it("link each broken object to its own page", () => {
    expect(STATE_KINDS.map((k) => stateLink(state(k)))).toEqual([
      { name: "endpoint-detail", params: { slug: "a-endpoint" } },
      { name: "command-detail", params: { slug: "a-command" } },
      { name: "agent-detail", params: { slug: "a-agent" } },
      { name: "instance-edit", params: { slug: "a-instance" } },
      { name: "hook-detail", params: { slug: "a-hook" } },
      { name: "schedule-detail", params: { slug: "a-schedule" } },
      { name: "runners" },
      { name: "script-detail", params: { slug: "a-script" } },
      { name: "service-detail", params: { slug: "a-service" } },
      { name: "api-call-detail", params: { slug: "a-api_call" } },
      { name: "skill-edit", params: { slug: "a-skill" } },
      { name: "agent-detail", params: { slug: "a-agent_memory" }, hash: "#memory" },
    ]);
  });

  it("link a run to itself, a firing to its schedule and a delivery to its hook, and each to its run", () => {
    const run = { to: { name: "run-detail", params: { id: "r1" } }, label: "run" };
    expect(eventLinks(event({ run_id: "r1" }))).toEqual([run]);
    expect(eventLinks(event({ kind: "firing", subject: "nightly" }))).toEqual([{ to: { name: "schedule-detail", params: { slug: "nightly" } }, label: "schedule" }]);
    expect(eventLinks(event({ kind: "delivery", subject: "gh", run_id: "r1" }))).toEqual([
      { to: { name: "hook-detail", params: { slug: "gh" } }, label: "hook" },
      run,
    ]);
  });

  it("describe where an event came from", () => {
    expect(eventContext(event({ target_kind: "script", endpoint_slug: "ep", tool_name: "t", channel: "mcp" }))).toBe("script · ep · t · mcp");
    expect(eventContext(event({ channel: "test" }))).toBe("test");
    expect(eventContext(event({ kind: "delivery", event_type: "issues" }))).toBe("issues");
    expect(eventContext(event({ kind: "firing" }))).toBe("");
  });

  it("start every badge kind at zero; the target facet leaves out the kinds that never fail an event", () => {
    expect(noErrors()).toEqual({ kinds: Object.fromEntries(BADGE_KINDS.map((k) => [k, { state: 0, events: 0 }])), state: 0, events: 0 });
    expect(BADGE_KINDS.filter((k) => !EVENT_TARGETS.includes(k))).toEqual(["instance", "runner", "service", "api_call", "skill"]);
    // From the contract's enum, in its order.
    expect(EVENT_TARGETS).toEqual(["endpoint", "script", "command", "agent", "hook", "schedule"]);
  });

  it("link a badge to what is broken of its kind, or to its failures when nothing is", () => {
    expect(badgeLink("endpoint", { state: 1, events: 2 })).toEqual({ path: "/errors/state", query: { target: "endpoint" } });
    expect(badgeLink("runner", { state: 1, events: 0 })).toEqual({ path: "/errors/state", query: { target: "runner" } });
    // The agents badge counts memory conflicts (kind `agent_memory`) too: `target` lists them.
    expect(badgeLink("agent", { state: 1, events: 0 })).toEqual({ path: "/errors/state", query: { target: "agent" } });
    expect(badgeLink("script", { state: 0, events: 2 })).toEqual({ path: "/errors/events", query: { target: "script" } });
    expect(badgeLabel(3, "endpoints")).toBe("3 errors in endpoints");
    expect(badgeTitle({ state: 1, events: 2 })).toBe("1 broken, 2 failed");
  });
});
