// Wire shapes for `/api/*`, mirrored field-for-field from `src/pack/mod.rs` (the `Pack*` types,
// which every CRUD DTO in `src/server/api/dto.rs` flattens `slug` onto) and from the read-only
// views in `src/server/api/{endpoints,runs,health,me}.rs`. Do not add a field that isn't actually
// serialized on the Rust side — this module is the contract the rest of the app trusts blindly.

export type Access = "read" | "write";

export type ParamType = "string" | "integer" | "number" | "boolean" | "string_array";

// `PackParamLocation` is a plain externally-tagged enum: unit variants serialize as a bare
// string, the one payload-carrying variant (`Body`) as `{ "body": "<json pointer>" }`.
export type ParamLocation = "path" | "query" | "header" | "local" | { body: string };

export interface PackParam {
  name: string;
  location: ParamLocation;
  /** Renamed from Rust's `ty` — the wire field is `type`. */
  type: ParamType;
  required: boolean;
  default?: unknown;
  /** Set by the definer; a caller can never supply or see this (`Param::is_model_visible`). */
  fixed?: unknown;
  enum_values?: unknown[];
  description?: string;
  position: number;
}

export type Cardinality = "one" | "many";

export interface PackProjectionField {
  name: string;
  path: string;
  cardinality: Cardinality;
  coerce?: ParamType;
}

export interface PackProjection {
  fields: PackProjectionField[];
}

// `PackPagination` is internally tagged on `kind`.
export type PackPagination =
  | { kind: "none" }
  | { kind: "cursor"; next_cursor_path: string; query_param: string };

export interface PackBudgets {
  max_calls?: number;
  max_bytes?: number;
  wall_clock_ms?: number;
  max_pages?: number;
  max_concurrency?: number;
}

// --- Scope (design §2) -----------------------------------------------------------------------

/** Where a definition lives: the shared space, or one user's personal space. */
export type ScopeKind = "space" | "personal";

/** The scope half of every definition view. `owner_id` is absent for a space object. */
export interface ScopeFields {
  scope: ScopeKind;
  owner_id?: string;
  /** A space object with a pending version (roadmap 2c): the view shows that draft. */
  pending?: DraftView;
}

/** What is pending on a space object — `src/server/api/drafts.rs`'s `DraftView`. */
export interface DraftView {
  version_id: string;
  /** `repinned`: only a dependency moved (the cascade). */
  state: "new" | "modified" | "deleted" | "repinned";
  author: string | null;
  updated_at: string;
}

export interface PackService {
  base_url: string;
  origin_allowlist: string[];
  default_headers: Record<string, string>;
  timeout_ms: number;
  max_concurrency: number;
  rate_limit_per_min?: number;
  max_response_bytes: number;
}
export interface ServiceView extends PackService, ScopeFields {
  slug: string;
}

/** A create body: `scope` defaults to `personal`; `space` (editor or admin) proposes a draft. */
export type Creatable<D> = D & { scope?: ScopeKind };

// --- Instances, authorizations, external apps (roadmap 2b) -------------------------------------
// Mirrors `src/server/api/{instances,authorizations,external_apps}.rs`. A credential or client
// secret is write-only: a read reports only whether one is set.

export interface InstanceDef {
  /** Required on a write; `null` on read means its service was deleted (broken). */
  service: string | null;
  /** `null` is the `none` authorization: the instance sends no credential. */
  authorization: string | null;
  scopes: string[];
  audience?: string | null;
  /** Human-set (I5); defaults to the service's origin. */
  bound_origin?: string;
}
export interface InstanceView extends InstanceDef, ScopeFields {
  slug: string;
  /** Its service was deleted: calls fail `service_deleted`. Repair (pick a service) or delete it. */
  broken: boolean;
}

export type AuthorizationKind = "delegated" | "app" | "token";
export type AuthorizationFlow = "obo" | "token_exchange" | "client_credentials";

export interface AuthorizationDef {
  kind: AuthorizationKind;
  flow?: AuthorizationFlow | null;
  /** The external app of an `app` authorization (`login` is implied for `delegated`). */
  app?: string | null;
  header_name: string;
  value_template: string;
  expires_at?: string | null;
}
/** A write body: `credential` (a token value) is write-only; absent keeps the stored one. */
export interface AuthorizationWrite extends AuthorizationDef {
  credential?: string;
}
export interface AuthorizationView extends AuthorizationDef, ScopeFields {
  slug: string;
  revoked_at: string | null;
  status: "active" | "expired" | "revoked";
  has_credential: boolean;
}

export type ClientAuth = "secret" | "federated";
export interface ExternalAppDef {
  issuer: string;
  client_id: string;
  client_auth: ClientAuth;
}
export interface ExternalAppWrite extends ExternalAppDef {
  client_secret?: string;
}
export interface ExternalAppView extends ExternalAppDef, ScopeFields {
  slug: string;
  kind: "oidc";
  has_client_secret: boolean;
}

export interface PackApiCall {
  service: string;
  method: string;
  path_template: string;
  query_fixed: Record<string, string>;
  body_template?: unknown;
  access: Access;
  idempotent: boolean;
  projection?: PackProjection;
  pagination: PackPagination;
  timeout_ms?: number;
  max_response_bytes?: number;
  params: PackParam[];
  tags: string[];
  description?: string;
}
export interface ApiCallView extends PackApiCall, ScopeFields {
  slug: string;
}

export interface PackScript {
  source: string;
  params: PackParam[];
  /** The manifest: instances `api(instance, method, args)` may name. */
  instances: string[];
  /** Endpoints `endpoint(name, tool, args)` may name (2d); omitted when none. */
  endpoints?: string[];
  budgets: PackBudgets;
  description?: string;
  tags: string[];
}
export interface ScriptView extends PackScript, ScopeFields {
  slug: string;
}

// Both externally tagged: `{ "instance": "<slug>" }` / `{ "script": "<slug>" }`, and an alias
// target `{ "method": { "instance", "method" } }` / `{ "script": "<slug>" }`.
export type PackEndpointItem = { instance: string } | { script: string } | { endpoint: string };
export type PackAliasTarget =
  | { method: { instance: string; method: string } }
  | { script: string }
  | { endpoint_tool: { endpoint: string; tool: string } };

export interface PackEndpoint {
  /** What the endpoint exposes: every method of an instance, a script, or every tool of a nested endpoint. */
  items: PackEndpointItem[];
  write_ceiling: Access;
  budgets: PackBudgets;
  instructions?: string;
  enabled: boolean;
  /** alias -> target: renames a tool's exposed name away from its own slug. */
  aliases: Record<string, PackAliasTarget>;
}
export interface EndpointView extends PackEndpoint, ScopeFields {
  slug: string;
}

// --- GET /api/endpoints/{slug}/plan -----------------------------------------------------------

export interface BudgetsView {
  max_calls: number | null;
  max_bytes: number | null;
  wall_clock_ms: number | null;
  max_pages: number | null;
  max_concurrency: number | null;
}

export interface ToolView {
  name: string;
  input_schema: JsonSchema;
  target_kind: "method" | "script" | "endpoint";
  /** The api_call (method) or script slug; for a nested endpoint's tool, that endpoint. */
  target_slug: string;
  /** For a method: the instance it goes through; for a nested tool: its name there. */
  instance?: string;
  budgets: BudgetsView;
}

export interface PlanView {
  slug: string;
  write_ceiling: Access;
  instructions: string | null;
  digest: string;
  /** The statically computed reachable-origin set (I2) — see `endpoints.rs`'s own doc. */
  origins: string[];
  budgets: BudgetsView;
  tools: ToolView[];
}

/** A generated JSON Schema document — rendered, not interpreted, so it stays untyped beyond this. */
export type JsonSchema = Record<string, unknown>;

// --- GET /api/health ---------------------------------------------------------------------------

export interface HealthView {
  version: string;
  commit: string;
  db_connected: boolean;
  migrations_applied: number;
  migrations_total: number;
  endpoint_count: number;
}

// --- GET /api/me ---------------------------------------------------------------------------------

export type Role = "member" | "editor" | "approver" | "admin";

export interface MeView {
  id: string;
  /** Informational for an OIDC account; the login name of a dev password account. */
  email: string | null;
  display_name: string | null;
  /** How the caller authenticated — a fact about the credential, not about the human. */
  kind: "session" | "oauth" | "idp_token" | "service_token" | "cli";
  /** The recognised roles of the permission snapshot. Presentation only: the server decides. */
  roles: Role[];
  /** The raw permission claim, exactly as the IdP (or a dev user) sent it. */
  perms: string[];
  login: "oidc" | "password";
}

// --- Runs (the audit trail) ----------------------------------------------------------------------

/** How a finished run came out. */
export type RunOutcome = "ok" | "partial" | "error" | "denied" | "budget_exceeded" | "timeout";
/** A run's lifecycle (design §4). */
export type RunStatus =
  | "queued"
  | "running"
  | "succeeded"
  | "failed"
  | "timed_out"
  | "cancelled"
  | "interrupted"
  | "expired";
export type RunChannel = "mcp" | "http" | "test" | "cli" | "nested" | "script";
export type RunTargetKind = "api_call" | "script" | "endpoint";

export interface RunSummaryView extends ScopeFields {
  id: string;
  /** Who started the run; null for the CLI. */
  initiator_user_id: string | null;
  endpoint_slug: string;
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

export type RunCallerKind = "session" | "oauth" | "service_token" | "cli";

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

/** One entry of a run's `errors[]` envelope — `store::run`/`runtime::recorder::errors_json`. */
export interface RunErrorEntry {
  index: number;
  /** The failed item's own label from the fan-out input — stable across repeat runs of the same
   * input shape, unlike `error`'s message text. */
  name: string;
  error: RunErrorObject;
}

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
  errors: RunErrorEntry[] | null;
  budget_snapshot: RunBudgetSnapshot | null;
  timings: RunTimings | null;
  deadline_at: string;
  cancel_requested_at: string | null;
  calls: RunCallView[];
  /** Child runs this caller may read, oldest first. */
  children: RunSummaryView[];
}

export interface RunFilterParams {
  endpoint?: string;
  status?: RunStatus;
  outcome?: RunOutcome;
  limit?: number;
  offset?: number;
}

// --- GET /api/grants?kind=mcp ------------------------------------------------------------------

/** An MCP client's delegation grant (2b): consented once, revocable here. Never a token. */
export interface GrantView {
  id: string;
  kind: "session" | "mcp";
  client_name: string | null;
  created_at: string;
  last_refreshed_at: string | null;
}
