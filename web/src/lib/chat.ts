// The flat chat of an agent run (roadmap Fáze 8, `docs/agents.md` "Zobrazení"): the stored
// `chat`/`input` lines parsed back into `ChatItem`s, then grouped into the rows the UI shows —
// a message, the assistant's text (its parts joined), a tool call (its result paired with it), a
// subagent (everything under its `parent_tool_use_id`, folded into one row expandable one level)
// and a turn's end as a separator. Pure: the components only render the rows.
import type { ChatAuthor, ChatItem } from "@/api";
import { toYamlSegments, type Segment } from "./yaml";
import { prettyJson } from "./lineDiff";

export type ToolRow = {
  kind: "tool";
  key: string;
  id: string;
  name: string;
  input: string;
  output: string | null;
  isError: boolean;
  /** Its result came. */
  done: boolean;
};

export type TextRow = { kind: "text"; key: string; text: string };

export type ChatRow =
  | { kind: "user"; key: string; seq: number; author: ChatAuthor; text: string }
  | TextRow
  | ToolRow
  | {
      kind: "subagent";
      key: string;
      id: string;
      name: string;
      /** Tool calls the subagent made. */
      tools: number;
      /** `null` while it works. */
      ok: boolean | null;
      output: string | null;
      rows: (ToolRow | TextRow)[];
    }
  | { kind: "turn"; key: string; turn: number; costUsd: number | null; isError: boolean; subtype: string | null }
  | { kind: "system"; key: string; model: string | null; cliVersion: string | null; mcpFailed: string[] };

/** A tool call's input as the row shows it (#50): the server's preview is the input's JSON text,
 * cut with `…` when long. Whole, it reads as YAML so a multi-line string shows as written; cut,
 * it cannot parse, and its JSON escapes are undone so it still reads as text. */
export function toolInputSegments(input: string): Segment[] {
  try {
    const value: unknown = JSON.parse(input);
    if (typeof value === "object" && value !== null) return toYamlSegments(value);
  } catch {
    // Cut (or not JSON at all): shown as text below.
  }
  return [{ text: unescapeJson(input), lang: "text" }];
}

/** A tool's (or subagent's) output preview for the read-only viewer (#59): an object or array
 * as formatted JSON, anything else — plain text, a preview cut short — as written. */
export function toolOutputView(output: string): { code: string; lang: "json" | "text" } {
  try {
    const value: unknown = JSON.parse(output);
    if (typeof value === "object" && value !== null) return { code: prettyJson(value), lang: "json" };
  } catch {
    // Not JSON, or cut: shown as text.
  }
  return { code: output, lang: "text" };
}

const JSON_ESCAPES: Record<string, string> = { n: "\n", t: "\t", r: "\r", b: "\b", f: "\f", '"': '"', "\\": "\\", "/": "/" };

function unescapeJson(s: string): string {
  return s.replace(/\\(?:u([0-9a-fA-F]{4})|(["\\/bfnrt]))/g, (_, hex: string | undefined, c: string | undefined) =>
    hex ? String.fromCharCode(parseInt(hex, 16)) : (JSON_ESCAPES[c ?? ""] ?? ""),
  );
}

/** Stored lines as chat items; a line that is not a chat item is skipped. */
export function parseChatLines(lines: string[]): ChatItem[] {
  const out: ChatItem[] = [];
  for (const line of lines) {
    try {
      const v = JSON.parse(line) as ChatItem;
      if (v && typeof v === "object" && typeof v.kind === "string") out.push(v);
    } catch {
      // Not a chat item (a broken or foreign line): the raw stream still has it.
    }
  }
  return out;
}

/** A subagent's name: the `subagent_type`/`description` of the tool call that started it. */
function subagentName(input: string, fallback: string): string {
  try {
    const v = JSON.parse(input) as Record<string, unknown>;
    for (const k of ["subagent_type", "description"]) {
      if (typeof v[k] === "string" && v[k]) return v[k] as string;
    }
  } catch {
    // A preview may be cut: no name in it.
  }
  return fallback;
}

/** The rows of a run's items, in order. */
export function groupChat(items: ChatItem[]): ChatRow[] {
  // Which tool calls started subagents, and every tool call's parent (to find the top one).
  const parentOf = new Map<string, string | undefined>();
  const parents = new Set<string>();
  for (const i of items) {
    if (i.kind === "tool_use") parentOf.set(i.id, i.parent_tool_use_id);
    if ("parent_tool_use_id" in i && i.parent_tool_use_id) parents.add(i.parent_tool_use_id);
  }
  const top = (id: string): string => {
    let cur = id;
    for (let hops = 0; hops < 32; hops++) {
      const up = parentOf.get(cur);
      if (!up) return cur;
      cur = up;
    }
    return cur;
  };
  const rows: ChatRow[] = [];
  const texts = new Map<string, TextRow>();
  const users = new Map<string, Extract<ChatRow, { kind: "user" }>>();
  // A message requeued after the idle race is written again to the next run's `input` stream.
  const userParts = new Set<string>();
  const tools = new Map<string, ToolRow>();
  const subagents = new Map<string, Extract<ChatRow, { kind: "subagent" }>>();
  const place = (row: ToolRow | TextRow, parent: string | undefined): void => {
    const sub = parent ? subagents.get(top(parent)) : undefined;
    if (sub) sub.rows.push(row);
    else rows.push(row);
  };
  items.forEach((i, n) => {
    switch (i.kind) {
      case "user": {
        const partKey = `${i.message_id}:${i.part}`;
        if (userParts.has(partKey)) break;
        userParts.add(partKey);
        const known = users.get(i.message_id);
        if (known) known.text += i.text;
        else {
          const row = { kind: "user" as const, key: `u${i.message_id}`, seq: i.seq, author: i.author, text: i.text };
          users.set(i.message_id, row);
          rows.push(row);
        }
        break;
      }
      case "text": {
        const known = texts.get(i.id);
        if (known) known.text += i.text;
        else {
          const row: TextRow = { kind: "text", key: `t${i.id}`, text: i.text };
          texts.set(i.id, row);
          place(row, i.parent_tool_use_id);
        }
        break;
      }
      case "tool_use": {
        if (parents.has(i.id) && !i.parent_tool_use_id) {
          const row = {
            kind: "subagent" as const,
            key: `s${i.id}`,
            id: i.id,
            name: subagentName(i.input_preview, i.name),
            tools: 0,
            ok: null,
            output: null,
            rows: [],
          };
          subagents.set(i.id, row);
          rows.push(row);
          break;
        }
        const row: ToolRow = {
          kind: "tool",
          key: `c${i.id}`,
          id: i.id,
          name: i.name,
          input: i.input_preview,
          output: null,
          isError: false,
          done: false,
        };
        tools.set(i.id, row);
        if (i.parent_tool_use_id) {
          const sub = subagents.get(top(i.parent_tool_use_id));
          if (sub) sub.tools += 1;
        }
        place(row, i.parent_tool_use_id);
        break;
      }
      case "tool_result": {
        const sub = subagents.get(i.tool_use_id);
        if (sub) {
          sub.ok = !i.is_error;
          sub.output = i.output_preview;
          break;
        }
        const tool = tools.get(i.tool_use_id);
        if (tool) {
          tool.output = i.output_preview;
          tool.isError = i.is_error;
          tool.done = true;
        }
        break;
      }
      case "turn":
        rows.push({
          kind: "turn",
          key: `turn${n}`,
          turn: i.turn,
          costUsd: i.cost_usd ?? null,
          isError: i.is_error,
          subtype: i.subtype ?? null,
        });
        break;
      case "system":
        rows.push({
          kind: "system",
          key: `sys${n}`,
          model: i.model ?? null,
          cliVersion: i.cli_version ?? null,
          mcpFailed: i.mcp_failed ?? [],
        });
        break;
    }
  });
  return rows;
}

/** Milliseconds until `iso` (never below 0), or `null`. */
export function msUntil(iso: string | null | undefined, now: number): number | null {
  if (!iso) return null;
  const t = Date.parse(iso);
  return Number.isNaN(t) ? null : Math.max(0, t - now);
}

/** `1m 05s` / `42s`. */
export function formatSpan(ms: number | null): string {
  if (ms === null) return "—";
  const s = Math.floor(ms / 1000);
  const m = Math.floor(s / 60);
  return m > 0 ? `${m}m ${String(s % 60).padStart(2, "0")}s` : `${s}s`;
}

/** Reads every page of a run's output after `afterSeq`: `page` fetches at most `limit` lines
 * after a seq, and a page shorter than `limit` is the last one. */
export async function readAllPages<L extends { seq: number }>(
  page: (afterSeq: number, limit: number) => Promise<L[]>,
  afterSeq: number,
  limit: number,
): Promise<L[]> {
  const all: L[] = [];
  let seq = afterSeq;
  for (;;) {
    const more = await page(seq, limit);
    all.push(...more);
    if (more.length < limit) return all;
    seq = more[more.length - 1].seq;
  }
}
