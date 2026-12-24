import { describe, expect, it } from "vitest";
import { aliasKey, aliasTarget, hasItem, toggleItem } from "./endpointItems";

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
