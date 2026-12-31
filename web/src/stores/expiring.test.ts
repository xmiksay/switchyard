import { held } from "@/test/held";
import { createPinia, setActivePinia } from "pinia";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { authorizationsApi, expiringApi, grantsApi, runnersApi, servicesApi, tagsApi, tokensApi } from "@/api";
import type { AuthorizationView, ExpiringItem, ExpiryReport, ServiceView, Tag } from "@/api";
import { refreshOnReturn, resetFreshness } from "@/lib/freshness";
import { useAuthorizationsStore } from "./authorizations";
import { useExpiringStore } from "./expiring";
import { useServicesStore } from "./services";
import { useTokensStore } from "./tokens";
import { useTagsStore } from "./tags";

const settle = () => new Promise((r) => setTimeout(r, 0));

const report = (badge: ExpiryReport["badge"], counts: ExpiryReport["counts"] = { expired: 0, week: 0, month: 0 }): ExpiryReport => ({
  now: "2026-01-10T00:00:00Z",
  counts,
  badge,
  items: [],
});
const item = (over: Partial<ExpiringItem>): ExpiringItem => ({
  kind: "service_token",
  id: "t1",
  name: "ci",
  scope: "personal",
  expires_at: "2026-01-11T00:00:00Z",
  bucket: "week",
  routine: false,
  ...over,
});

describe("expiring store", () => {
  beforeEach(() => {
    resetFreshness();
    setActivePinia(createPinia());
  });
  afterEach(() => vi.restoreAllMocks());

  it("feeds the badges and refreshes on a write and on the tab's return", async () => {
    const get = vi
      .spyOn(expiringApi, "get")
      .mockResolvedValueOnce(report({ week: 2, month: 4 }))
      .mockResolvedValue(report({ week: 1, month: 3 }));
    vi.spyOn(tokensApi, "revoke").mockResolvedValue(undefined);
    const store = useExpiringStore();
    expect(store.badges).toEqual({ week: 0, month: 0 });
    await held(() => store.fetch());
    expect(store.badges).toEqual({ week: 2, month: 4 });

    await store.revoke(item({}));
    await settle();
    expect(tokensApi.revoke).toHaveBeenCalledWith("t1");
    expect(get).toHaveBeenCalledTimes(2);
    expect(store.badges).toEqual({ week: 1, month: 3 });

    const later = Date.now() + 60_000;
    vi.spyOn(Date, "now").mockReturnValue(later);
    refreshOnReturn(later);
    await settle();
    expect(get).toHaveBeenCalledTimes(3);
  });

  it("shows the server's badge as is, not a sum of its counts", async () => {
    // An MCP client in `month` is counted but left out of the 30-day badge by the server.
    vi.spyOn(expiringApi, "get").mockResolvedValue(report({ week: 1, month: 2 }, { expired: 0, week: 1, month: 2 }));
    const store = useExpiringStore();
    await held(() => store.fetch());
    expect(store.badges).toEqual({ week: 1, month: 2 });
  });

  it("records when the report arrived", async () => {
    vi.spyOn(expiringApi, "get").mockResolvedValue(report({ week: 0, month: 0 }));
    vi.spyOn(Date, "now").mockReturnValue(1_000);
    const store = useExpiringStore();
    await held(() => store.fetch());
    expect(store.receivedAt).toBe(1_000);
  });

  it("revokes each kind through its own route", async () => {
    vi.spyOn(expiringApi, "get").mockResolvedValue(report({ week: 0, month: 0 }));
    vi.spyOn(tokensApi, "revoke").mockResolvedValue(undefined);
    vi.spyOn(authorizationsApi, "revoke").mockResolvedValue({} as AuthorizationView);
    vi.spyOn(runnersApi, "revoke").mockResolvedValue(undefined);
    vi.spyOn(grantsApi, "revoke").mockResolvedValue(undefined);
    const store = useExpiringStore();

    await store.revoke(item({ kind: "space_token", id: "s1", scope: "space" }));
    await store.revoke(item({ kind: "authorization", id: "crm", draft: false }));
    await store.revoke(item({ kind: "runner", id: "r1" }));
    await store.revoke(item({ kind: "mcp_client", id: "c1", grant_id: "g1" }));
    expect(tokensApi.revoke).toHaveBeenCalledWith("s1");
    expect(authorizationsApi.revoke).toHaveBeenCalledWith("crm");
    expect(runnersApi.revoke).toHaveBeenCalledWith("r1");
    expect(grantsApi.revoke).toHaveBeenCalledWith("g1");
  });

  it("revokes an authorization through its store, which takes the server's answer", async () => {
    vi.spyOn(expiringApi, "get").mockResolvedValue(report({ week: 0, month: 0 }));
    const live = { slug: "crm", scope: "personal", status: "active" } as unknown as AuthorizationView;
    const revoked = { ...live, status: "revoked" } as unknown as AuthorizationView;
    // The refresh the revoke triggers stays in flight: the list shows the revoke's own answer.
    vi.spyOn(authorizationsApi, "list").mockResolvedValueOnce([live]).mockReturnValue(new Promise(() => {}));
    vi.spyOn(authorizationsApi, "revoke").mockResolvedValue(revoked);
    const authorizations = useAuthorizationsStore();
    await held(() => authorizations.fetchList());

    await useExpiringStore().revoke(item({ kind: "authorization", id: "crm", draft: false }));
    expect(authorizations.items).toEqual([revoked]);
  });

  it("re-reads only after a write that may move it", async () => {
    const get = vi.spyOn(expiringApi, "get").mockResolvedValue(report({ week: 0, month: 0 }));
    const service = { slug: "crm", scope: "space" } as unknown as ServiceView;
    vi.spyOn(servicesApi, "create").mockResolvedValue(service);
    vi.spyOn(tagsApi, "create").mockResolvedValue({ slug: "t" } as unknown as Tag);
    vi.spyOn(tokensApi, "revoke").mockResolvedValue(undefined);
    await held(() => useExpiringStore().fetch());
    expect(get).toHaveBeenCalledTimes(1);

    await useServicesStore().create("crm", { scope: "space" } as never);
    await useTagsStore().create("t", { name: "t" } as never);
    await settle();
    expect(get).toHaveBeenCalledTimes(1);

    // Save-and-apply may approve an authorization draft in the same change set.
    await useServicesStore().create("crm", { scope: "space" } as never, { apply: true });
    await settle();
    expect(get).toHaveBeenCalledTimes(2);

    await useTokensStore().revoke("t1");
    await settle();
    expect(get).toHaveBeenCalledTimes(3);
  });
});
