// Wire shapes for the test-run and access-token routes — split from `types.ts` to keep each
// file under the 400-line cap. Re-exported through `@/api`.
import type { RunOutcome, RunStatus } from "./types_runs";

// --- Test-run routes (POST /api/api_calls/{slug}/test, /api/scripts/{slug}/test) -----------------
// A test run is an ordinary run (channel `test`). Raw upstream bodies only with `include_raw`.

export interface TestRunRequest {
  endpoint: string;
  /** Omitted: `{}`. */
  args?: Record<string, unknown>;
  include_raw?: boolean;
}

export interface ApiCallTestResult {
  run_id: string;
  status: RunStatus;
  outcome: RunOutcome | null;
  projected: unknown | null;
  raw: unknown | null;
  status_code: number | null;
  response_bytes: number | null;
  error: string | null;
}

export interface ScriptCallView {
  seq: number;
  api_call_slug: string;
  service_slug: string;
  status_code: number | null;
  response_bytes: number | null;
  raw: unknown | null;
  /** The tagged error the script saw for this call; set for a call refused before any HTTP request too. */
  error: ScriptCallError | null;
}

/** `{kind, message, status, ...}` — `status` is the upstream HTTP status, `null` when there was none. */
export interface ScriptCallError {
  kind: string;
  message: string;
  status: number | null;
  [extra: string]: unknown;
}

/** Present on failure: kind, message, and — when available — line/column/source snippet. */
export interface ScriptFailure {
  kind: string;
  message: string;
  line?: number;
  column?: number;
  snippet?: string;
}

export interface ScriptTestResult {
  run_id: string;
  status: RunStatus;
  outcome: RunOutcome | null;
  value: unknown | null;
  calls: ScriptCallView[];
  failure: ScriptFailure | null;
}

// --- Access tokens (POST/GET /api/tokens, DELETE /api/tokens/{id}) -------------------------------
// The self-serve counterpart to the CLI-issued token: lets a signed-in user mint their own MCP
// credential without shell access. `endpoints` holds slugs; empty means every endpoint.

export interface TokenCreateRequest {
  label: string;
  /** `space`: a space system token (admin only) — endpoints required, expiry required. */
  scope?: "space" | "personal";
  expires_in_days: number | null;
  endpoints: string[];
  /** Whether this token may reach the control plane at `/mcp`. Defaults to false server-side. */
  control_plane: boolean;
}

/** `token` is the plaintext — returned only from the create call, never again. */
export interface TokenCreateResponse {
  id: string;
  token: string;
  token_prefix: string;
  label: string;
  expires_at: string | null;
  endpoints: string[];
  control_plane: boolean;
}

export interface TokenView {
  id: string;
  /** `space` for a space system token. */
  scope: "space" | "personal";
  issued_by: string | null;
  token_prefix: string;
  label: string;
  created_at: string;
  last_used_at: string | null;
  expires_at: string | null;
  revoked_at: string | null;
  endpoints: string[];
  control_plane: boolean;
  tags: string[];
}
