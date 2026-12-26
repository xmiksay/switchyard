import { describe, expect, it } from "vitest";
import type { ChangeEntry } from "@/api";
import { objectRoute, runnerLabel, splitEntries, toolsDelta } from "./changes";

function entry(slug: string, change: ChangeEntry["change"]): ChangeEntry {
  return {
    kind: "script",
    slug,
    version_id: slug,
    approved_version_id: null,
    hash: "h",
    change,
    author: null,
    updated_at: "",
  };
}

describe("splitEntries", () => {
  it("collapses the cascade's re-pinned versions", () => {
    const { changed, repinned } = splitEntries([entry("a", "modified"), entry("b", "repinned"), entry("c", "created")]);
    expect(changed.map((e) => e.slug)).toEqual(["a", "c"]);
    expect(repinned.map((e) => e.slug)).toEqual(["b"]);
  });
});

describe("toolsDelta", () => {
  it("names gained and lost tools", () => {
    expect(toolsDelta(["a", "b"], ["b", "c"])).toEqual({ added: ["c"], removed: ["a"] });
    expect(toolsDelta(null, ["x"])).toEqual({ added: ["x"], removed: [] });
  });
});

describe("objectRoute", () => {
  it("routes every kind", () => {
    expect(objectRoute("service", "crm")).toBe("/services/crm");
    expect(objectRoute("external_app", "idp")).toBe("/external-apps/idp/edit");
  });
});

describe("commands on the approval screen", () => {
  it("are flagged as a process on a runner and routed to their page", () => {
    expect(runnerLabel({ kind: "command", pending: { runner: { labels: ["linux"] } } })).toBe(
      "runs a process on a runner with labels linux",
    );
    expect(runnerLabel({ kind: "command", pending: { runner: { labels: [] } } })).toBe("runs a process on any space runner");
    expect(runnerLabel({ kind: "command", pending: { runner: { labels: [], image: "busybox:1.36" } } })).toBe(
      "runs a process in a k8s Job of image busybox:1.36",
    );
    expect(runnerLabel({ kind: "agent", pending: { runner: { labels: [], image: "agents:1" } } })).toBe(
      "runs an agent in a k8s Job of image agents:1",
    );
    expect(runnerLabel({ kind: "agent", pending: { runner: { labels: ["linux"] } } })).toBeNull();
    expect(runnerLabel({ kind: "script", pending: {} })).toBeNull();
    expect(objectRoute("agent", "triage")).toBe("/agents/triage");
    expect(objectRoute("skill", "sql")).toBe("/skills/sql/edit");
    expect(objectRoute("command", "dig")).toBe("/commands/dig");
  });
});
