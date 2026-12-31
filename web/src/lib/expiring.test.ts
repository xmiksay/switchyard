import { describe, expect, it } from "vitest";
import type { ExpiringItem } from "@/api";
import { bucketAt, canRevoke, itemAt, itemTone, relativeExpiry, renewLinks, rowHighlight, rowKey } from "./expiring";

const item = (over: Partial<ExpiringItem>): ExpiringItem => ({
  kind: "service_token",
  id: "t1",
  name: "ci",
  scope: "personal",
  expires_at: "2026-01-10T00:00:00Z",
  bucket: "week",
  routine: false,
  ...over,
});

describe("relative expiry", () => {
  const now = Date.parse("2026-01-10T12:00:00Z");
  it("says how far ahead, in the largest sensible unit", () => {
    expect(relativeExpiry("2026-01-10T12:00:30Z", now)).toBe("in under a minute");
    expect(relativeExpiry("2026-01-10T12:01:00Z", now)).toBe("in 1 minute");
    expect(relativeExpiry("2026-01-10T17:30:00Z", now)).toBe("in 5 hours");
    expect(relativeExpiry("2026-01-11T12:00:00Z", now)).toBe("in 24 hours");
    expect(relativeExpiry("2026-01-13T13:00:00Z", now)).toBe("in 3 days");
  });

  it("says how long ago it expired", () => {
    expect(relativeExpiry("2026-01-10T12:00:00Z", now)).toBe("expired just now");
    expect(relativeExpiry("2026-01-10T10:00:00Z", now)).toBe("expired 2 hours ago");
    expect(relativeExpiry("2026-01-08T11:00:00Z", now)).toBe("expired 2 days ago");
    expect(relativeExpiry("nonsense", now)).toBe("");
  });
});

describe("expiry rows", () => {
  it("key an MCP client per grant, every other kind by its id", () => {
    const a = rowKey(item({ kind: "mcp_client", id: "c1", grant_id: "g1" }));
    const b = rowKey(item({ kind: "mcp_client", id: "c1", grant_id: "g2" }));
    expect(a).not.toBe(b);
    expect(rowKey(item({ kind: "mcp_client", id: "c1" }))).not.toBe(a);
    expect(rowKey(item({}))).not.toBe(rowKey(item({ kind: "runner" })));
  });

  it("bucket by the server's rule: at or before now expired, within 7 days week", () => {
    const now = Date.parse("2026-01-10T12:00:00Z");
    expect(bucketAt("2026-01-10T12:00:00Z", now)).toBe("expired");
    expect(bucketAt("2026-01-10T12:00:01Z", now)).toBe("week");
    expect(bucketAt("2026-01-17T12:00:00Z", now)).toBe("week");
    expect(bucketAt("2026-01-17T12:00:01Z", now)).toBe("month");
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

  it("keeps an item the server calls routine calm", () => {
    expect(itemTone(item({ kind: "mcp_client", bucket: "month", routine: true }))).toBe("neutral");
    expect(rowHighlight(item({ kind: "mcp_client", bucket: "month", routine: true }))).toBe("");
    expect(itemTone(item({ kind: "mcp_client", bucket: "week" }))).toBe("budget");
  });

  it("drops `routine` once the ticking clock moves the row out of the server's bucket", () => {
    const now = Date.parse("2026-01-10T12:00:00Z");
    const routine = item({ kind: "mcp_client", bucket: "month", routine: true, expires_at: "2026-01-20T12:00:00Z" });
    expect(itemAt(routine, now)).toMatchObject({ bucket: "month", routine: true });
    const later = itemAt(routine, Date.parse("2026-01-14T12:00:00Z"));
    expect(later).toMatchObject({ bucket: "week", routine: false });
    expect(itemTone(later)).toBe("budget");
  });
});

describe("expiry actions", () => {
  it("links each kind to its own page", () => {
    expect(renewLinks(item({}))[0]?.to).toEqual({ name: "tokens" });
    expect(renewLinks(item({ kind: "runner" }))[0]).toEqual({ to: { name: "runners" }, label: "reconnect or re-register" });
    expect(renewLinks(item({ kind: "runner", bucket: "expired" }))[0]?.label).toBe("re-register");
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
    expect(canRevoke(item({ kind: "mcp_client", grant_id: "g1" }))).toBe(true);
    expect(canRevoke(item({ kind: "mcp_client" }))).toBe(false);
  });
});
