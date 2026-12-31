// @vitest-environment jsdom
import { flushPromises, mount } from "@vue/test-utils";
import { createPinia } from "pinia";
import { afterEach, describe, expect, it, vi } from "vitest";
import { agentMemoryApi, ApiError } from "@/api";
import type { MemoryFileView } from "@/api";
import AgentMemoryFile from "./AgentMemoryFile.vue";

const file = (over: Partial<MemoryFileView> = {}): MemoryFileView => ({
  file: "deploy",
  h1: "Deploy order",
  version: 3,
  bytes: 20,
  conflict: false,
  updated_at: "2026-01-10T12:00:00Z",
  updated_by: { kind: "run", run_id: "0123456789abcdef" },
  content: "# Deploy order\nmigrate first\n",
  ...over,
});
const stale = (current: number | null) => new ApiError(409, ["memory_conflict"], { error: "memory_conflict", message: "", current_version: current });

function mountFile(props: { file: MemoryFileView | null; canWrite: boolean }) {
  return mount(AgentMemoryFile, { props: { slug: "rev", ...props }, global: { plugins: [createPinia()], stubs: { CodeBlock: true } } });
}

const button = (w: ReturnType<typeof mountFile>, text: string) => {
  const b = w.findAll("button").find((x) => x.text() === text);
  if (!b) throw new Error(`no button "${text}"`);
  return b;
};
const texts = (w: ReturnType<typeof mountFile>) => w.findAll("button").map((b) => b.text());

describe("AgentMemoryFile", () => {
  afterEach(() => vi.restoreAllMocks());

  it("a reader sees the text and no write control", async () => {
    vi.spyOn(agentMemoryApi, "file").mockResolvedValue(file());
    const w = mountFile({ file: file({ content: undefined }), canWrite: false });
    await flushPromises();
    expect(texts(w)).toEqual(["close"]);
  });

  it("shows a merge's markers and halves", async () => {
    const merged = "# Deploy\n<<<<<<< stored\nA\n=======\nB\n>>>>>>> run 01\n";
    vi.spyOn(agentMemoryApi, "file").mockResolvedValue(file({ conflict: true, content: merged }));
    const w = mountFile({ file: file({ conflict: true }), canWrite: true });
    await flushPromises();
    expect(w.find("[data-test=merged]").exists()).toBe(true);
    expect(w.findAll("[data-part=marker]").map((l) => l.text())).toEqual(["<<<<<<< stored", "=======", ">>>>>>> run 01"]);
    expect(w.findAll("[data-part=stored]").map((l) => l.text())).toEqual(["A"]);
    expect(w.findAll("[data-part=incoming]").map((l) => l.text())).toEqual(["B"]);
  });

  it("saves at the version it read; a stale save shows stored vs. mine and saves over it at the stored version", async () => {
    const read = vi.spyOn(agentMemoryApi, "file").mockResolvedValueOnce(file());
    const w = mountFile({ file: file(), canWrite: true });
    await flushPromises();
    await button(w, "edit").trigger("click");
    await w.find("textarea").setValue("# Deploy order\nmine\n");

    const stored = file({ version: 5, content: "# Deploy order\ntheirs\n", updated_by: { kind: "user", user_id: "someone-else" } });
    read.mockResolvedValue(stored);
    const put = vi.spyOn(agentMemoryApi, "put").mockRejectedValueOnce(stale(5));
    await w.find("form").trigger("submit");
    await flushPromises();
    expect(put).toHaveBeenLastCalledWith("rev", "deploy", "# Deploy order\nmine\n", 3);
    const alert = w.find("[role=alert]");
    expect(alert.text()).toContain("version 5 by someone- is stored now");
    expect(alert.text()).toContain("- theirs");
    expect(alert.text()).toContain("+ mine");

    put.mockResolvedValueOnce(file({ version: 6, content: "# Deploy order\nmine\n", updated_by: { kind: "user", user_id: "me" } }));
    await button(w, "save mine over it").trigger("click");
    await flushPromises();
    expect(put).toHaveBeenLastCalledWith("rev", "deploy", "# Deploy order\nmine\n", 5);
    expect(w.emitted("saved")).toHaveLength(1);
    expect(w.find("[role=alert]").exists()).toBe(false);
    expect(w.find("textarea").exists()).toBe(false);
  });

  it("takes the stored text to edit on, at its version", async () => {
    const read = vi.spyOn(agentMemoryApi, "file").mockResolvedValueOnce(file());
    const w = mountFile({ file: file(), canWrite: true });
    await flushPromises();
    await button(w, "edit").trigger("click");
    await w.find("textarea").setValue("# Deploy order\nmine\n");
    read.mockResolvedValue(file({ version: 5, content: "# Deploy order\ntheirs\n" }));
    const put = vi.spyOn(agentMemoryApi, "put").mockRejectedValueOnce(stale(5));
    await w.find("form").trigger("submit");
    await flushPromises();

    await button(w, "take stored and edit on").trigger("click");
    expect((w.find("textarea").element as HTMLTextAreaElement).value).toBe("# Deploy order\ntheirs\n");
    put.mockResolvedValueOnce(file({ version: 6 }));
    await w.find("form").trigger("submit");
    await flushPromises();
    expect(put).toHaveBeenLastCalledWith("rev", "deploy", "# Deploy order\ntheirs\n", 5);
  });

  it("creates a file from nothing (base null) and shows a refusal's reason", async () => {
    const w = mountFile({ file: null, canWrite: true });
    await w.find("input[aria-label='memory name']").setValue("Bad Name");
    expect(w.text()).toContain("lowercase letters");
    await w.find("input[aria-label='memory name']").setValue("notes");
    await w.find("textarea").setValue("# Notes\nx");
    const put = vi
      .spyOn(agentMemoryApi, "put")
      .mockRejectedValueOnce(new ApiError(422, ["too_many_files"], { error: "too_many_files", message: "the agent's memory holds its maximum number of files" }));
    await w.find("form").trigger("submit");
    await flushPromises();
    expect(put).toHaveBeenCalledWith("rev", "notes", "# Notes\nx", null);
    expect(w.text()).toContain("the agent's memory holds its maximum number of files");
  });

  it("deletes at the version it read", async () => {
    vi.spyOn(agentMemoryApi, "file").mockResolvedValue(file());
    const remove = vi.spyOn(agentMemoryApi, "remove").mockResolvedValue(undefined);
    const w = mountFile({ file: file(), canWrite: true });
    await flushPromises();
    await button(w, "delete").trigger("click");
    await button(w, "click again to confirm").trigger("click");
    await flushPromises();
    expect(remove).toHaveBeenCalledWith("rev", "deploy", 3);
    expect(w.emitted("deleted")).toHaveLength(1);
  });
});
