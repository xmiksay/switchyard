// Commands (roadmap Fáze 4, Fáze 6) — mirrors `src/pack/command.rs` and `src/server/api/commands.rs`.
import type { Access, ParamType, ScopeFields } from "./types";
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
  /** Scope variables (Fáze 12: secrets of the command's own scope) it receives, by name. */
  vars?: string[];
  /** Which runners may run it (mandatory): every label must be on the runner; with an `image` it
   *  runs in a k8s Job of that image instead, and only there (Fáze 9). */
  runner: { labels: string[]; image?: string };
  max_duration_ms: number;
  queue_ttl_ms: number;
  max_output_bytes: number;
  /** Steps run in the workspace before the script (Fáze 7). */
  setup?: SetupStep[];
  /** JSON Schema of `$SY_RESULT` (mandatory; `{}` accepts anything, `null` when not written). */
  output_schema: Record<string, unknown> | boolean;
  /** State keys read as `SY_STATE_*` variables and written through `$SY_STATE`. */
  state?: { read?: string[]; write?: string[] };
  /** Declared access (#52): absent = `write` (the server sends it only when `read`). */
  access?: Access;
}

/** A setup step (Fáze 7): a git checkout with an instance's credential, or shell lines. */
export type SetupStep =
  | {
      checkout: {
        url: string;
        ref: string | { param: string };
        path: string;
        depth?: number;
        auth?: string;
        username?: string;
      };
    }
  | { run: { script: string[]; cwd?: string; env?: Record<string, string>; vars?: string[]; max_duration_ms: number } };

export interface CommandView extends PackCommand, ScopeFields {
  slug: string;
  tags: string[];
}

export type CommandPreview =
  | { ok: true; argv: string[]; script: string[]; env: Record<string, string>; runner: { labels: string[]; image?: string } }
  | { ok: false; error: string; param: string | null };

/** What a command's process did, in the run's detail (`runs.exec`) — never in its value. */
export interface CommandExec {
  exit_code?: number | null;
  signal?: number | null;
  stdout?: string | null;
  stderr?: string | null;
  duration_ms?: number;
  error_kind?: string;
  truncated?: { stdout: boolean; stderr: boolean };
  [key: string]: unknown;
}

export interface CommandTestResult {
  run_id: string;
  status: RunStatus;
  outcome: RunOutcome | null;
  /** `$SY_RESULT`, checked against the output schema — what every caller gets. */
  value: unknown;
  exec: CommandExec | null;
  error: string | null;
  draft: boolean;
}
