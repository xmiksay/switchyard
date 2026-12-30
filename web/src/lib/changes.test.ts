import { describe, expect, it } from "vitest";
import type { ChangeEntry, ChangeSetView } from "@/api";
import { accessChange, changeSetFacets, objectRoute, runnerLabel, splitEntries, toolsDelta } from "./changes";
import { facetViews } from "./listFilter";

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

describe("accessChange", () => {
  const script = (approved: unknown, pending: unknown) => ({ kind: "script" as const, approved, pending });

  it("reads an absent access as write", () => {
    expect(accessChange(script({ source: "" }, { source: "", access: "read" }))).toEqual({ from: "write", to: "read" });
    expect(accessChange(script({ access: "read" }, { source: "" }))).toEqual({ from: "read", to: "write" });
  });

  it("is silent when the access did not change", () => {
    expect(accessChange(script({ source: "a" }, { source: "b" }))).toBeNull();
    expect(accessChange(script({ access: "read" }, { access: "read" }))).toBeNull();
  });

  it("names a new object only when it claims read", () => {
    expect(accessChange({ kind: "command", approved: null, pending: { access: "read" } })).toEqual({ from: null, to: "read" });
    expect(accessChange({ kind: "command", approved: null, pending: {} })).toBeNull();
  });

  it("ignores deletions and other kinds", () => {
    expect(accessChange(script({ access: "read" }, null))).toBeNull();
    expect(accessChange({ kind: "endpoint", approved: {}, pending: { access: "read" } })).toBeNull();
    expect(accessChange({ kind: "agent", approved: {}, pending: { access: "read" } })).toBeNull();
  });
});

describe("changeSetFacets", () => {
  const sets: ChangeSetView[] = [
    {
      set_hash: "1",
      entries: [
        { ...entry("crm", "modified"), kind: "service", author: "u1" },
        { ...entry("crm-obo", "repinned"), kind: "instance", author: "u1" },
      ],
    },
    { set_hash: "2", entries: [{ ...entry("gh", "created"), author: null, plugin: { slug: "github", version: "1.2.0" } }] },
  ];
  const facets = changeSetFacets((id) => `user ${id}`);
  const options = (key: string) => facetViews(facets, sets, { q: "", selected: {}, tagMode: "any" }).find((f) => f.key === key)!.options.map((o) => o.label);

  it("offers every object kind and change, and the shown sets' authors and plugins", () => {
    expect(options("kind")).toContain("external_app");
    expect(options("change")).toEqual(["created", "modified", "deleted", "repinned"]);
    expect(options("author")).toEqual(["none", "user u1"]);
    expect(options("plugin")).toEqual(["github", "none"]);
  });
});
