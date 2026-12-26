import { describe, expect, it } from "vitest";
import type { MeView } from "@/api";
import { canApprove, canDiscard, canWrite, canWriteCredentials, canWriteSpace, displayName } from "./scope";

function me(roles: MeView["roles"], id = "u1"): MeView {
  return { id, email: null, display_name: null, kind: "session", roles, perms: roles, login: "oidc", can_apply: false, k8s: false };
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
