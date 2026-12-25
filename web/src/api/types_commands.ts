// Commands (roadmap Fáze 4, Fáze 6) — mirrors `src/pack/command.rs` and `src/server/api/commands.rs`.
import type { ParamType, ScopeFields } from "./types";
import type { RunOutcome, RunStatus } from "./types_runs";

export interface PackCommandParam {
  name: string;
  type: ParamType;
  required?: boolean;
  default?: unknown;
  enum_values?: unknown[];
  description?: string;
  /** Every value must match this regular expression in full. */
  pattern?: string;
}

export interface PackCommand {
  description?: string;
  /** Shell lines run as one `/bin/sh -e` script; params arrive as environment variables. */
  script: string[];
  params: PackCommandParam[];
  /** Static environment — not a secret: it is versioned and shown in every diff. */
  env?: Record<string, string>;
  /** Variable -> instance (a `token` or `app` authorization) whose credential it receives. */
  env_from?: Record<string, string>;
  /** Which runners may run it (mandatory): every label must be on the runner. */
  runner: { labels: string[] };
  max_duration_ms: number;
  queue_ttl_ms: number;
  max_output_bytes: number;
}

export interface CommandView extends PackCommand, ScopeFields {
  slug: string;
}

export type CommandPreview =
  | { ok: true; argv: string[]; script: string[]; env: Record<string, string>; runner: { labels: string[] } }
  | { ok: false; error: string; param: string | null };

export interface CommandOutput {
  exit_code: number | null;
  signal: number | null;
  stdout: string;
  stderr: string;
  duration_ms: number;
  truncated: { stdout: boolean; stderr: boolean };
}

export interface CommandTestResult {
  run_id: string;
  status: RunStatus;
  outcome: RunOutcome | null;
  value: CommandOutput | null;
  exec: Record<string, unknown> | null;
  error: string | null;
  draft: boolean;
}
