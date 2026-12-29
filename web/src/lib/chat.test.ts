import { describe, expect, it } from "vitest";
import type { ChatItem } from "@/api";
import { formatSpan, groupChat, msUntil, parseChatLines, readAllPages, toolInputSegments } from "./chat";

const author = { kind: "user", user_id: "u1" };

describe("chat lib", () => {
  it("skips lines that are not chat items", () => {
    const items = parseChatLines(['{"kind":"text","id":"a","part":0,"text":"hi"}', "{broken", "42", '{"no":"kind"}']);
    expect(items).toHaveLength(1);
  });

  it("joins text parts and message parts by id", () => {
    const rows = groupChat([
      { kind: "user", message_id: "m", seq: 0, author, part: 0, text: "hel" },
      { kind: "user", message_id: "m", seq: 0, author, part: 1, text: "lo" },
      { kind: "text", id: "t", part: 0, text: "an" },
      { kind: "text", id: "t", part: 1, text: "swer" },
    ]);
    expect(rows.map((r) => r.kind)).toEqual(["user", "text"]);
    expect(rows[0]).toMatchObject({ text: "hello", seq: 0 });
    expect(rows[1]).toMatchObject({ text: "answer" });
  });

  it("shows a message requeued into the next run once", () => {
    const rows = groupChat([
      { kind: "user", message_id: "m", seq: 0, author, part: 0, text: "hello" },
      { kind: "turn", turn: 1, is_error: false, cost_usd: 0.01, subtype: "success" },
      { kind: "user", message_id: "m", seq: 0, author, part: 0, text: "hello" },
      { kind: "text", id: "t", part: 0, text: "hi" },
    ]);
    expect(rows.map((r) => r.kind)).toEqual(["user", "turn", "text"]);
    expect(rows[0]).toMatchObject({ text: "hello" });
  });

  it("pairs a tool call with its result", () => {
    const rows = groupChat([
      { kind: "tool_use", id: "c1", name: "Read", input_preview: '{"file_path":"a"}' },
      { kind: "tool_result", tool_use_id: "c1", is_error: true, output_preview: "nope" },
      { kind: "tool_use", id: "c2", name: "Grep", input_preview: "{}" },
    ]);
    expect(rows).toHaveLength(2);
    expect(rows[0]).toMatchObject({ kind: "tool", name: "Read", output: "nope", isError: true, done: true });
    expect(rows[1]).toMatchObject({ kind: "tool", done: false, output: null });
  });

  it("folds a subagent's items under its tool call, one level deep", () => {
    const items: ChatItem[] = [
      { kind: "text", id: "t0", part: 0, text: "Let me look." },
      { kind: "tool_use", id: "task", name: "Task", input_preview: '{"description":"Read tests","subagent_type":"reader"}' },
      { kind: "tool_use", id: "r1", name: "Read", input_preview: "{}", parent_tool_use_id: "task" },
      { kind: "tool_result", tool_use_id: "r1", is_error: false, output_preview: "fn a() {}", parent_tool_use_id: "task" },
      { kind: "tool_use", id: "inner", name: "Task", input_preview: "{}", parent_tool_use_id: "task" },
      { kind: "tool_use", id: "r2", name: "Grep", input_preview: "{}", parent_tool_use_id: "inner" },
      { kind: "text", id: "t1", part: 0, text: "Tests look fine.", parent_tool_use_id: "task" },
      { kind: "tool_result", tool_use_id: "task", is_error: false, output_preview: "Tests look fine." },
      { kind: "text", id: "t2", part: 0, text: "Done." },
      { kind: "turn", turn: 1, is_error: false, cost_usd: 0.01, subtype: "success" },
    ];
    const rows = groupChat(items);
    expect(rows.map((r) => r.kind)).toEqual(["text", "subagent", "text", "turn"]);
    const sub = rows[1];
    if (sub.kind !== "subagent") throw new Error("not a subagent");
    expect(sub.name).toBe("reader");
    expect(sub.tools).toBe(3);
    expect(sub.ok).toBe(true);
    expect(sub.rows.map((r) => r.kind)).toEqual(["tool", "tool", "tool", "text"]);
    expect(sub.rows.every((r) => r.kind !== ("subagent" as string))).toBe(true);
    expect(rows[3]).toMatchObject({ kind: "turn", turn: 1, costUsd: 0.01 });
  });

  it("marks a subagent that failed or still works", () => {
    const working = groupChat([
      { kind: "tool_use", id: "task", name: "Task", input_preview: "not json" },
      { kind: "text", id: "x", part: 0, text: "…", parent_tool_use_id: "task" },
    ]);
    expect(working[0]).toMatchObject({ kind: "subagent", name: "Task", ok: null, tools: 0 });
    const failed = groupChat([
      { kind: "tool_use", id: "task", name: "Task", input_preview: "{}" },
      { kind: "tool_use", id: "r", name: "Read", input_preview: "{}", parent_tool_use_id: "task" },
      { kind: "tool_result", tool_use_id: "task", is_error: true, output_preview: "boom" },
    ]);
    expect(failed[0]).toMatchObject({ ok: false, tools: 1, output: "boom" });
  });

  it("formats time left", () => {
    expect(msUntil(null, 0)).toBeNull();
    expect(msUntil("1970-01-01T00:00:05Z", 1000)).toBe(4000);
    expect(msUntil("1970-01-01T00:00:00Z", 5000)).toBe(0);
    expect(formatSpan(65_000)).toBe("1m 05s");
    expect(formatSpan(4200)).toBe("4s");
    expect(formatSpan(null)).toBe("—");
  });

  it("assembles a run longer than one page", async () => {
    const run = Array.from({ length: 7 }, (_, i) => ({ seq: i + 1, line: `l${i + 1}` }));
    const calls: number[] = [];
    const page = async (after: number, limit: number) => {
      calls.push(after);
      return run.filter((l) => l.seq > after).slice(0, limit);
    };
    const all = await readAllPages(page, 0, 3);
    expect(all.map((l) => l.seq)).toEqual([1, 2, 3, 4, 5, 6, 7]);
    expect(calls).toEqual([0, 3, 6]);
    expect(await readAllPages(page, 7, 3)).toEqual([]);
  });
});

describe("toolInputSegments", () => {
  it("reads a whole JSON input as YAML and undoes a cut one's escapes", () => {
    expect(toolInputSegments('{"a":"x\\ny","b":1}').map((s) => s.text).join("")).toBe("a: |-\n  x\n  y\nb: 1\n");
    expect(toolInputSegments('{"a":"x\\ny\\u00e9\\\\…')).toEqual([{ text: '{"a":"x\nyé\\…', lang: "text" }]);
    expect(toolInputSegments("plain")).toEqual([{ text: "plain", lang: "text" }]);
  });
});
