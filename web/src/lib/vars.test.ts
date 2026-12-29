import { describe, expect, it } from "vitest";
import type { MeView } from "@/api";
import { varPath } from "@/api/vars";
import { mayWriteVar, updatedByLabel, varTagKey } from "./vars";

function me(roles: MeView["roles"], id = "11111111-2222-3333-4444-555555555555"): MeView {
  return { id, email: null, display_name: null, kind: "session", roles, perms: roles, login: "oidc", can_apply: false, k8s: false, personal_runners: true };
}

describe("varPath", () => {
  it("encodes the name and names the scope", () => {
    expect(varPath("GITHUB_TOKEN", "space")).toBe("/api/vars/GITHUB_TOKEN?scope=space");
    expect(varPath("A/B?c", "personal")).toBe("/api/vars/A%2FB%3Fc?scope=personal");
  });
});

describe("mayWriteVar", () => {
  it("leaves space variables to admin", () => {
    expect(mayWriteVar(me(["member", "admin"]), { scope: "space" })).toBe(true);
    expect(mayWriteVar(me(["member", "editor", "approver"]), { scope: "space" })).toBe(false);
  });
  it("lets the caller write their own personal ones", () => {
    expect(mayWriteVar(me(["member"]), { scope: "personal" })).toBe(true);
  });
  it("offers nothing without a session", () => {
    expect(mayWriteVar(null, { scope: "personal" })).toBe(false);
  });
});

describe("updatedByLabel", () => {
  it("says you, a short id, or a dash", () => {
    const m = me(["member"]);
    expect(updatedByLabel(m, { updated_by: m.id })).toBe("you");
    expect(updatedByLabel(m, { updated_by: "abcdef01-0000-0000-0000-000000000000" })).toBe("abcdef01");
    expect(updatedByLabel(m, {})).toBe("—");
    expect(updatedByLabel(null, { updated_by: m.id })).toBe("11111111");
  });
});

describe("varTagKey", () => {
  it("prefixes the name with its scope", () => {
    expect(varTagKey({ scope: "space", name: "GITHUB_TOKEN" })).toBe("space:GITHUB_TOKEN");
    expect(varTagKey({ scope: "personal", name: "X" })).toBe("personal:X");
  });
});
