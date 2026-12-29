// @vitest-environment jsdom
import { flushPromises, mount } from "@vue/test-utils";
import { createPinia } from "pinia";
import { createMemoryHistory, createRouter } from "vue-router";
import { afterEach, describe, expect, it, vi } from "vitest";
import { schedulesApi } from "@/api";
import type { FiringView, ScheduleView } from "@/api";
import ScheduleDetailView from "./ScheduleDetailView.vue";

const schedule = {
  slug: "nightly",
  description: null,
  script: "sync",
  args: { since: "1d" },
  cron: "0 3 * * *",
  timezone: "UTC",
  enabled: true,
  broken: false,
  problems: [],
  next_run_at: null,
} as unknown as ScheduleView;

const firing = (id: string, run: Partial<FiringView>): FiringView =>
  ({
    id,
    scheduled_for: "2026-12-01T03:00:00Z",
    fired_at: "2026-12-01T03:00:01Z",
    status: "started",
    run_id: null,
    run_status: null,
    run_outcome: null,
    error: null,
    ...run,
  }) as FiringView;

async function mountView() {
  vi.spyOn(schedulesApi, "get").mockResolvedValue(schedule);
  vi.spyOn(schedulesApi, "firings").mockResolvedValue([
    firing("f1", { run_id: "r1", run_status: "succeeded", run_outcome: "ok" }),
    firing("f2", { run_id: "r2", run_status: "running" }),
    firing("f3", { status: "skipped" }),
    // The run was purged by retention: the firing still names it, but there is nothing to open.
    firing("f4", { run_id: "r4" }),
  ]);
  const router = createRouter({
    history: createMemoryHistory(),
    routes: [
      { path: "/schedules/:slug", component: ScheduleDetailView, props: true },
      { path: "/:any(.*)", component: { template: "<div />" } },
    ],
  });
  await router.push("/schedules/nightly");
  const push = vi.spyOn(router, "push");
  const w = mount(ScheduleDetailView, { props: { slug: "nightly" }, global: { plugins: [router, createPinia()] } });
  await flushPromises();
  return { w, push };
}

describe("ScheduleDetailView firings", () => {
  afterEach(() => vi.restoreAllMocks());

  it("shows each run's outcome, or its state while it runs", async () => {
    const { w } = await mountView();
    const rows = w.findAll("tbody tr");
    expect(rows).toHaveLength(4);
    expect(rows[0]!.text()).toContain("ok");
    expect(rows[1]!.text()).toContain("running");
    expect(rows[2]!.text()).toContain("—");
    // No visible "run" link: the row opens the run; its one link is for assistive technology.
    expect(w.findAll("tbody a").map((a) => [a.text(), a.classes("sr-only")])).toEqual([
      ["open run r1", true],
      ["open run r2", true],
    ]);
  });

  it("opens the run from the whole row, by click, Enter or Space; a row without a run does nothing", async () => {
    const { w, push } = await mountView();
    const rows = w.findAll("tbody tr");
    await rows[0]!.trigger("click");
    expect(push).toHaveBeenLastCalledWith("/runs/r1");
    await rows[1]!.trigger("keydown", { key: "Enter" });
    expect(push).toHaveBeenLastCalledWith("/runs/r2");
    push.mockClear();
    await rows[1]!.trigger("keydown", { key: " " });
    expect(push).toHaveBeenLastCalledWith("/runs/r2");
    expect(rows[0]!.attributes("tabindex")).toBe("0");
    // The row keeps its cells readable: no role or name over them.
    expect(rows[0]!.attributes("role")).toBeUndefined();
    expect(rows[0]!.attributes("aria-label")).toBeUndefined();
    push.mockClear();
    for (const row of [rows[2]!, rows[3]!]) {
      await row.trigger("click");
      await row.trigger("keydown", { key: "Enter" });
      expect(row.attributes("tabindex")).toBeUndefined();
      expect(row.attributes("role")).toBeUndefined();
      expect(row.classes()).not.toContain("cursor-pointer");
    }
    expect(push).not.toHaveBeenCalled();
  });

  it("opens the run in a new tab on Ctrl/⌘-click or a middle click", async () => {
    const { w, push } = await mountView();
    const open = vi.spyOn(window, "open").mockReturnValue(null);
    const rows = w.findAll("tbody tr");
    await rows[0]!.trigger("click", { ctrlKey: true });
    await rows[1]!.trigger("click", { metaKey: true });
    // vue-test-utils' trigger makes a plain Event of an auxclick; a browser sends a MouseEvent.
    for (const row of [rows[0]!, rows[3]!]) row.element.dispatchEvent(new MouseEvent("auxclick", { button: 1, bubbles: true }));
    expect(open.mock.calls.map((c) => c[0])).toEqual(["/runs/r1", "/runs/r2", "/runs/r1"]);
    expect(push).not.toHaveBeenCalled();
  });
});
