// @vitest-environment jsdom
import { flushPromises, mount } from "@vue/test-utils";
import { createPinia } from "pinia";
import { createMemoryHistory, createRouter } from "vue-router";
import { afterEach, describe, expect, it, vi } from "vitest";
import { errorsApi, expiringApi } from "@/api";
import type { ErrorCounts, ExpiringItem, ExpiryReport } from "@/api";
import NavSidebar from "./NavSidebar.vue";

const item = (kind: ExpiringItem["kind"], bucket: ExpiringItem["bucket"]): ExpiringItem => ({
  kind,
  id: `${kind}-${bucket}`,
  name: kind,
  scope: "personal",
  expires_at: "2026-01-20T00:00:00Z",
  bucket,
});

const emptyReport: ExpiryReport = { now: "2026-01-10T00:00:00Z", counts: { expired: 0, week: 0, month: 0 }, badge: { week: 0, month: 0 }, items: [] };

async function mountNav(report: ExpiryReport, counts: ErrorCounts = { state: 0, events: 0 }) {
  vi.spyOn(expiringApi, "get").mockResolvedValue(report);
  vi.spyOn(errorsApi, "count").mockResolvedValue(counts);
  const router = createRouter({ history: createMemoryHistory(), routes: [{ path: "/:any(.*)", component: { template: "<div />" } }] });
  const w = mount(NavSidebar, { global: { plugins: [router, createPinia()] } });
  await flushPromises();
  return w;
}

async function badges(report: ExpiryReport): Promise<string[]> {
  const w = await mountNav(report);
  return w.find("a[href='/expiring']").findAll("span[title]").map((b) => b.text());
}

describe("NavSidebar's expiry badges", () => {
  afterEach(() => vi.restoreAllMocks());

  it("show the server's badge, not a sum of its counts", async () => {
    // An MCP client due within 30 days is counted, but the server leaves it out of `badge.month`.
    const report: ExpiryReport = {
      now: "2026-01-10T00:00:00Z",
      counts: { expired: 1, week: 1, month: 2 },
      badge: { week: 2, month: 3 },
      items: [item("runner", "expired"), item("service_token", "week"), item("service_token", "month"), item("mcp_client", "month")],
    };
    expect(await badges(report)).toEqual(["2 within 7 days", "3 within 30 days"]);
  });

  it("hide a badge at zero", async () => {
    const report: ExpiryReport = {
      now: "2026-01-10T00:00:00Z",
      counts: { expired: 0, week: 0, month: 1 },
      badge: { week: 0, month: 0 },
      items: [item("mcp_client", "month")],
    };
    expect(await badges(report)).toEqual([]);
  });
});

describe("NavSidebar's errors badge", () => {
  afterEach(() => vi.restoreAllMocks());

  it("shows state plus events from the count", async () => {
    const w = await mountNav(emptyReport, { state: 2, events: 3 });
    const badge = w.find("a[href='/errors']").findAll("span[title]");
    expect(badge.map((b) => b.text())).toEqual(["5 errors"]);
    expect(badge[0]!.attributes("title")).toBe("2 broken, 3 failed");
  });

  it("hides at zero", async () => {
    const w = await mountNav(emptyReport);
    expect(w.find("a[href='/errors']").exists()).toBe(true);
    expect(w.find("a[href='/errors']").findAll("span[title]")).toHaveLength(0);
  });

  it("stays active on either errors page", async () => {
    vi.spyOn(expiringApi, "get").mockResolvedValue(emptyReport);
    vi.spyOn(errorsApi, "count").mockResolvedValue({ state: 0, events: 0 });
    const stub = { template: "<div />" };
    const router = createRouter({
      history: createMemoryHistory(),
      routes: [
        {
          path: "/errors",
          component: { template: "<RouterView />" },
          children: [
            { path: "", redirect: { name: "errors-state" } },
            { path: "state", name: "errors-state", component: stub },
            { path: "events", name: "errors-events", component: stub },
          ],
        },
        { path: "/:any(.*)", component: stub },
      ],
    });
    await router.push("/errors/events");
    const w = mount(NavSidebar, { global: { plugins: [router, createPinia()] } });
    await flushPromises();
    expect(w.find("a[href='/errors']").classes()).toContain("!text-read");
    expect(w.find("a[href='/runs']").classes()).not.toContain("!text-read");
  });
});
