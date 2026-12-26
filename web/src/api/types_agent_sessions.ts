// Agent sessions and the common chat model (roadmap Fáze 8) — mirrors `src/agent/chat.rs`,
// `src/model/agent_session.rs` and `src/server/api/agent_sessions_core.rs`.
import type { RunStatus } from "./types_runs";

export interface ChatAuthor {
  /** `user` or `script`. */
  kind: string;
  user_id?: string;
  script?: string;
}

/** One stored line of an agent run's `chat` (runner) or `input` (server) stream. */
export type ChatItem =
  | { kind: "user"; message_id: string; seq: number; author: ChatAuthor; part: number; text: string }
  | { kind: "text"; id: string; part: number; text: string; parent_tool_use_id?: string }
  | { kind: "tool_use"; id: string; name: string; input_preview: string; parent_tool_use_id?: string }
  | { kind: "tool_result"; tool_use_id: string; is_error: boolean; output_preview: string; parent_tool_use_id?: string }
  | { kind: "turn"; turn: number; subtype?: string; is_error: boolean; cost_usd?: number; duration_ms?: number }
  | { kind: "system"; model?: string; cli_version?: string; mcp_failed?: string[] };

export type SessionPhase = "starting" | "working" | "waiting_input" | "ended";

export interface SessionMessage {
  message_id: string;
  seq: number;
  author: { kind: string; user_id: string | null; run_id: string | null; script: string | null };
  text: string;
  truncated: boolean;
  run_id: string | null;
  delivered_at: string | null;
  answered_turn: number | null;
  cost_usd: number | null;
  created_at: string;
}

/** `GET /api/agents/{slug}/sessions/{id}`. */
export interface SessionView {
  session_id: string;
  agent: string;
  /** The current run's status, or `waiting_input` while it waits for a message. */
  status: RunStatus | "waiting_input" | SessionPhase;
  phase: SessionPhase;
  ended_by: string | null;
  turns: number;
  cost_usd: number;
  last_text: string | null;
  draft: boolean;
  idle_timeout_ms: number;
  idle_deadline_at: string | null;
  max_duration_ms: number | null;
  resumable_until: string | null;
  current_run: { run_id: string; started_at: string } | null;
  current_run_id: string | null;
  runs: string[];
  messages: SessionMessage[];
  value: unknown;
  created_at: string;
  updated_at: string;
  can_write: boolean;
}

/** A row of `GET /api/agents/{slug}/sessions`. */
export interface SessionSummary {
  id: string;
  agent_slug: string;
  phase: SessionPhase;
  ended_by: string | null;
  turns: number;
  cost_usd: number;
  last_text: string | null;
  started_by: string | null;
  started_by_script: string | null;
  current_run_id: string | null;
  resumable_until: string | null;
  created_at: string;
  updated_at: string;
}

export interface SessionStarted {
  session_id: string;
  run_id: string;
}

export interface MessageSent {
  message_id: string;
  seq: number;
  run_id: string | null;
  continued: boolean;
}
