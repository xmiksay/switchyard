// @vitest-environment jsdom
import { flushPromises, mount } from "@vue/test-utils";
import { createPinia } from "pinia";
import { createMemoryHistory, createRouter } from "vue-router";
import { afterEach, describe, expect, it, vi } from "vitest";
import { agentMemoryApi, errorsApi, expiringApi } from "@/api";
import type { ErrorCounts, ExpiringItem, ExpiryReport, MemoryUnread } from "@/api";
import { errorCounts } from "@/test/errorCounts";
import NavSidebar from "./NavSidebar.vue";

const item = (kind: ExpiringItem["kind"], bucket: ExpiringItem["bucket"], routine = false): ExpiringItem => ({
  kind,
  id: `${kind}-${bucket}`,
  name: kind,
  scope: "personal",
  expires_at: "2026-01-20T00:00:00Z",
  bucket,
  routine,
});

const emptyReport: ExpiryReport = { now: "2026-01-10T00:00:00Z", counts: { expired: 0, week: 0, month: 0 }, badge: { week: 0, month: 0 }, items: [] };

const noUnread: MemoryUnread = { total: 0, conflicts: 0, agents: [] };

async function mountNav(report: ExpiryReport, counts: ErrorCounts = errorCounts(), unread: MemoryUnread = noUnread) {
  vi.spyOn(agentMemoryApi, "unread").mockResolvedValue(unread);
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
      items: [item("runner", "expired"), item("service_token", "week"), item("service_token", "month"), item("mcp_client", "month", true)],
    };
    expect(await badges(report)).toEqual(["2 within 7 days", "3 within 30 days"]);
  });

  it("hide a badge at zero", async () => {
    const report: ExpiryReport = {
      now: "2026-01-10T00:00:00Z",
      counts: { expired: 0, week: 0, month: 1 },
      badge: { week: 0, month: 0 },
      items: [item("mcp_client", "month", true)],
    };
    expect(await badges(report)).toEqual([]);
  });
});

describe("NavSidebar's errors badges", () => {
  afterEach(() => vi.restoreAllMocks());

  it("the Errors item shows the total of state and events", async () => {
    const w = await mountNav(emptyReport, errorCounts(2, 3));
    const badge = w.find("a[href='/errors']").findAll("span[title]");
    expect(badge.map((b) => b.text())).toEqual(["5 errors"]);
    expect(badge[0]!.attributes("title")).toBe("2 broken, 3 failed");
  });

  it("each section shows its kind's state plus events, linked to the filtered Errors page", async () => {
    const counts = errorCounts(6, 6, {
      endpoint: { state: 1, events: 2 },
      script: { state: 0, events: 4 },
      instance: { state: 1, events: 0 },
      runner: { state: 1, events: 0 },
      service: { state: 1, events: 0 },
      api_call: { state: 1, events: 0 },
      skill: { state: 1, events: 0 },
    });
    const w = await mountNav(emptyReport, counts);
    const badges = w.findAll("a[title]").map((a) => [a.attributes("href"), a.text(), a.attributes("title")]);
    expect(badges).toEqual([
      ["/errors/state?target=service", "1", "1 broken, 0 failed"],
      ["/errors/state?target=instance", "1", "1 broken, 0 failed"],
      ["/errors/state?target=api_call", "1", "1 broken, 0 failed"],
      ["/errors/events?target=script", "4", "0 broken, 4 failed"],
      ["/errors/state?target=skill", "1", "1 broken, 0 failed"],
      ["/errors/state?target=endpoint", "3", "1 broken, 2 failed"],
      ["/errors/state?target=runner", "1", "1 broken, 0 failed"],
    ]);
    // The badge is a sibling of the section's own link, so the label still opens the section.
    expect(w.find("a[href='/endpoints']").find("a").exists()).toBe(false);
    expect(w.find("a[href='/endpoints']").text()).toBe("endpoints");
  });

  it("names each badge link by its count and section, for a screen reader", async () => {
    const w = await mountNav(emptyReport, errorCounts(1, 4, { script: { state: 0, events: 4 }, runner: { state: 1, events: 0 } }));
    expect(w.findAll("a[title]").map((a) => a.attributes("aria-label"))).toEqual(["4 errors in scripts", "1 errors in runners"]);
  });

  it("hides a section's badge at zero, and shows none on sections without a kind", async () => {
    const w = await mountNav(emptyReport, errorCounts(0, 1, { hook: { state: 0, events: 1 } }));
    expect(w.findAll("a[title]").map((a) => a.attributes("href"))).toEqual(["/errors/events?target=hook"]);
  });

  it("a badge's click opens the filtered Errors page, not the section", async () => {
    vi.spyOn(agentMemoryApi, "unread").mockResolvedValue(noUnread);
    vi.spyOn(expiringApi, "get").mockResolvedValue(emptyReport);
    vi.spyOn(errorsApi, "count").mockResolvedValue(errorCounts(0, 2, { agent: { state: 0, events: 2 } }));
    const router = createRouter({ history: createMemoryHistory(), routes: [{ path: "/:any(.*)", component: { template: "<div />" } }] });
    await router.push("/");
    const w = mount(NavSidebar, { global: { plugins: [router, createPinia()] } });
    await flushPromises();
    await w.find("a[href='/errors/events?target=agent']").trigger("click");
    await flushPromises();
    expect(router.currentRoute.value.fullPath).toBe("/errors/events?target=agent");
  });

  it("hides at zero", async () => {
    const w = await mountNav(emptyReport);
    expect(w.find("a[href='/errors']").exists()).toBe(true);
    expect(w.find("a[href='/errors']").findAll("span[title]")).toHaveLength(0);
  });

  it("stays active on either errors page", async () => {
    vi.spyOn(agentMemoryApi, "unread").mockResolvedValue(noUnread);
    vi.spyOn(expiringApi, "get").mockResolvedValue(emptyReport);
    vi.spyOn(errorsApi, "count").mockResolvedValue(errorCounts());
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

describe("NavSidebar's memory badge", () => {
  afterEach(() => vi.restoreAllMocks());

  it("shows the unread memory changes and conflicts on the agents row, beside its errors badge, linked to the Memory page", async () => {
    const unread: MemoryUnread = { total: 3, conflicts: 1, agents: [{ slug: "rev", scope: "space", unread: 3, conflicts: 1 }] };
    const w = await mountNav(emptyReport, errorCounts(1, 0, { agent: { state: 1, events: 0 } }), unread);
    const row = w.find("a[href='/agents']").element.parentElement!;
    const links = [...row.querySelectorAll("a[title]")].map((a) => [a.getAttribute("href"), a.textContent, a.getAttribute("title")]);
    expect(links).toEqual([
      ["/memory", "4", "3 unread memory changes, 1 conflict"],
      ["/errors/state?target=agent", "1", "1 broken, 0 failed"],
    ]);
    // A badge is a sibling of the section's own link.
    expect(w.find("a[href='/agents']").text()).toBe("agents");
  });

  it("stays for a conflict whose change is acknowledged", async () => {
    const unread: MemoryUnread = { total: 0, conflicts: 1, agents: [{ slug: "rev", scope: "space", unread: 0, conflicts: 1 }] };
    const w = await mountNav(emptyReport, errorCounts(), unread);
    const badge = w.find("a[href='/agents']").element.parentElement!.querySelector("a[href='/memory']");
    expect(badge?.textContent).toBe("1");
    expect(badge?.getAttribute("title")).toBe("0 unread memory changes, 1 conflict");
  });

  it("hides at zero, while the Memory page stays reachable", async () => {
    const w = await mountNav(emptyReport);
    expect(w.findAll("a[href='/memory']").map((a) => a.text())).toEqual(["memory"]);
  });
});
