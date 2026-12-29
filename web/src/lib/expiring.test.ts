import { describe, expect, it } from "vitest";
import type { ExpiringItem } from "@/api";
import { badgeCounts, canRevoke, itemTone, relativeExpiry, renewLinks, rowHighlight } from "./expiring";

const item = (over: Partial<ExpiringItem>): ExpiringItem => ({
  kind: "service_token",
  id: "t1",
  name: "ci",
  scope: "personal",
  expires_at: "2026-01-10T00:00:00Z",
  bucket: "week",
  ...over,
});

describe("expiry badges", () => {
  it("count what already expired in both, everything listed in the 30-day one", () => {
    expect(badgeCounts({ expired: 1, week: 2, month: 4 })).toEqual({ week: 3, month: 7 });
    expect(badgeCounts({ expired: 0, week: 0, month: 0 })).toEqual({ week: 0, month: 0 });
  });
});

describe("relative expiry", () => {
  const now = "2026-01-10T12:00:00Z";
  it("says how far ahead, in the largest sensible unit", () => {
    expect(relativeExpiry("2026-01-10T12:00:30Z", now)).toBe("in under a minute");
    expect(relativeExpiry("2026-01-10T12:01:00Z", now)).toBe("in 1 minute");
    expect(relativeExpiry("2026-01-10T17:30:00Z", now)).toBe("in 5 hours");
    expect(relativeExpiry("2026-01-11T12:00:00Z", now)).toBe("in 24 hours");
    expect(relativeExpiry("2026-01-13T13:00:00Z", now)).toBe("in 3 days");
  });

  it("says how long ago it expired", () => {
    expect(relativeExpiry(now, now)).toBe("expired just now");
    expect(relativeExpiry("2026-01-10T10:00:00Z", now)).toBe("expired 2 hours ago");
    expect(relativeExpiry("2026-01-08T11:00:00Z", now)).toBe("expired 2 days ago");
    expect(relativeExpiry("nonsense", now)).toBe("");
  });
});

describe("expiry tone", () => {
  it("highlights by bucket", () => {
    expect(itemTone(item({ bucket: "expired" }))).toBe("error");
    expect(itemTone(item({ bucket: "week" }))).toBe("budget");
    expect(itemTone(item({ bucket: "month" }))).toBe("partial");
    expect(rowHighlight(item({ bucket: "expired" }))).toBe("bg-error/5");
    expect(rowHighlight(item({ bucket: "month" }))).toBe("");
  });

  it("keeps an MCP client's routine 30-day connection calm, but not one about to lapse", () => {
    expect(itemTone(item({ kind: "mcp_client", bucket: "month" }))).toBe("neutral");
    expect(itemTone(item({ kind: "mcp_client", bucket: "week" }))).toBe("budget");
  });
});

describe("expiry actions", () => {
  it("links each kind to its own page", () => {
    expect(renewLinks(item({}))[0]?.to).toEqual({ name: "tokens" });
    expect(renewLinks(item({ kind: "runner" }))[0]?.to).toEqual({ name: "runners" });
    expect(renewLinks(item({ kind: "mcp_client" }))[0]?.to).toEqual({ name: "mcp-clients" });
    const auth = renewLinks(item({ kind: "authorization", id: "crm", authorization_kind: "token", draft: false }));
    expect(auth).toEqual([{ to: { name: "authorization-edit", params: { slug: "crm" } }, label: "new credential" }]);
    const draft = renewLinks(item({ kind: "authorization", id: "crm", draft: true }));
    expect(draft.map((l) => l.label)).toEqual(["edit draft", "changes"]);
  });

  it("revokes nothing a draft or a grant-less client would need", () => {
    expect(canRevoke(item({}))).toBe(true);
    expect(canRevoke(item({ kind: "authorization", draft: false }))).toBe(true);
    expect(canRevoke(item({ kind: "authorization", draft: true }))).toBe(false);
    expect(canRevoke(item({ kind: "mcp_client" }))).toBe(false);
    expect(canRevoke(item({ kind: "mcp_client", grant_id: "g1" }))).toBe(true);
  });
});
