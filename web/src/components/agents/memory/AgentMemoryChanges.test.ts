// @vitest-environment jsdom
import { flushPromises, mount } from "@vue/test-utils";
import { createPinia } from "pinia";
import { createMemoryHistory, createRouter } from "vue-router";
import { afterEach, describe, expect, it, vi } from "vitest";
import { agentMemoryApi } from "@/api";
import type { MemoryChangeView } from "@/api";
import AgentMemoryChanges from "./AgentMemoryChanges.vue";

const change = (id: number, over: Partial<MemoryChangeView> = {}): MemoryChangeView => ({
  id,
  at: "2026-01-10T12:00:00Z",
  file: "deploy",
  kind: "update",
  version: id,
  base_version: id - 1,
  by: { kind: "run", run_id: "0123456789abcdef" },
  h1_before: "Deploy",
  h1_after: "Deploy order",
  acknowledged: null,
  ...over,
});
const page = (items: MemoryChangeView[]) => ({ items, total: items.length, offset: 0, limit: 50 });

async function mountChanges(canWrite: boolean, rows: MemoryChangeView[], path = "/agents/rev") {
  const changes = vi.spyOn(agentMemoryApi, "changes").mockResolvedValue(page(rows));
  const router = createRouter({ history: createMemoryHistory(), routes: [{ path: "/:any(.*)", component: { template: "<div />" } }] });
  await router.push(path);
  const w = mount(AgentMemoryChanges, { props: { slug: "rev", canWrite }, global: { plugins: [router, createPinia()] } });
  await flushPromises();
  return { w, changes };
}

const button = (w: Awaited<ReturnType<typeof mountChanges>>["w"], prefix: string) => {
  const b = w.findAll("button").find((x) => x.text().startsWith(prefix));
  if (!b) throw new Error(`no button "${prefix}"`);
  return b;
};

describe("AgentMemoryChanges", () => {
  afterEach(() => vi.restoreAllMocks());

  it("shows who acknowledged what; a reader gets no acknowledge control", async () => {
    const { w } = await mountChanges(false, [change(8), change(7, { acknowledged: { by: "abcdef0123456789", at: "2026-01-11T08:00:00Z" } })]);
    expect(w.text()).toContain("deploy.md");
    expect(w.text()).toContain("Deploy → Deploy order");
    expect(w.text()).toContain("unread");
    expect(w.text()).toContain("abcdef01");
    expect(w.findAll("button").some((b) => b.text().startsWith("acknowledge"))).toBe(false);
    expect(w.find("input[type=checkbox]").exists()).toBe(false);
  });

  it("acknowledges the selected unread changes by id", async () => {
    const { w } = await mountChanges(true, [change(8), change(7), change(6, { acknowledged: { by: "u", at: "2026-01-11T08:00:00Z" } })]);
    const boxes = w.findAll("input[type=checkbox]");
    expect(boxes).toHaveLength(2);
    await boxes[1]!.setValue(true);
    const ack = vi.spyOn(agentMemoryApi, "ack").mockResolvedValue({ acknowledged: 1 });
    await button(w, "acknowledge selected").trigger("click");
    await flushPromises();
    expect(ack).toHaveBeenCalledWith("rev", { ids: [7] });
    expect(w.emitted("acknowledged")).toHaveLength(1);
  });

  it("acknowledges all: every unread change up to the newest one listed, not one logged since", async () => {
    const { w, changes } = await mountChanges(true, [change(9, { acknowledged: { by: "u", at: "2026-01-11T08:00:00Z" } }), change(7), change(3)]);
    expect(changes).toHaveBeenCalledTimes(1);
    const ack = vi.spyOn(agentMemoryApi, "ack").mockResolvedValue({ acknowledged: 5 });
    await button(w, "acknowledge all").trigger("click");
    await flushPromises();
    // No read at click time: the anchor is what the list showed.
    expect(changes).toHaveBeenCalledTimes(1);
    expect(ack).toHaveBeenCalledWith("rev", { through_id: 7 });
  });

  it("offers no acknowledge all without an unread change listed", async () => {
    const { w } = await mountChanges(true, [change(4, { acknowledged: { by: "u", at: "2026-01-11T08:00:00Z" } })]);
    expect(button(w, "acknowledge all").attributes("disabled")).toBeDefined();
  });

  it("offers acknowledge all under the unread filter alone, never with a kind or a search", async () => {
    const enabled = async (path: string) => {
      const { w } = await mountChanges(true, [change(7)], path);
      const b = button(w, "acknowledge all");
      const on = b.attributes("disabled") === undefined;
      if (!on) expect(b.attributes("title")).toContain("clear filters to acknowledge all");
      w.unmount();
      vi.restoreAllMocks();
      return on;
    };
    expect(await enabled("/agents/rev?mem_unread=true")).toBe(true);
    expect(await enabled("/agents/rev?mem_unread=true&mem_kind=delete")).toBe(false);
    expect(await enabled("/agents/rev?mem_kind=update")).toBe(false);
    expect(await enabled("/agents/rev?mem_unread=true&mem_q=deploy")).toBe(false);
    expect(await enabled("/agents/rev?mem_unread=false")).toBe(false);
  });

  it("acknowledges the selected rows by id under a filter", async () => {
    const { w } = await mountChanges(true, [change(8), change(7)], "/agents/rev?mem_kind=update");
    await w.findAll("input[type=checkbox]")[0]!.setValue(true);
    const ack = vi.spyOn(agentMemoryApi, "ack").mockResolvedValue({ acknowledged: 1 });
    await button(w, "acknowledge selected").trigger("click");
    await flushPromises();
    expect(ack).toHaveBeenCalledWith("rev", { ids: [8] });
  });

  it("opens a change's before/after diff", async () => {
    const { w } = await mountChanges(false, [change(8)]);
    vi.spyOn(agentMemoryApi, "change").mockResolvedValue({ ...change(8), before: "# Deploy\nold\n", after: "# Deploy order\nnew\n" });
    await w.find("button[aria-expanded]").trigger("click");
    await flushPromises();
    expect(w.text()).toContain("version 7 → 8");
    expect(w.text()).toContain("- old");
    expect(w.text()).toContain("+ new");
  });
});
