// @vitest-environment jsdom
import { flushPromises, mount } from "@vue/test-utils";
import { createPinia } from "pinia";
import { createMemoryHistory, createRouter, type Router } from "vue-router";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { agentMemoryApi, ApiError } from "@/api";
import type { MemoryChangeView, MemoryFileView, MemoryOverview } from "@/api";
import { registerList, resetFreshness } from "@/lib/freshness";
import AgentMemoryPanel from "./AgentMemoryPanel.vue";

const file: MemoryFileView = {
  file: "deploy",
  h1: "Deploy order",
  version: 3,
  bytes: 2048,
  conflict: true,
  updated_at: "2026-01-10T12:00:00Z",
  updated_by: { kind: "run", run_id: "0123456789abcdef" },
};
const overview = (over: Partial<MemoryOverview> = {}): MemoryOverview => ({
  agent: "rev",
  scope: "space",
  layer: null,
  limits: { max_files: 10, max_bytes: 131072 },
  usage: { files: 1, bytes: 2048 },
  can_write: false,
  unread: 0,
  index: "```\ndeploy.md — Deploy order\n```\n",
  files: [file],
  ...over,
});
const change: MemoryChangeView = {
  id: 7,
  at: "2026-01-10T12:00:00Z",
  file: "deploy",
  kind: "update",
  version: 3,
  base_version: 2,
  by: { kind: "run", run_id: "0123456789abcdef" },
  h1_before: "Deploy",
  h1_after: "Deploy order",
  acknowledged: null,
};
const page = <T>(items: T[]) => ({ items, total: items.length, offset: 0, limit: 50 });

let router: Router;

async function mountPanel(o: MemoryOverview | ApiError) {
  if (o instanceof ApiError) vi.spyOn(agentMemoryApi, "overview").mockRejectedValue(o);
  else vi.spyOn(agentMemoryApi, "overview").mockResolvedValue(o);
  const changes = vi.spyOn(agentMemoryApi, "changes").mockResolvedValue(page([change]));
  router = createRouter({ history: createMemoryHistory(), routes: [{ path: "/:any(.*)", component: { template: "<div />" } }] });
  await router.push("/agents/rev#memory");
  const w = mount(AgentMemoryPanel, { props: { slug: "rev" }, global: { plugins: [router, createPinia()], stubs: { CodeBlock: true } } });
  await flushPromises();
  return { w, changes };
}

const texts = (w: Awaited<ReturnType<typeof mountPanel>>["w"]) => w.findAll("button").map((b) => b.text());

describe("AgentMemoryPanel", () => {
  beforeEach(() => resetFreshness());
  afterEach(() => vi.restoreAllMocks());

  it("shows usage, files and the conflict flag; a reader gets no write control", async () => {
    const { w, changes } = await mountPanel(overview());
    expect(w.find("[data-test=usage]").text()).toContain("1 of 10 files");
    expect(w.text()).toContain("deploy.md");
    expect(w.text()).toContain("Deploy order");
    expect(w.text()).toContain("conflict");
    expect(w.find("a[href='/runs/0123456789abcdef']").exists()).toBe(true);
    expect(texts(w)).not.toContain("new memory");
    expect(texts(w).some((t) => t.startsWith("acknowledge"))).toBe(false);
    expect(w.find("input[type=checkbox]").exists()).toBe(false);
    // A reader's log is not narrowed to unread.
    expect(changes.mock.calls[0]![1]).not.toHaveProperty("unread");

    vi.spyOn(agentMemoryApi, "file").mockResolvedValue({ ...file, content: "# Deploy order\nx" });
    await w.findAll("button").find((b) => b.text() === "deploy.md")!.trigger("click");
    await flushPromises();
    expect(texts(w)).not.toContain("edit");
    expect(texts(w)).not.toContain("delete");
  });

  it("explains a memory the caller may not read", async () => {
    const { w } = await mountPanel(new ApiError(404, ["agent \"rev\" not found"]));
    expect(w.text()).toContain("Not shown");
  });

  it("says when memory is off", async () => {
    const { w } = await mountPanel(overview({ limits: { max_files: 0, max_bytes: 131072 }, files: [], usage: { files: 0, bytes: 0 }, can_write: true }));
    expect(w.text()).toContain("Memory is off");
    expect(texts(w)).not.toContain("new memory");
  });

  it("a writer with unread changes sees those first, and a save refreshes the cached lists", async () => {
    const { w, changes } = await mountPanel(overview({ can_write: true, unread: 2 }));
    expect(router.currentRoute.value.query).toEqual({ mem_unread: "true" });
    expect(router.currentRoute.value.hash).toBe("#memory");
    expect(changes.mock.calls.at(-1)![1]).toMatchObject({ unread: ["true"] });
    expect(texts(w)).toContain("new memory");

    const probe = vi.fn();
    registerList("probe", probe);
    await w.findAll("button").find((b) => b.text() === "new memory")!.trigger("click");
    await w.find("input[aria-label='memory name']").setValue("notes");
    await w.find("textarea").setValue("# Notes\nx");
    vi.spyOn(agentMemoryApi, "put").mockResolvedValue({ ...file, file: "notes", h1: "Notes", version: 1, conflict: false, content: "# Notes\nx" });
    await w.find("form").trigger("submit");
    await flushPromises();
    expect(probe).toHaveBeenCalledWith("write");
  });
});
