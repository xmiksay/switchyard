// Agents and skills (roadmap Fáze 7) — mirrors `src/agent/spec.rs` and `src/server/api/agents.rs`.
import type { ScopeFields } from "./types";
import type { PackCommandParam, SetupStep } from "./types_commands";
import type { RunOutcome, RunStatus } from "./types_runs";

export interface SkillSpec {
  description: string;
  /** The body of SKILL.md (after its front matter). */
  body: string;
  /** Relative path → text, beside SKILL.md. */
  files?: Record<string, string>;
}

export interface SkillView extends SkillSpec, ScopeFields {
  slug: string;
  tags: string[];
}

export interface SubagentSpec {
  description: string;
  prompt: string;
  model?: string;
  tools?: string[];
}

export interface AgentSpec {
  description?: string;
  runtime?: string;
  mode?: string;
  model: string;
  effort?: string;
  max_budget_usd: number;
  daily_budget_usd?: number;
  max_concurrent?: number;
  system_prompt?: string;
  prompt_template: string;
  params: PackCommandParam[];
  /** JSON Schema of the structured result (mandatory for a oneshot; a session has none). */
  output_schema?: Record<string, unknown> | boolean | null;
  endpoints?: string[];
  skills?: string[];
  subagents?: Record<string, SubagentSpec>;
  allowed_tools?: string[];
  disallowed_tools?: string[];
  permission_mode?: string;
  setup?: SetupStep[];
  /** Scope variables (Fáze 12) the process receives, by name — of the agent's own scope. */
  vars?: string[];
  runner: { labels: string[]; image?: string };
  max_duration_ms: number;
  queue_ttl_ms: number;
  max_output_bytes?: number;
  /** A session (Fáze 8): its process ends this long after a turn with no new message. */
  idle_timeout_ms?: number;
  /** A session: how long the runner keeps its workspace (default 24 h). */
  workspace_ttl_ms?: number;
  /** Memory limits (#65); absent: the defaults (`MEMORY_DEFAULTS`), so an older hash holds.
   * `max_files: 0` turns memory off. */
  memory?: { max_files?: number; max_bytes?: number };
}

export interface AgentView extends AgentSpec, ScopeFields {
  slug: string;
  tags: string[];
}

export interface AgentArgs {
  prompt?: string;
  skill?: string;
  vars?: Record<string, unknown>;
}

export type AgentPreview =
  | {
      ok: true;
      prompt: string;
      files: Record<string, string>;
      setup: unknown;
      model: string;
      permission_mode: string;
      allowed_tools: string[];
      disallowed_tools: string[];
      endpoints: string[];
      runner: { labels: string[]; image?: string };
      env: Record<string, string>;
    }
  | { ok: false; error: string; param?: string | null };

export interface AgentTestResult {
  run_id: string;
  /** A session agent's test started this session (Fáze 8); the rest is then absent. */
  session_id?: string;
  status: RunStatus;
  outcome: RunOutcome | null;
  value: unknown;
  exec: Record<string, unknown> | null;
  error: string | null;
  cost_usd: number | null;
  draft: boolean;
}
