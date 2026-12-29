// @vitest-environment jsdom
import { flushPromises, mount } from "@vue/test-utils";
import { createPinia } from "pinia";
import { createMemoryHistory, createRouter } from "vue-router";
import { afterEach, describe, expect, it, vi } from "vitest";
import { commandsApi, varsApi } from "@/api";
import type { CommandView } from "@/api";
import CommandFormView from "./CommandFormView.vue";
import CommandScriptField from "@/components/form/CommandScriptField.vue";

const command = (script: string[]): CommandView =>
  ({
    slug: "build",
    scope: "personal",
    script,
    params: [],
    env: {},
    vars: [],
    runner: { labels: ["linux"] },
    max_duration_ms: 30000,
    queue_ttl_ms: 60000,
    max_output_bytes: 65536,
    setup: [],
    output_schema: {},
    state: { read: [], write: [] },
  }) as unknown as CommandView;

async function mountEdit(script: string[]) {
  vi.spyOn(varsApi, "list").mockResolvedValue([]);
  vi.spyOn(commandsApi, "get").mockResolvedValue(command(script));
  const update = vi.spyOn(commandsApi, "update").mockResolvedValue(command(script));
  const router = createRouter({ history: createMemoryHistory(), routes: [{ path: "/:any(.*)", component: { template: "<div />" } }] });
  const w = mount(CommandFormView, { props: { mode: "edit", slug: "build" }, global: { plugins: [router, createPinia()] } });
  await flushPromises();
  const save = async () => {
    await w.find("form").trigger("submit");
    await flushPromises();
    return update.mock.calls.at(-1)?.[1].script;
  };
  return { w, save };
}

describe("CommandFormView script", () => {
  afterEach(() => vi.restoreAllMocks());

  it("saves a script with multi-line items unchanged, editing it as a list", async () => {
    const script = ["cat <<EOF\na\n\nb\nEOF", "if true; then\n  echo ok\nfi", "echo done"];
    const { w, save } = await mountEdit(script);
    expect(w.find("[role=note]").text()).toContain("edited as a list");
    expect(w.findComponent(CommandScriptField).findAll("textarea").map((t) => (t.element as HTMLTextAreaElement).value)).toEqual(script);
    expect(await save()).toEqual(script);
  });

  it("round-trips plain lines through the text editor, and an edit numbers problems by editor line", async () => {
    const script = ["set -x", 'echo "$name"'];
    const { w, save } = await mountEdit(script);
    expect(w.find("[role=note]").exists()).toBe(false);
    const editor = w.find('textarea[aria-label="script"]');
    expect((editor.element as HTMLTextAreaElement).value).toBe("set -x\necho \"$name\"");
    expect(await save()).toEqual(script);
    await editor.setValue(`set -x\n\n${"x".repeat(4097)}\necho b`);
    expect(w.text()).toContain("line 3 is longer than 4096 bytes");
    expect(await save()).toEqual(["set -x", "x".repeat(4097), "echo b"]);
    await editor.setValue("  \n");
    expect(w.text()).toContain("the script needs at least one line");
  });

  it("asks a new command for a line the same way as a cleared one", async () => {
    vi.spyOn(varsApi, "list").mockResolvedValue([]);
    const router = createRouter({ history: createMemoryHistory(), routes: [{ path: "/:any(.*)", component: { template: "<div />" } }] });
    const w = mount(CommandFormView, { props: { mode: "create" }, global: { plugins: [router, createPinia()] } });
    await flushPromises();
    expect(w.text()).toContain("the script needs at least one line");
    expect(w.text()).not.toContain("is empty");
  });
});
