//! switchyard — MCP Tool Factory.
//!
//! Turns curated HTTP API calls into MCP tools. A human defines a [`model::Service`], an
//! [`model::AuthProvider`], [`model::ApiCall`]s and [`model::ScriptDef`]s; an
//! [`model::EndpointDef`] selects a subset of them by tag expression; an agent connects over
//! MCP and sees only that subset.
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
//! | I1 | A script never performs HTTP. It can reach only the api_calls it declared, intersected with what its endpoint exposes. | [`runtime::dispatch`] |
//! | I2 | The set of origins an endpoint can reach is computable statically, before execution. | [`resolve::origins`] |
//! | I3 | A param value is always a leaf: it can never alter the request's origin, path structure (nor leave the service's `base_url` path prefix), method, or any header outside the parameterisable-header allowlist. | [`http::url_template`], [`http::bind`] |
//! | I4 | A credential has no path to a `String` that reaches a model-visible surface. | [`secret::Secret`] (no `Display`/`Serialize`), [`http::redact`] |
//! | I5 | The auth-provider-to-origin binding is set by a human. An agent can neither propose nor change it. | [`resolve::auth_bind`], `pub(crate)` writes in [`store`] |
//! | I6 | Budgets (calls, bytes, wall clock, pages) are enforced by the runtime, never by the script. | [`runtime::budget`] |
//!
//! I7 (deterministic execution) is **retired** (roadmap Fáze 1): Rune objects have no stable
//! iteration order, and a script may read the clock (`now()`) and the state store. What survives
//! is mechanical and unconditional — fan-out results land in input order (`run_calls.seq`),
//! budgets are committed in index order ([`runtime::fanout`], [`runtime::budget`]) — and the
//! crate-wide `BTreeMap`/`BTreeSet` convention, so generated schemas, packs and digests stay
//! byte-stable. Older comments that cite "I7" for an ordering property mean exactly this.
//!
//! I4 is about *leaking*, not about *persistence*. Two columns hold a usable secret, both sealed
//! with AES-256-GCM (`secret::Keyring`, `SY_SECRET_KEYS`): `auth_providers.credential_value`
//! ([`model::CredentialSource::Stored`], a personal provider's own credential) and
//! `grants.refresh_token` (the login IdP's refresh token). The server's own tokens, sessions and
//! passwords are stored only as hashes, and the OIDC client secret is environment-only. What I4
//! guarantees is that a stored value is write-only from every surface: [`store`] hands it back
//! only as a [`secret::Secret`] (no `Display`, `Serialize` or `Deref`; it leaves only into a
//! sensitive outgoing header, into the IdP token-request form body via
//! `Secret::expose_for_token_request`, or sealed back into its own column), the
//! read/write API reports only `has_stored_credential`, no control-plane MCP tool can read,
//! create or modify an auth provider or any credential (endpoint views expose only the slugs of
//! the providers an endpoint is scoped to), a [`pack`] carries no auth providers at all, and a
//! run's definition snapshot holds no auth provider either (no service, api_call or script has a
//! credential field).
//!
//! Time enters a script through two deliberately separate doors: [`script::dates`]'s
//! `execution_start()`, frozen for the run, and `now()`, the live wall clock. A script built only
//! on the former (and no state) is replayable from its run record; the choice is visible in the
//! script's own source.
//!
//! I1 extends to the script state store: a script reaches its scope's `state_entries` only
//! through the `state_*` host functions ([`script::state`]), never the database itself.
//!
//! `plan.md`'s I8 (versioned, immutable definitions) is deliberately **not** implemented.
//! Definitions are mutable and last-write-wins; the history lives in the run log, where each
//! run stores a complete snapshot of the definition that actually executed.

pub mod authz;
pub mod cli;
pub mod config;
pub mod credential;
pub mod db;
pub mod entity;
pub mod http;
pub mod migration;
pub mod model;
pub mod observe;
pub mod pack;
pub mod project;
pub mod resolve;
pub mod runtime;
pub mod schema;
pub mod script;
pub mod secret;
pub mod server;
pub mod store;
pub mod version;
