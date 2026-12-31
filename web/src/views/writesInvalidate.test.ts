// @vitest-environment jsdom
// The views that write outside a definition store invalidate the cached lists themselves (#47):
// a Changes decision, a plugin's apply and uninstall, an authorization's revoke, a space token's mint. Each of
// these may move the expiry report, so a list that follows only those writes (#77) refreshes too.
import { flushPromises, mount } from "@vue/test-utils";
import { createPinia, setActivePinia, type Pinia } from "pinia";
import { createMemoryHistory, createRouter } from "vue-router";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { Component } from "vue";
import { authorizationsApi, changesApi, endpointsApi, expiringApi, externalAppsApi, grantsApi, pluginsApi, runnersApi, tagsApi, tokensApi } from "@/api";
import type { AuthorizationView, ChangeSetDetail, ExpiryReport, GrantView, MeView, PluginApplyReport, PluginDetail, RunnerView, TokenCreateResponse } from "@/api";
import { registerList, resetFreshness } from "@/lib/freshness";
import { useSessionStore } from "@/stores/session";
import AuthorizationFormView from "./AuthorizationFormView.vue";
import ChangeSetView from "./ChangeSetView.vue";
import PluginDetailView from "./PluginDetailView.vue";
import PluginApplyPanel from "@/components/plugins/PluginApplyPanel.vue";
import SpaceTokensPanel from "@/components/tokens/SpaceTokensPanel.vue";
import RunnersView from "./RunnersView.vue";
import McpClientsView from "./McpClientsView.vue";
import ExpiringView from "./ExpiringView.vue";

const me = { id: "u1", roles: ["admin", "approver"], can_apply: false } as unknown as MeView;
const stubs = { CodeBlock: true, PluginApplyPanel: true, PluginHooks: true, TagEditor: true, TagChips: true };

/** One page holding `items`, as every paged list answers (#64). */
const pageOf = <T>(items: T[]) => ({ items, total: items.length, offset: 0, limit: 50 });

let pinia: Pinia;
let probe: ReturnType<typeof vi.fn>;
let expiryProbe: ReturnType<typeof vi.fn>;

async function mountAt(component: Component, path: string, props: Record<string, unknown> = {}) {
  const router = createRouter({
    history: createMemoryHistory(),
    // The named routes the Expiring page links to; everything else lands on the catch-all.
    routes: [
      ...["tokens", "runners", "mcp-clients", "changes"].map((name) => ({ path: `/${name}`, name, component: { template: "<div />" } })),
      { path: "/authorizations/:slug/edit", name: "authorization-edit", component: { template: "<div />" } },
      { path: "/:any(.*)", component: { template: "<div />" } },
    ],
  });
  await router.push(path);
  vi.spyOn(router, "push").mockResolvedValue(undefined);
  useSessionStore().me = me;
  const w = mount(component, { props, global: { plugins: [router, pinia], stubs } });
  await flushPromises();
  return w;
}

async function click(w: Awaited<ReturnType<typeof mountAt>>, text: string): Promise<void> {
  const button = w.findAll("button").find((b) => b.text() === text);
  if (!button) throw new Error(`no button "${text}"`);
  await button.trigger("click");
  await flushPromises();
}

const installedPlugin = (): PluginDetail =>
  ({
    slug: "github",
    description: "",
    available_version: "1.0.0",
    installed: { version: "1.0.0", status: "installed", updated_at: "" },
    pending_changes: 0,
    missing_config: [],
    tags: [],
    setup: "",
    manifest: "",
    config: [],
    objects: [],
    hooks: [],
  }) as unknown as PluginDetail;

describe("writes outside a store invalidate the cached lists", () => {
  beforeEach(() => {
    resetFreshness();
    pinia = createPinia();
    setActivePinia(pinia);
    probe = vi.fn();
    registerList("probe", probe);
    expiryProbe = vi.fn();
    registerList("expiryProbe", expiryProbe, "expiry");
    vi.spyOn(endpointsApi, "list").mockResolvedValue([]);
    vi.spyOn(tagsApi, "list").mockResolvedValue([]);
  });
  afterEach(() => {
    expect(expiryProbe.mock.calls).toEqual(probe.mock.calls);
    vi.useRealTimers();
    vi.restoreAllMocks();
  });

  it("a Changes decision", async () => {
    const detail = { set_hash: "h1", entries: [], tools: [], error: null, four_eyes: false } as unknown as ChangeSetDetail;
    vi.spyOn(changesApi, "get").mockResolvedValue(detail);
    const decide = vi.spyOn(changesApi, "decide").mockResolvedValue(null);
    const w = await mountAt(ChangeSetView, "/changes/v1", { versionId: "v1" });
    expect(probe).not.toHaveBeenCalled();
    await click(w, "approve");
    expect(decide).toHaveBeenCalledWith("v1", "approve", "h1");
    expect(probe).toHaveBeenCalledWith("write");
  });

  it("a plugin's apply that drafts nothing", async () => {
    // A secret given for a live object sets its credential and expiry at once, while the object
    // reports "unchanged": the expiry report may still have moved.
    vi.spyOn(pluginsApi, "get").mockResolvedValue(installedPlugin());
    const w = await mountAt(PluginDetailView, "/plugins/github", { slug: "github" });
    const report: PluginApplyReport = {
      plugin: "github",
      version: "1.0.0",
      dry_run: false,
      objects: [{ kind: "authorization", slug: "github-token", change: "unchanged" }],
      hooks: [],
      missing: [],
    };
    w.findComponent(PluginApplyPanel).vm.$emit("applied", report);
    await flushPromises();
    expect(probe).toHaveBeenCalledWith("write");
  });

  it("a plugin's uninstall", async () => {
    vi.spyOn(pluginsApi, "get").mockResolvedValue(installedPlugin());
    const uninstall = vi
      .spyOn(pluginsApi, "uninstall")
      .mockResolvedValue({ plugin: "github", objects: [], hooks: [], removed: true });
    const w = await mountAt(PluginDetailView, "/plugins/github", { slug: "github" });
    await click(w, "uninstall");
    await click(w, "click again to confirm");
    expect(uninstall).toHaveBeenCalledWith("github");
    expect(probe).toHaveBeenCalledWith("write");
  });

  it("an authorization's revoke", async () => {
    vi.spyOn(externalAppsApi, "list").mockResolvedValue([]);
    const existing = {
      slug: "crm-token",
      scope: "space",
      kind: "token",
      flow: null,
      app: null,
      header_name: "Authorization",
      value_template: "Bearer {token}",
      placement: "header",
      expires_at: null,
      has_credential: true,
      status: "active",
      tags: [],
    } as unknown as AuthorizationView;
    vi.spyOn(authorizationsApi, "get").mockResolvedValue(existing);
    const revoke = vi.spyOn(authorizationsApi, "revoke").mockResolvedValue(existing);
    const w = await mountAt(AuthorizationFormView, "/authorizations/crm-token/edit", { mode: "edit", slug: "crm-token" });
    await click(w, "revoke");
    expect(revoke).toHaveBeenCalledWith("crm-token");
    expect(probe).toHaveBeenCalledWith("write");
  });

  it("a space token's mint and revoke", async () => {
    const list = vi.spyOn(tokensApi.space, "page").mockResolvedValue(
      pageOf([{ id: "t1", scope: "space", token_prefix: "sy_", label: "ci", endpoints: [], tags: [], revoked_at: null } as never]),
    );
    const create = vi.spyOn(tokensApi, "create").mockResolvedValue({ id: "t2", token: "sy_x" } as TokenCreateResponse);
    vi.spyOn(tokensApi, "revoke").mockResolvedValue(undefined);
    const w = await mountAt(SpaceTokensPanel, "/tokens");
    expect(list).toHaveBeenCalledWith({}, { background: false });

    await w.find("form").trigger("submit");
    await flushPromises();
    expect(create).toHaveBeenCalled();
    expect(probe).toHaveBeenCalledTimes(1);

    await click(w, "revoke");
    await click(w, "click again to confirm");
    expect(tokensApi.revoke).toHaveBeenCalledWith("t1");
    expect(probe).toHaveBeenCalledTimes(2);
  });

  it("a runner's revoke", async () => {
    vi.spyOn(runnersApi, "page").mockResolvedValue(
      pageOf([{ id: "r1", name: "b1", kind: "daemon", scope: "personal", owner_id: "u1", labels: [], revoked: false, tags: [] } as unknown as RunnerView]),
    );
    vi.spyOn(runnersApi, "revoke").mockResolvedValue(undefined);
    const w = await mountAt(RunnersView, "/runners");
    await click(w, "revoke");
    await click(w, "click again to confirm");
    expect(runnersApi.revoke).toHaveBeenCalledWith("r1");
    expect(probe).toHaveBeenCalledWith("write");
  });

  it("an MCP client's revoke", async () => {
    vi.spyOn(grantsApi.mcp, "page").mockResolvedValue(pageOf([{ id: "g1", client_name: "cli" } as unknown as GrantView]));
    vi.spyOn(grantsApi, "revoke").mockResolvedValue(undefined);
    const w = await mountAt(McpClientsView, "/mcp-clients");
    await click(w, "revoke");
    expect(grantsApi.revoke).toHaveBeenCalledWith("g1");
    expect(probe).toHaveBeenCalledWith("write");
  });

  it("a revoke on the Expiring page, after its confirmation", async () => {
    // A frozen browser clock: the page carries the report's `now` forward by the time elapsed
    // since it arrived, and the item expires exactly 48 hours out — a millisecond's drift
    // between the read and the render would read "in 47 hours".
    vi.useFakeTimers({ toFake: ["Date"] });
    vi.setSystemTime(Date.parse("2026-01-10T00:00:00Z"));
    const report: ExpiryReport = {
      now: "2026-01-10T00:00:00Z",
      counts: { expired: 0, week: 1, month: 0 },
      badge: { week: 1, month: 1 },
      items: [{ kind: "runner", id: "r1", name: "b1", scope: "personal", expires_at: "2026-01-12T00:00:00Z", bucket: "week", routine: false }],
    };
    const get = vi.spyOn(expiringApi, "get").mockResolvedValue(report);
    vi.spyOn(runnersApi, "revoke").mockResolvedValue(undefined);
    const w = await mountAt(ExpiringView, "/expiring");
    expect(w.text()).toContain("in 2 days");
    expect(w.find("a[href='/runners']").exists()).toBe(true);
    await click(w, "revoke");
    expect(runnersApi.revoke).not.toHaveBeenCalled();
    await click(w, "click again to confirm");
    expect(runnersApi.revoke).toHaveBeenCalledWith("r1");
    expect(probe).toHaveBeenCalledWith("write");
    expect(get).toHaveBeenCalledTimes(2);
  });
});
