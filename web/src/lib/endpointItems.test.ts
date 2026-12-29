import { describe, expect, it } from "vitest";
import { aliasKey, aliasTarget, hasItem, itemsAboveCeiling, reachableEndpoints, toggleItem } from "./endpointItems";

describe("endpoint items", () => {
  it("toggles an instance and a script independently, keeping order", () => {
    let items = toggleItem([], "instance", "crm", true);
    items = toggleItem(items, "script", "crm", true);
    expect(items).toEqual([{ instance: "crm" }, { script: "crm" }]);
    expect(hasItem(items, "instance", "crm")).toBe(true);
    items = toggleItem(items, "instance", "crm", false);
    expect(items).toEqual([{ script: "crm" }]);
    expect(hasItem(items, "instance", "crm")).toBe(false);
  });

  it("does not list an item twice", () => {
    const items = toggleItem([{ instance: "crm" }], "instance", "crm", true);
    expect(items).toEqual([{ instance: "crm" }]);
  });
});

describe("alias keys", () => {
  it("round-trip a method and a script target", () => {
    const method = { method: { instance: "crm", method: "list-things" } };
    expect(aliasTarget(aliasKey(method))).toEqual(method);
    expect(aliasTarget(aliasKey({ script: "s" }))).toEqual({ script: "s" });
  });

  it("refuse a malformed key", () => {
    expect(aliasTarget("method:crm")).toBeNull();
    expect(aliasTarget("nope:x")).toBeNull();
  });
});

describe("nested endpoints", () => {
  it("toggle like any other item", () => {
    const items = toggleItem([{ instance: "crm" }], "endpoint", "b", true);
    expect(items).toEqual([{ instance: "crm" }, { endpoint: "b" }]);
    expect(hasItem(items, "endpoint", "b")).toBe(true);
    expect(hasItem(items, "script", "b")).toBe(false);
  });

  it("alias a nested tool by its name there", () => {
    const target = { endpoint_tool: { endpoint: "b", tool: "fetch" } };
    expect(aliasKey(target)).toBe("endpoint_tool:b:fetch");
    expect(aliasTarget(aliasKey(target))).toEqual(target);
  });

  it("reach the own scope, and the space from a personal one — never itself", () => {
    const all = [
      { slug: "a", scope: "space" as const },
      { slug: "mine", scope: "personal" as const },
    ];
    expect(reachableEndpoints(all, "space").map((e) => e.slug)).toEqual(["a"]);
    expect(reachableEndpoints(all, "personal").map((e) => e.slug)).toEqual(["a", "mine"]);
    expect(reachableEndpoints(all, "personal", "mine").map((e) => e.slug)).toEqual(["a"]);
  });
});

describe("command items and aliases", () => {
  it("toggle and round-trip like the rest", () => {
    const items = toggleItem([{ script: "s" }], "command", "dig", true);
    expect(items).toEqual([{ script: "s" }, { command: "dig" }]);
    expect(hasItem(items, "command", "dig")).toBe(true);
    expect(hasItem(items, "script", "dig")).toBe(false);
    expect(aliasTarget(aliasKey({ command: "dig" }))).toEqual({ command: "dig" });
  });
});

describe("itemsAboveCeiling", () => {
  const defs = {
    scripts: [{ slug: "w" }, { slug: "r", access: "read" as const }],
    commands: [{ slug: "dig", access: "read" as const }, { slug: "deploy", access: "write" as const }],
  };
  const items = [{ script: "w" }, { script: "r" }, { command: "dig" }, { command: "deploy" }, { instance: "crm" }];

  it("names the listed write scripts and commands under a read ceiling", () => {
    expect(itemsAboveCeiling(items, "read", defs)).toEqual(["script w", "command deploy"]);
  });

  it("names nothing under a write ceiling or when nothing write is listed", () => {
    expect(itemsAboveCeiling(items, "write", defs)).toEqual([]);
    expect(itemsAboveCeiling([{ script: "r" }, { command: "dig" }], "read", defs)).toEqual([]);
  });
});
