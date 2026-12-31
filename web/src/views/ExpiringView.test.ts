// @vitest-environment jsdom
import { flushPromises, mount } from "@vue/test-utils";
import { createPinia, setActivePinia } from "pinia";
import type { Pinia } from "pinia";
import { createMemoryHistory, createRouter } from "vue-router";
import { afterEach, describe, expect, it, vi } from "vitest";
import { expiringApi, grantsApi } from "@/api";
import type { ExpiringItem, ExpiryReport } from "@/api";
import { TICK_MS } from "@/composables/useServerClock";
import { useExpiringStore } from "@/stores/expiring";
import { held } from "@/test/held";
import ExpiringView from "./ExpiringView.vue";

const NOW = "2026-01-10T12:00:00Z";
const HOUR = 3_600_000;

const client = (grant: string, expires_at: string): ExpiringItem => ({
  kind: "mcp_client",
  id: "c1",
  name: "claude",
  scope: "personal",
  expires_at,
  bucket: "week",
  routine: false,
  grant_id: grant,
});

const reportOf = (items: ExpiringItem[]): ExpiryReport => ({
  now: NOW,
  counts: { expired: 0, week: items.length, month: 0 },
  badge: { week: items.length, month: items.length },
  items,
});

/** `pinia` given: the report is already in it (and the mount's read is mocked by the caller). */
async function mountView(items: ExpiringItem[], pinia?: Pinia) {
  if (!pinia) vi.spyOn(expiringApi, "get").mockResolvedValue(reportOf(items));
  const router = createRouter({
    history: createMemoryHistory(),
    routes: [
      { path: "/expiring", component: ExpiringView },
      { path: "/:any(.*)", component: { template: "<div />" } },
      ...["tokens", "runners", "mcp-clients", "changes", "authorization-edit"].map((name) => ({
        path: `/${name}/:slug?`,
        name,
        component: { template: "<div />" },
      })),
    ],
  });
  await router.push("/expiring");
  const w = mount(ExpiringView, { global: { plugins: [router, pinia ?? createPinia()] } });
  await flushPromises();
  return w;
}

describe("ExpiringView", () => {
  afterEach(() => {
    vi.useRealTimers();
    vi.restoreAllMocks();
  });

  it("keys an MCP client's rows per grant: revoking one marks only that one busy", async () => {
    const w = await mountView([client("g1", "2026-01-12T12:00:00Z"), client("g2", "2026-01-13T12:00:00Z")]);
    let done!: () => void;
    const revoke = vi.spyOn(grantsApi, "revoke").mockReturnValue(new Promise<void>((r) => (done = r)));
    const rows = w.findAll("tbody tr");
    expect(rows).toHaveLength(2);

    const button = () => w.findAll("tbody tr").map((r) => r.findAll("button").find((b) => /revoke|confirm|working/.test(b.text()))!);
    await button()[1]!.trigger("click");
    await button()[1]!.trigger("click");
    expect(revoke).toHaveBeenCalledWith("g2");
    expect(button().map((b) => b.text())).toEqual(["revoke", "working…"]);

    done();
    await flushPromises();
  });

  it("moves relative times and buckets on while the page stays open", async () => {
    vi.useFakeTimers({ toFake: ["setInterval", "clearInterval", "Date"] });
    // The browser's clock runs an hour behind the server's: the server's stays the reference.
    vi.setSystemTime(Date.parse(NOW) - HOUR);
    const w = await mountView([{ ...client("g1", "2026-01-10T12:01:00Z"), bucket: "week" }]);
    const cell = () => w.find("tbody tr").text();
    expect(cell()).toContain("in 1 minute");
    expect(cell()).toContain("< 7 days");

    vi.advanceTimersByTime(2 * TICK_MS);
    await flushPromises();
    expect(cell()).toContain("expired just now");
    expect(cell()).not.toContain("< 7 days");
    expect(w.find("tbody tr").classes()).toContain("bg-error/5");

    w.unmount();
    expect(vi.getTimerCount()).toBe(0);
  });

  it("carries a cached report's `now` forward from when it arrived, even if the mount's read fails", async () => {
    vi.useFakeTimers({ toFake: ["setInterval", "clearInterval", "Date"] });
    vi.setSystemTime(Date.parse(NOW));
    const pinia = createPinia();
    setActivePinia(pinia);
    // The nav read the report; the page opens an hour later and its own read fails.
    const get = vi.spyOn(expiringApi, "get").mockResolvedValueOnce(reportOf([client("g1", "2026-01-10T14:00:00Z")]));
    await held(() => useExpiringStore().fetch());
    vi.setSystemTime(Date.parse(NOW) + HOUR);
    get.mockRejectedValue(new Error("offline"));

    const w = await mountView([], pinia);
    expect(get).toHaveBeenCalledTimes(2);
    expect(w.find("tbody tr").text()).toContain("in 1 hour");
    w.unmount();
  });
});
