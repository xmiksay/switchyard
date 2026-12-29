//! switchyard — MCP Tool Factory.
//!
//! Turns curated HTTP API calls into MCP tools. A human defines a [`model::Service`] and its
//! [`model::ApiCall`]s, binds the service to an [`model::Authorization`] as an
//! [`model::Instance`], and writes [`model::ScriptDef`]s; an [`model::EndpointDef`] lists the
//! instances and scripts it exposes; an agent connects over MCP and sees only those tools.
//!
//! # The shape of the crate
//!
//! There is a compile step between "rows in Postgres" and "execution":
//! [`resolve::EndpointPlan`]. Rows (or an imported YAML pack) become a validated, immutable
//! plan, and only then can an executor exist. Every statically checkable invariant is checked
//! *once*, in [`resolve`], before anything can send a request. The executor re-checks the cheap
//! ones at send time as defence in depth, but it never *computes* them.
//!
//! The consequence worth protecting: `sea_orm` is a dependency of exactly three modules —
//! [`entity`], [`migration`] and [`store`]. Stores return [`model`] types, never `entity::Model`.
//! Everything above them is pure over hand-built structs and unit-testable with no database.
//!
//! # Invariants
//!
//! | # | Invariant | Enforced in |
//! |---|---|---|
//! | I1 | A script never performs HTTP. It can reach only the methods of the instances in its manifest, as planned under its endpoint's write ceiling, and the tools of the endpoints in its `endpoints` manifest, as those endpoints expose them (a child run, roadmap 2d), and the commands in its `commands` manifest (a child run, Fáze 4), and the agents in its `agents` manifest (`agent()` / `agent_status()`, a detached run and a read of one, Fáze 7). A script declared `read` reaches none of them that is declared `write` (issue #52). | [`runtime::dispatch`], `runtime::child`, `runtime::script_command`, `runtime::script_agent` |
//! | I2 | The set of origins an endpoint can reach is computable statically, before execution. | [`resolve::origins`] |
//! | I3 | A param value is always a leaf: it can never alter the request's origin, path structure (nor leave the service's `base_url` path prefix), method, or any header outside the parameterisable-header allowlist. A command's argument is only ever an environment variable of its name — never text of the script (Fáze 6/O1). | [`http::url_template`], [`http::bind`], [`command::render`] |
//! | I4 | A credential has no path to a `String` that reaches a model-visible surface. Three deliberate exits to a process, each leaving the server only in that runner's `lease` frame and each masked in the output by the runner and again by the server, even across the cut, live lines too: a command's or agent's `vars` put the scope variables it names (sealed in `scope_vars`, write-only, Fáze 12) into its environment; a setup `checkout` puts its instance's token only into that git process's `GIT_CONFIG_*` environment as an `extraHeader` — never `.git/config`, a later step or the agent (Fáze 7); an agent's `sy_run_…` run token goes only into the agent's environment (`SY_RUN_TOKEN`), stored as sha256 in `runs.run_token_hash`, valid only while its run is `dispatched`/`running` and only on its endpoints (Fáze 7). | [`secret::Secret`] (no `Display`/`Serialize`), [`http::redact`], [`http::PathPrefix`] (a path-prefix credential lives only in the wire URL, Fáze 5), [`command::output`], [`exec::checkout`], [`runtime::agent`], `server::run_token` |
//! | I5 | The instance ↔ origin binding (which credential goes where) is set by a human. An agent can neither propose nor change it. | `resolve::instance_bind`, `pub(crate)` writes in [`store`] |
//! | I6 | Budgets (calls, bytes, wall clock, pages) are enforced by the runtime, never by the script; no run outlives `SY_RUN_MAX_DURATION` except a command run (also one reached through a nested endpoint) or an agent run, whose window is its `queue_ttl` + `max_duration` (capped by `SY_COMMAND_MAX_DURATION`) + grace + the runner's lease TTL (Fáze 4, 6); an agent run's window is its `queue_ttl` + `max_duration` (capped by `SY_AGENT_MAX_DURATION`) + grace + the lease TTL, and a tool call on its run token never outlives the agent run's `deadline_at` (Fáze 7); no child run outlives its parent (2d) — except the one detached child, a script's `agent()` run, which outlives the script and is cancelled, swept and streamed as a root of its own (Fáze 7); a hook bounds its body, its queue and its runs at once (`max_payload_bytes`, `max_pending`, `max_concurrent`, Fáze 3); a command has a mandatory `max_duration` and `queue_ttl`, bounded output, runs only on a runner (at most its capacity at once), and its process group is killed at the deadline or when its run is dropped (`cancel`); a lease no heartbeat renews ends the run `interrupted` (Fáze 4, 6). | [`runtime::budget`], [`runtime::run`], [`runtime::agent`], `runtime::script_agent`, [`store::RunStore`] (`root_of`), [`server::triggers`], [`exec`] |
//!
//! I7 (deterministic execution) is **retired** (roadmap Fáze 1): Rune objects have no stable
//! iteration order, and a script may read the clock (`now()`) and the state store. What survives
//! is mechanical and unconditional — fan-out results land in input order (`run_calls.seq`),
//! budgets are committed in index order ([`runtime::fanout`], [`runtime::budget`]) — and the
//! crate-wide `BTreeMap`/`BTreeSet` convention, so generated schemas, packs and digests stay
//! byte-stable. Older comments that cite "I7" for an ordering property mean exactly this.
//!
//! I4 is about *leaking*, not about *persistence*. Four columns hold a usable secret, all sealed
//! through the [`secret::SecretBackend`] (AES-256-GCM `secret::Keyring`, `SY_SECRET_KEYS`):
//! `authorizations.credential` (a `token` authorization's value), `external_apps.client_secret`,
//! `grants.refresh_token` (the login IdP's refresh token of a session or MCP grant) and
//! `hooks.secret` (Fáze 3: only the intake opens it, to verify a delivery; views report
//! `has_secret`, and neither the signature nor the token header is ever stored). The
//! server's own tokens, sessions and passwords are stored only as hashes, and the login IdP's
//! client secret is environment-only. A stored value is write-only from every surface: [`store`]
//! hands it back only as a [`secret::Secret`] (no `Display`, `Serialize` or `Deref`; it leaves only
//! into a sensitive outgoing header, into a token-request form body via
//! `Secret::expose_for_token_request`, or sealed back into its own column), the read/write API
//! reports only `has_credential` / `has_client_secret`, the MCP control plane only lists
//! instance and authorization metadata, a [`pack`] carries no authorization at all, and a run's
//! definition snapshot records an instance only by its authorization's slug and kind. Minted
//! tokens live in memory only (`credential::TokenCache`).
//!
//! Time enters a script through two deliberately separate doors: [`script::dates`]'s
//! `execution_start()`, frozen for the run, and `now()`, the live wall clock. A script built only
//! on the former (and no state) is replayable from its run record; the choice is visible in the
//! script's own source.
//!
//! I1 extends to the script state store: a script reaches its scope's `state_entries` only
//! through the `state_*` host functions ([`script::state`]), never the database itself.
//!
//! `plan.md`'s I8 (versioned, immutable definitions) holds for the **shared space** (roadmap 2c,
//! [`versioning`]): live tables hold only approved versions, a change is a pending version pinned
//! to its dependencies' versions, a change set switches in one transaction, and a run records the
//! version ids it ran on. Personal definitions stay mutable and last-write-wins; each run's
//! complete definition snapshot is their history.

pub mod agent;
pub mod authz;
pub mod cli;
pub mod command;
pub mod config;
pub mod credential;
pub mod db;
pub mod entity;
pub mod exec;
pub mod http;
pub mod k8s;
pub mod migration;
pub mod model;
pub mod observe;
pub mod pack;
pub mod plugin;
pub mod project;
pub mod resolve;
pub mod runner;
pub mod runtime;
pub mod schema;
pub mod script;
pub mod secret;
pub mod server;
pub mod setup;
pub mod store;
pub mod trigger;
pub mod version;
pub mod versioning;
