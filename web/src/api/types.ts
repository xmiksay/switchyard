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
  /** Tag slugs (#53), sorted; absent on a create/update answer — refetch after a save. */
  tags: string[];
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
  /** Tag slugs (#53), sorted; absent on a create/update answer — refetch after a save. */
  tags: string[];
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
  /** `path_prefix` (token only): the credential goes into the path (`/bot{token}`), never a log. */
  placement?: "header" | "path_prefix";
  expires_at?: string | null;
}
/** A write body: `credential` (a token value) is write-only; absent keeps the stored one. */
export interface AuthorizationWrite extends AuthorizationDef {
  credential?: string;
}
export interface AuthorizationView extends AuthorizationDef, ScopeFields {
  slug: string;
  /** Tag slugs (#53), sorted; absent on a create/update answer — refetch after a save. */
  tags: string[];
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
  /** Tag slugs (#53), sorted; absent on a create/update answer — refetch after a save. */
  tags: string[];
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
  description?: string;
}
export interface ApiCallView extends PackApiCall, ScopeFields {
  slug: string;
  /** Tag slugs (#53), sorted; absent on a create/update answer — refetch after a save. */
  tags: string[];
}

export interface PackScript {
  source: string;
  params: PackParam[];
  /** The manifest: instances `api(instance, method, args)` may name. */
  instances: string[];
  /** Endpoints `endpoint(name, tool, args)` may name (2d); omitted when none. */
  endpoints?: string[];
  /** Commands `command(slug, args)` may run (Fáze 4, space scripts only); omitted when none. */
  commands?: string[];
  budgets: PackBudgets;
  description?: string;
  /** The JSON Schema the script's value must conform to (mandatory since Fáze 11; `{}` or `true`
   * = any, `false` = none). */
  output_schema: Record<string, unknown> | boolean;
  /** Declared access (#52): absent = `write` (the server sends it only when `read`). A `read`
   * script may dispatch nothing declared `write` and name no agent. */
  access?: Access;
}
export interface ScriptView extends PackScript, ScopeFields {
  slug: string;
  /** Tag slugs (#53), sorted; absent on a create/update answer — refetch after a save. */
  tags: string[];
}

// Both externally tagged: `{ "instance": "<slug>" }` / `{ "script": "<slug>" }`, and an alias
// target `{ "method": { "instance", "method" } }` / `{ "script": "<slug>" }`.
export type PackEndpointItem = { instance: string } | { script: string } | { endpoint: string } | { command: string };
export type PackAliasTarget =
  | { method: { instance: string; method: string } }
  | { script: string }
  | { endpoint_tool: { endpoint: string; tool: string } }
  | { command: string };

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
  /** Tag slugs (#53), sorted; absent on a create/update answer — refetch after a save. */
  tags: string[];
}

// --- Tags (#53) --------------------------------------------------------------------------------

/** A tag of the global store — `src/server/api/tags.rs`'s `TagView`. Admin-managed, not versioned. */
export interface Tag {
  slug: string;
  name: string;
  description: string;
  /** `#rrggbb` background; `null` is the theme's default tag colour. */
  color: string | null;
}

/** The kinds `PUT /api/object_tags/{kind}/{key}` tags; the key is the slug, a runner's or token's id. */
export type TagKind =
  | "service"
  | "api_call"
  | "instance"
  | "authorization"
  | "external_app"
  | "script"
  | "command"
  | "agent"
  | "skill"
  | "endpoint"
  | "hook"
  | "schedule"
  | "runner"
  | "token"
  // An installed plugin's name.
  | "plugin"
  // Path key `space:NAME` or `personal:NAME` (the caller's own).
  | "var";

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
  target_kind: "method" | "script" | "endpoint" | "command" | "agent";
  /** The api_call (method) or script slug; for a nested endpoint's tool, that endpoint. */
  target_slug: string;
  /** For a method: the instance it goes through; for a nested tool: its name there. */
  instance?: string;
  /** The declared access (always present; an agent is always `write`). */
  access: Access;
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
  /** May "save and approve" a space change at once (`?apply=true`, Fáze H). */
  can_apply: boolean;
  /** The k8s pool is configured (Fáze 9): a definition's `runner.image` can run. */
  k8s: boolean;
  /** Personal runners are on (`SY_PERSONAL_RUNNERS`): an owner manages — and tags — their own. */
  personal_runners: boolean;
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
