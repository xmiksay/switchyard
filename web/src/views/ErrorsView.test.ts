// @vitest-environment jsdom
import { flushPromises, mount } from "@vue/test-utils";
import { createPinia } from "pinia";
import { createMemoryHistory, createRouter } from "vue-router";
import { afterEach, describe, expect, it, vi } from "vitest";
import { errorsApi, tagsApi } from "@/api";
import type { ErrorEventItem, ErrorStateItem } from "@/api";
import { errorCounts } from "@/test/errorCounts";
import ErrorsView from "./ErrorsView.vue";
import ErrorsStateView from "./ErrorsStateView.vue";
import ErrorsEventsView from "./ErrorsEventsView.vue";

const broken = (kind: ErrorStateItem["kind"], key: string): ErrorStateItem => ({
  kind,
  scope: "space",
  key,
  name: kind === "runner" ? "box" : key,
  code: kind === "runner" ? "offline" : "plan_failed",
  message: `${kind} is broken`,
  since: kind === "runner" ? "2026-01-10T12:00:00Z" : null,
  tags: ["prod"],
});

const failed = (over: Partial<ErrorEventItem>): ErrorEventItem => ({
  kind: "run",
  id: "e1",
  at: "2026-01-10T12:00:00Z",
  scope: "personal",
  status: "failed",
  subject: "sync",
  code: "missing_var",
  message: "missing_var: TOKEN",
  run_id: "e1",
  ...over,
});

const page = <T>(items: T[]) => ({ items, total: items.length, offset: 0, limit: 50 });

async function mountAt(url: string, state: ErrorStateItem[] = [], events: ErrorEventItem[] = []) {
  vi.spyOn(tagsApi, "list").mockResolvedValue([{ slug: "prod", name: "prod", description: "", color: null }]);
  const count = vi.spyOn(errorsApi, "count").mockResolvedValue(errorCounts(state.length, events.length));
  const stateRead = vi.spyOn(errorsApi, "state").mockResolvedValue(page(state));
  const eventsRead = vi.spyOn(errorsApi, "events").mockResolvedValue(page(events));
  const stub = { template: "<div />" };
  const router = createRouter({
    history: createMemoryHistory(),
    routes: [
      {
        path: "/errors",
        component: ErrorsView,
        children: [
          { path: "", name: "errors", redirect: { name: "errors-state" } },
          { path: "state", name: "errors-state", component: ErrorsStateView },
          { path: "events", name: "errors-events", component: ErrorsEventsView },
        ],
      },
      { path: "/endpoints/:slug", name: "endpoint-detail", component: stub },
      { path: "/commands/:slug", name: "command-detail", component: stub },
      { path: "/agents/:slug", name: "agent-detail", component: stub },
      { path: "/instances/:slug/edit", name: "instance-edit", component: stub },
      { path: "/hooks/:slug", name: "hook-detail", component: stub },
      { path: "/schedules/:slug", name: "schedule-detail", component: stub },
      { path: "/runners", name: "runners", component: stub },
      { path: "/scripts/:slug", name: "script-detail", component: stub },
      { path: "/services/:slug", name: "service-detail", component: stub },
      { path: "/api-calls/:slug", name: "api-call-detail", component: stub },
      { path: "/skills/:slug/edit", name: "skill-edit", component: stub },
      { path: "/runs/:id", name: "run-detail", component: stub },
    ],
  });
  await router.push(url);
  const w = mount({ template: "<RouterView />" }, { global: { plugins: [router, createPinia()] } });
  await flushPromises();
  return { w, router, count, stateRead, eventsRead };
}

const hrefs = (w: Awaited<ReturnType<typeof mountAt>>["w"]) => w.findAll("tbody a").map((a) => a.attributes("href"));

describe("Errors section", () => {
  afterEach(() => vi.restoreAllMocks());

  it("opens on state and re-reads the counts the tabs show", async () => {
    const { w, router, count } = await mountAt("/errors", [broken("endpoint", "ep")], [failed({}), failed({ id: "e2" })]);
    expect(router.currentRoute.value.name).toBe("errors-state");
    expect(count).toHaveBeenCalled();
    expect(w.findAll("nav[aria-label='errors'] a").map((a) => a.text())).toEqual(["state 1", "events 2"]);
    expect(w.findAll("button").map((b) => b.text())).not.toContainEqual(expect.stringMatching(/dismiss|acknowledge/i));
  });
});

describe("Errors › state", () => {
  afterEach(() => vi.restoreAllMocks());

  it("sends the URL's filter, sort and page to the server", async () => {
    const { stateRead } = await mountAt("/errors/state?q=boom&tag=prod&tag=dev&tag_mode=all&kind=hook&scope=space&code=offline&sort=since&order=desc&offset=50");
    expect(stateRead).toHaveBeenCalledWith(
      { q: "boom", tag: ["prod", "dev"], tag_mode: "all", kind: ["hook"], scope: ["space"], code: ["offline"], sort: "since", order: "desc", offset: "50" },
      expect.anything(),
    );
  });

  it("links each item to its own page and shows its problem", async () => {
    const kinds: [ErrorStateItem["kind"], string][] = [
      ["endpoint", "ep"],
      ["command", "cmd"],
      ["agent", "bot"],
      ["instance", "crm"],
      ["hook", "gh"],
      ["schedule", "nightly"],
      ["runner", "r-1"],
      ["script", "sync"],
      ["service", "crm-api"],
      ["api_call", "get-item"],
      ["skill", "triage"],
    ];
    const { w } = await mountAt("/errors/state", kinds.map(([k, key]) => broken(k, key)));
    expect(hrefs(w)).toEqual([
      "/endpoints/ep",
      "/commands/cmd",
      "/agents/bot",
      "/instances/crm/edit",
      "/hooks/gh",
      "/schedules/nightly",
      "/runners",
      "/scripts/sync",
      "/services/crm-api",
      "/api-calls/get-item",
      "/skills/triage/edit",
    ]);
    expect(w.text()).toContain("fails to plan");
    expect(w.text()).toContain("runner is broken");
  });

  it("navigates on a facet and a new sort, and reloads with them", async () => {
    const { w, router, stateRead } = await mountAt("/errors/state?offset=50", [broken("hook", "gh")]);
    // The filter bar (#80): `code:`, then its value by label.
    const box = w.find("input[role=combobox]");
    await box.trigger("focus");
    await box.setValue("code:trigger");
    expect(w.findAll("[role=option]").map((o) => o.find("span").text())).toEqual(["trigger problems"]);
    await box.trigger("keydown", { key: "Enter" });
    await flushPromises();
    expect(router.currentRoute.value.query).toEqual({ code: "trigger_problems" });
    expect(stateRead).toHaveBeenLastCalledWith({ code: ["trigger_problems"] }, expect.anything());

    await w.find("#errors-state-sort").setValue("name");
    await flushPromises();
    expect(router.currentRoute.value.query).toEqual({ code: "trigger_problems", sort: "name" });
    expect(stateRead).toHaveBeenLastCalledWith({ code: ["trigger_problems"], sort: "name" }, expect.anything());
  });

  it("shows the #88 problems: a pack rule, a refused protocol since its refusal, a failed check", async () => {
    const { w } = await mountAt("/errors/state", [
      { ...broken("script", "sync"), code: "pack_rule", message: "above the ceiling" },
      { ...broken("runner", "r-1"), code: "protocol_refused", message: "refused: protocol v3, server needs v4" },
      { ...broken("skill", "triage"), code: "check_failed", message: "could not be checked" },
    ]);
    const text = w.text();
    for (const s of ["breaks a pack rule", "protocol refused", "refused: protocol v3, server needs v4", "check failed"]) expect(text).toContain(s);
    expect(w.findAll("tbody tr")[1]!.text()).not.toContain("—");
  });

  it("says nothing is broken when the list is empty", async () => {
    const { w } = await mountAt("/errors/state");
    expect(w.text()).toContain("nothing is broken");
  });
});

describe("Errors › events", () => {
  afterEach(() => vi.restoreAllMocks());

  it("sends the URL's filter and page, never a tag", async () => {
    const { eventsRead } = await mountAt("/errors/events?q=sync&tag=prod&kind=run&kind=firing&target=script&target=hook&scope=personal&status=missed&order=asc&offset=50");
    expect(eventsRead).toHaveBeenCalledWith(
      { q: "sync", kind: ["run", "firing"], target: ["script", "hook"], scope: ["personal"], status: ["missed"], order: "asc", offset: "50" },
      expect.anything(),
    );
  });

  it("links a run to itself, a firing to its schedule and a delivery to its hook, each to its run", async () => {
    const { w } = await mountAt("/errors/events", [], [
      failed({ id: "r1", run_id: "r1" }),
      failed({ kind: "firing", id: "f1", subject: "nightly", status: "refused", code: null, run_id: null }),
      failed({ kind: "delivery", id: "d1", subject: "gh", status: "failed", code: null, run_id: "r2", event_type: "issues" }),
    ]);
    expect(hrefs(w)).toEqual(["/runs/r1", "/schedules/nightly", "/hooks/gh", "/runs/r2"]);
    expect(w.text()).toContain("missing_var: TOKEN");
    expect(w.text()).toContain("retention");
  });

  it("toggles the order: oldest first is order=asc", async () => {
    const { w, router, eventsRead } = await mountAt("/errors/events", [], [failed({})]);
    expect(w.find("#errors-events-sort").exists()).toBe(false);
    const toggle = w.findAll("button").find((b) => b.text() === "newest first")!;
    await toggle.trigger("click");
    await flushPromises();
    expect(router.currentRoute.value.query).toEqual({ order: "asc" });
    expect(eventsRead).toHaveBeenLastCalledWith({ order: "asc" }, expect.anything());
  });

  it("offers the target facet over the kinds that fail events, and filters by it", async () => {
    const { w, router, eventsRead } = await mountAt("/errors/events?offset=50", [], [failed({})]);
    const box = w.find("input[role=combobox]");
    await box.trigger("focus");
    await box.setValue("target:");
    expect(w.findAll("[role=option]").map((o) => o.text())).toEqual(["endpoint", "script", "command", "agent", "hook", "schedule"]);
    await box.setValue("target:scr");
    await box.trigger("keydown", { key: "Enter" });
    await flushPromises();
    expect(router.currentRoute.value.query).toEqual({ target: "script" });
    expect(eventsRead).toHaveBeenLastCalledWith({ target: ["script"] }, expect.anything());
  });
});
