// @vitest-environment jsdom
import { flushPromises, mount } from "@vue/test-utils";
import { createPinia } from "pinia";
import { createMemoryHistory, createRouter } from "vue-router";
import { afterEach, describe, expect, it, vi } from "vitest";
import { expiringApi } from "@/api";
import type { ExpiringItem, ExpiryReport } from "@/api";
import NavSidebar from "./NavSidebar.vue";

const item = (kind: ExpiringItem["kind"], bucket: ExpiringItem["bucket"]): ExpiringItem => ({
  kind,
  id: `${kind}-${bucket}`,
  name: kind,
  scope: "personal",
  expires_at: "2026-01-20T00:00:00Z",
  bucket,
});

async function badges(report: ExpiryReport): Promise<string[]> {
  vi.spyOn(expiringApi, "get").mockResolvedValue(report);
  const router = createRouter({ history: createMemoryHistory(), routes: [{ path: "/:any(.*)", component: { template: "<div />" } }] });
  const w = mount(NavSidebar, { global: { plugins: [router, createPinia()] } });
  await flushPromises();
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
