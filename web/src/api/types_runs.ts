// Wire shapes of the run log (`GET /api/runs[/{id}]`) — split from `types.ts` to keep each file
// under the 400-line cap. Re-exported through `@/api`.
import type { ScopeFields } from "./types";

// --- Runs (the audit trail) ----------------------------------------------------------------------

/** How a finished run came out. */
export type RunOutcome = "ok" | "partial" | "error" | "denied" | "budget_exceeded" | "timeout";
/** A run's lifecycle (design §4). */
export type RunStatus =
  | "queued"
  | "dispatched"
  | "running"
  | "succeeded"
  | "failed"
  | "timed_out"
  | "cancelled"
  | "interrupted"
  | "expired";
export type RunChannel = "mcp" | "http" | "test" | "cli" | "nested" | "script" | "hook" | "schedule";
export type RunTargetKind = "api_call" | "script" | "endpoint" | "command" | "agent";

export interface RunSummaryView extends ScopeFields {
  id: string;
  /** Who started the run; null for the CLI. */
  initiator_user_id: string | null;
  /** Null for a hook's or schedule's run, which targets a script directly (Fáze 3). */
  endpoint_slug: string | null;
  tool_name: string;
  target_kind: RunTargetKind;
  target_slug: string;
  status: RunStatus;
  /** Null while the run is going, and for a run that never came to an outcome (cancelled). */
  outcome: RunOutcome | null;
  /** The run this one is a child of (a nested tool, an `endpoint()` call). */
  parent_run_id: string | null;
  channel: RunChannel;
  calls_made: number;
  bytes_in: number;
  pages_fetched: number;
  created_at: string;
  finished_at: string | null;
}

export interface RunCallView {
  /** Input index of a fan-out, not completion order — never re-sort this. */
  seq: number;
  api_call_slug: string;
  service_slug: string;
  method: string;
  url_redacted: string;
  headers_redacted: unknown | null;
  status_code: number | null;
  response_bytes: number | null;
  response_truncated: boolean;
  error: string | null;
  /** The upstream's own (redacted) response body for this call, straight from the audit row. */
  raw: unknown | null;
}

export type RunCallerKind =
  | "session"
  | "oauth"
  | "idp_token"
  | "service_token"
  | "cli"
  | "hook"
  | "schedule";

/** The tagged, structured error one failed batch item carries — built by
 * `runtime::partial::ItemOutcome::error_object`, the single place that also builds a script's
 * own per-item `error` (`script::bridge::entry_to_json`), so this and what a script sees for the
 * same failure never disagree on `kind`. Not an exhaustive union: `kind` is an open, growing set
 * of string tags mirroring `DispatchError`'s variants (`"http_status"`, `"not_declared"`, ...)
 * plus `"budget_exceeded"`; each kind carries its own extra fields alongside `message`
 * (`status`/`reason`/`detail` on `http_status`; `axis`/`attempted` on `budget_exceeded`; ...). */
export interface RunErrorObject {
  kind: string;
  /** Always present, redacted, human-readable — but `kind` is what a caller should branch or
   * filter on, not this. */
  message: string;
  [field: string]: unknown;
}

/** One failed item of a run's `errors[]` envelope — `runtime::recorder::errors_json`. */
export interface RunItemError {
  index: number;
  /** The failed item's own label from the fan-out input — stable across repeat runs of the same
   * input shape, unlike `error`'s message text. */
  name: string;
  error: RunErrorObject;
}

/** Why the run itself failed (no `index`): its script's error, `output_schema_violation`, a job's
 * verdict, a cancel or the watchdog — `runtime::body::Body::run_level_error`, `runtime::run::drive`. */
export interface RunLevelError {
  kind: string | null;
  message: string;
}

/** One entry of a run's `errors[]` envelope: the failed items, then any run-level entry. */
export type RunErrorEntry = RunItemError | RunLevelError;

/** `runtime::budget::snapshot_json` — the ceilings that applied to this run and what it actually
 * used against each. A `max_*` of `null` means that axis had no ceiling. */
export interface RunBudgetSnapshot {
  max_calls: number | null;
  max_bytes: number | null;
  max_pages: number | null;
  wall_clock_ms: number | null;
  calls_used: number;
  bytes_used: number;
  pages_used: number;
}

export interface RunTimings {
  elapsed_ms: number;
}

export interface RunDetailView extends RunSummaryView {
  caller_kind: RunCallerKind;
  caller_id: string;
  request_id: string;
  /** The run's frozen wall-clock start (`runtime::budget::BudgetMeter::execution_start`) — what
   * makes a script built on `execution_start()` replayable from this record. */
  execution_start: string;
  /** The full compiled definition as it executed. Definitions are mutable and last-write-wins,
   * so this is the only record of what the tool looked like at this moment. */
  definition_snapshot: unknown;
  definition_digest: string;
  input_redacted: unknown;
  output_redacted: unknown | null;
  /** The envelope — or one bare run-level object for a run the server ended outside its body (a
   * lost or revoked runner); `lib/runErrors` reads both as a list. */
  errors: RunErrorEntry[] | RunLevelError | null;
  budget_snapshot: RunBudgetSnapshot | null;
  timings: RunTimings | null;
  deadline_at: string;
  cancel_requested_at: string | null;
  /** The hook delivery or schedule firing the run served (Fáze 3). */
  trigger_event_id: string | null;
  /** The first `write` dispatch in its tree — a hook delivery is not retried past it. */
  first_write_at: string | null;
  /** What a command's process did (Fáze 4, 6): the runner, exit code, signal, kill reason, byte counts. */
  exec: Record<string, unknown> | null;
  /** What a command's or agent's run was given (issue #51); `null` for any other run or one
   * from before m0019. Every secret is `***` (an env value) or a flag (`authenticated`); free
   * text may end {@link INPUT_TRUNCATED} (or, recorded before #72, be {@link INPUT_CONTAINS_SECRET}). */
  inputs: RunInputs | null;
  calls: RunCallView[];
  /** Child runs this caller may read, oldest first. */
  children: RunSummaryView[];
}

/** A free-text field (prompt, system prompt, script, env value, checkout URL) that held a secret
 * under 8 bytes, replaced whole — only in records from before #72, which stopped hiding them. */
export const INPUT_CONTAINS_SECRET = "*** (contains a secret)";
/** `runtime::run_inputs::STATE`: a command's script-state variable (`SY_STATE_*`), value hidden. */
export const INPUT_STATE = "<state>";
/** `runtime::run_inputs::TRUNCATED`: ends a free-text field cut at 64 KiB (marker included). */
export const INPUT_TRUNCATED = "… (truncated)";

/** How a setup step ended, as the runner reported it (protocol v4); `exit_code: null` and not
 * `timed_out`: killed by a signal, or never started (a bad path or ref, a failed spawn) — or,
 * with `interrupted`, still running when the run was cancelled, timed out or lost its runner
 * (the server's mark, #59). */
export interface RunSetupResult {
  exit_code: number | null;
  timed_out: boolean;
  /** The step was running when the run's lease ended early. */
  interrupted?: boolean;
  duration_ms: number;
  /** A successful checkout's commit (40 or 64 hex digits). */
  commit?: string;
}

export type RunSetupInput =
  | {
      kind: "checkout";
      path: string;
      url: string;
      git_ref: string;
      depth: number | null;
      username: string | null;
      /** The checkout sent an instance's credential (never shown). */
      authenticated: boolean;
      result?: RunSetupResult;
    }
  | {
      kind: "run";
      cwd: string;
      script: string | null;
      env: Record<string, string>;
      max_duration_ms: number;
      result?: RunSetupResult;
    };

/** What the server did to one recorded value: `masked` (`***`), `state` ({@link INPUT_STATE}),
 * `secret` ({@link INPUT_CONTAINS_SECRET}, records from before #72), `truncated` (ends {@link INPUT_TRUNCATED}). */
export type RunInputMark = "masked" | "state" | "secret" | "truncated";

interface RunInputsBase {
  /** JSON pointer (RFC 6901, e.g. `/prompt`, `/env/NAME`, `/setup/1/env/NAME`) → what the
   * server replaced there. The only reliable marker signal: a value that merely reads like a
   * marker (a param `<state>`) is not listed. Absent on records from before round 3 of #51. */
  marks?: Record<string, RunInputMark>;
  setup: RunSetupInput[];
  /** Setup and main process together. */
  max_duration_ms: number;
  /** The process environment; a masked variable's value is `***`, a script-state variable's
   * {@link INPUT_STATE}. */
  env: Record<string, string>;
}

export interface CommandRunInputs extends RunInputsBase {
  kind: "command";
  /** The rendered `/bin/sh -e -c` script. */
  script: string | null;
  state_file: boolean;
}

export interface AgentRunInputs extends RunInputsBase {
  kind: "agent";
  /** The prompt the CLI received (the template rendered with the params, or the override). */
  prompt: string;
  system_prompt: string | null;
  model: string;
  effort: string | null;
  /** Decimal text. */
  max_budget_usd: string;
  permission_mode: string;
  allowed_tools: string[];
  disallowed_tools: string[];
  /** Workspace-relative paths of the files written (`.claude/skills/**`, `.claude/agents/*.md`). */
  files: string[];
  /** Endpoint slug → the tools the agent reaches there. */
  reach: Record<string, string[]>;
  session: { session_id: string; resumed: boolean } | null;
}

export type RunInputs = CommandRunInputs | AgentRunInputs;

/** One line of a command run's live output (`GET /api/runs/{id}/output`, Fáze 6), masked. */
export interface RunOutputLine {
  seq: number;
  stream: "stdout" | "stderr" | "agent" | "chat" | "input";
  line: string;
}
