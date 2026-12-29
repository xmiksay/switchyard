import { describe, expect, it } from "vitest";
import type { MeView } from "@/api";
import { canApprove, canDiscard, canTag, canWrite, canWriteCredentials, canWriteSpace, displayName } from "./scope";

function me(roles: MeView["roles"], id = "u1"): MeView {
  return { id, email: null, display_name: null, kind: "session", roles, perms: roles, login: "oidc", can_apply: false, k8s: false, personal_runners: true };
}

describe("canWrite", () => {
  it("lets an editor or admin write the space (as drafts), not an approver", () => {
    expect(canWrite(me(["member"]), { scope: "space" })).toBe(false);
    expect(canWrite(me(["member", "approver"]), { scope: "space" })).toBe(false);
    expect(canWrite(me(["member", "editor"]), { scope: "space" })).toBe(true);
    expect(canWrite(me(["member", "admin"]), { scope: "space" })).toBe(true);
    expect(canWriteSpace(me(["member", "editor"]))).toBe(true);
  });

  it("keeps space credentials admin-only", () => {
    expect(canWriteCredentials(me(["member", "editor"]), { scope: "space" })).toBe(false);
    expect(canWriteCredentials(me(["member", "admin"]), { scope: "space" })).toBe(true);
    expect(canWriteCredentials(me(["member"], "u1"), { scope: "personal", owner_id: "u1" })).toBe(true);
  });

  it("lets approver or admin decide, and editors discard", () => {
    expect(canApprove(me(["member", "editor"]))).toBe(false);
    expect(canApprove(me(["member", "approver"]))).toBe(true);
    expect(canDiscard(me(["member", "editor"]))).toBe(true);
    expect(canDiscard(me(["member"]))).toBe(false);
  });

  it("lets only the owner write a personal object, admin included in everyone else", () => {
    expect(canWrite(me(["member"], "u1"), { scope: "personal", owner_id: "u1" })).toBe(true);
    expect(canWrite(me(["member", "admin"], "u2"), { scope: "personal", owner_id: "u1" })).toBe(false);
  });

  it("refuses everything without a session", () => {
    expect(canWrite(null, { scope: "personal", owner_id: "u1" })).toBe(false);
    expect(canWriteSpace(null)).toBe(false);
  });
});

describe("displayName", () => {
  it("prefers email, then display name, then id", () => {
    expect(displayName({ ...me(["member"]), email: "a@x", display_name: "A" })).toBe("a@x");
    expect(displayName({ ...me(["member"]), display_name: "A" })).toBe("A");
    expect(displayName(me(["member"]))).toBe("u1");
  });
});

describe("canTag", () => {
  it("follows the kind's write rule in the space", () => {
    expect(canTag(me(["member"]), "script", { scope: "space" })).toBe(false);
    expect(canTag(me(["member", "editor"]), "script", { scope: "space" })).toBe(true);
    expect(canTag(me(["member", "editor"]), "authorization", { scope: "space" })).toBe(false);
    expect(canTag(me(["member", "admin"]), "authorization", { scope: "space" })).toBe(true);
    // Hooks and schedules carry no scope: they are space objects, an admin's.
    expect(canTag(me(["member", "editor"]), "hook", {})).toBe(false);
    expect(canTag(me(["member", "admin"]), "schedule", {})).toBe(true);
    expect(canTag(me(["member", "editor"]), "runner", { scope: "space" })).toBe(false);
  });

  it("lets only the owner tag a personal object", () => {
    expect(canTag(me(["member"], "u1"), "runner", { scope: "personal", owner_id: "u1" })).toBe(true);
    expect(canTag(me(["member", "admin"], "u2"), "script", { scope: "personal", owner_id: "u1" })).toBe(false);
    expect(canTag(null, "script", { scope: "personal", owner_id: "u1" })).toBe(false);
  });

  it("refuses a personal runner while personal runners are off", () => {
    const off = { ...me(["member"], "u1"), personal_runners: false };
    expect(canTag(off, "runner", { scope: "personal", owner_id: "u1" })).toBe(false);
    expect(canTag(off, "script", { scope: "personal", owner_id: "u1" })).toBe(true);
    expect(canTag({ ...me(["member", "admin"]), personal_runners: false }, "runner", { scope: "space" })).toBe(true);
  });

  it("keeps plugins and space variables admin's, personal variables the caller's", () => {
    expect(canTag(me(["member", "editor"]), "plugin", {})).toBe(false);
    expect(canTag(me(["member", "admin"]), "plugin", {})).toBe(true);
    expect(canTag(me(["member", "editor"]), "var", { scope: "space" })).toBe(false);
    expect(canTag(me(["member", "admin"]), "var", { scope: "space" })).toBe(true);
    expect(canTag(me(["member"]), "var", { scope: "personal" })).toBe(true);
    expect(canTag(null, "var", { scope: "personal" })).toBe(false);
  });
});
