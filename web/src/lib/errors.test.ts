import { describe, expect, it } from "vitest";
import type { ErrorEventItem, ErrorStateItem } from "@/api";
import { CODE_LABELS, codeTone, eventContext, eventLinks, STATE_CODES, stateLink, STATE_KINDS } from "./errors";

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
    expect(STATE_CODES.map((c) => CODE_LABELS[c])).toEqual(["fails to plan", "service deleted", "trigger problems", "offline", "token expired"]);
    expect(codeTone("token_expired")).toBe("error");
    expect(codeTone("offline")).toBe("partial");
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
});
