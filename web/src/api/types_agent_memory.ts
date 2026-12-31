// An agent's memory (#65) — mirrors `src/server/api/agent_memory_views.rs`. Session `/api` only.
import type { ScopeFields } from "./types";

/** Who wrote a file or a change: a run of the agent, or a person (by id; the API names no one). */
export type MemoryBy = { kind: "run"; run_id: string } | { kind: "user"; user_id: string | null };

export interface MemoryLimits {
  max_files: number;
  max_bytes: number;
}

export interface MemoryFileView {
  /** The slug, without `.md`. */
  file: string;
  /** Line 1's brief. */
  h1: string | null;
  version: number;
  bytes: number;
  /** Holds merge markers from concurrent runs; a person's save or delete clears it. */
  conflict: boolean;
  updated_at: string;
  updated_by: MemoryBy;
  /** Only on a single file's read. */
  content?: string;
}

/** `GET /api/agents/{slug}/memory`. */
export interface MemoryOverview extends ScopeFields {
  agent: string;
  /** A draft layer's version id; `null`: the live memory. */
  layer: string | null;
  limits: MemoryLimits;
  usage: { files: number; bytes: number };
  /** The caller may edit, delete and acknowledge (presentation only: the server decides). */
  can_write: boolean;
  /** Unread changes of the live memory. */
  unread: number;
  /** `MEMORY.md` as a run starting now would get it. */
  index: string;
  files: MemoryFileView[];
}

export type MemoryChangeKind = "create" | "update" | "delete" | "conflict";

export interface MemoryChangeView {
  id: number;
  at: string;
  file: string;
  kind: MemoryChangeKind;
  version: number;
  base_version: number | null;
  by: MemoryBy;
  h1_before: string | null;
  h1_after: string | null;
  acknowledged: { by: string; at: string } | null;
  /** Only on a single change's read. */
  before?: string | null;
  after?: string | null;
}

/** `POST …/memory/changes/ack`: exactly one of the two. */
export type MemoryAckBody = { ids: number[] } | { through_id: number };

export interface MemoryUnreadAgent extends ScopeFields {
  slug: string;
  unread: number;
  conflicts: number;
}

/** `GET /api/memory/unread`: only agents whose memory the caller may write. */
export interface MemoryUnread {
  total: number;
  conflicts: number;
  agents: MemoryUnreadAgent[];
}
