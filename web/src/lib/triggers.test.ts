import { describe, expect, it } from "vitest";
import type { HmacVerify, MeView } from "@/api";
import { canManageTrigger, cronShapeProblem, defaultVerify, signedPreview, verifyProblems } from "./triggers";

function me(roles: MeView["roles"], id = "u1"): MeView {
  return { id, email: null, display_name: null, kind: "session", roles, perms: roles, login: "oidc" };
}

describe("verifyProblems", () => {
  it("accepts the GitHub-style default", () => {
    expect(verifyProblems(defaultVerify("hmac"))).toEqual([]);
    expect(verifyProblems(defaultVerify("token"))).toEqual([]);
  });

  it("refuses keeping the signature header in the allowlist", () => {
    const v = { ...defaultVerify("hmac"), headers: ["X-Hub-Signature-256"] };
    expect(verifyProblems(v)[0]).toContain("may not be kept");
    const t = { ...defaultVerify("token"), headers: ["x-gitlab-token"] };
    expect(verifyProblems(t)).toHaveLength(1);
  });

  it("checks the signed timestamp template and window", () => {
    const base = defaultVerify("hmac") as HmacVerify;
    const ts = (signed: string, window_secs = 300): HmacVerify => ({
      ...base,
      timestamp: { header: "x-ts", window_secs, signed },
    });
    expect(verifyProblems(ts("v0:{timestamp}:{body}"))).toEqual([]);
    expect(verifyProblems(ts("v0:{secret}:{body}"))).toHaveLength(1);
    expect(verifyProblems(ts("v0:{timestamp}"))).toHaveLength(1);
    expect(verifyProblems(ts("v0:{timestamp}:{body}", 7200))).toHaveLength(1);
  });
});

describe("signedPreview", () => {
  it("shows what is signed", () => {
    const base = defaultVerify("hmac") as HmacVerify;
    expect(signedPreview(base)).toBe("x-hub-signature-256: sha256=hex(hmac-sha256(secret, <raw body>))");
    const slack = { ...base, timestamp: { header: "x-ts", window_secs: 300, signed: "v0:{timestamp}:{body}" } };
    expect(signedPreview(slack)).toContain("v0:<timestamp>:<raw body>");
  });
});

describe("cron and rights", () => {
  it("wants five fields", () => {
    expect(cronShapeProblem("*/5 * * * *")).toBeNull();
    expect(cronShapeProblem("0 */5 * * * *")).toContain("6");
  });

  it("leaves space triggers to admin and personal ones to their owner", () => {
    expect(canManageTrigger(me(["member", "editor", "approver"]), { scope: "space" })).toBe(false);
    expect(canManageTrigger(me(["member", "admin"]), { scope: "space" })).toBe(true);
    expect(canManageTrigger(me(["member"], "u1"), { scope: "personal", owner_id: "u1" })).toBe(true);
    expect(canManageTrigger(me(["member", "admin"], "u2"), { scope: "personal", owner_id: "u1" })).toBe(false);
  });
});
