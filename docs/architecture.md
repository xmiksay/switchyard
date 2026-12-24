# Architecture

## Stack

| | |
|---|---|
| Language | Rust 2024, single crate, modules only |
| Web | Axum 0.8 + Tokio |
| Persistence | SeaORM 1.1 + PostgreSQL |
| Upstream HTTP | reqwest 0.12 with a custom guarded DNS resolver |
| Scripting | Rune 0.14 (exact pin), async, `Context::with_config(false)` plus this crate's stdlib and host API |
| Projection | `serde_json_path` (RFC 9535) |
| Frontend | Vue 3 + TypeScript + Vite + Tailwind 4 + Pinia, embedded via `rust-embed` |
| Errors | `anyhow` above the model boundary, `thiserror` below it |
| Logging / CLI | `tracing` / `clap` |
| Release | `Dockerfile` (Node → Rust → `debian:bookworm-slim`), pushed to GHCR by `release.yml` on a `vX.Y.Z` tag |

## The central idea

There is a **compile step** between "rows in Postgres" and "execution": `resolve::EndpointPlan`.

```
rows (or an imported YAML pack)
        │
        ▼
   resolve::build_plan ───► every statically checkable invariant is decided HERE
        │                    I1 declared-calls  I2 reachable origins
        │                    I3 template compile  I5 auth↔origin binding
        │                    I6 budget folding
        ▼
  EndpointPlan (immutable, cached, generation-guarded)
        │
        ├──► server::mcp     tools/list, tools/call, invoke
        ├──► script          Rune, api() / api_many() / api_try() / state_*()
        └──► cli             switchyard call / script run
                 │
                 ▼
            runtime::Executor ──► http:: bind → guard → auth → send → body → project
                 │
                 ▼
            runs + run_calls (definition snapshot, redacted I/O, per-call timings)
```

The executor re-checks the cheap invariants at send time as defence in depth, but it never
*computes* them. A half-valid endpoint never serves: any failure in `resolve` fails the whole plan.

## Layering rule

`sea_orm` is a dependency of exactly three modules — `entity/`, `migration/`, `store/`. Stores
return `model::` types; an `entity::Model` must never escape `store/`.

Everything above that line (`resolve`, `runtime`, `http`, `script`, `schema`, `project`, `pack`) is
pure over hand-built structs and unit-testable with no database. That is what keeps the unit suite
fast and the integration suite small, and it is worth defending against convenience.

## Modules

| Module | Responsibility |
|---|---|
| `config` | Resolved process config. `from_env` → `from_lookup` seam so parsing is testable without touching the process environment. |
| `db` | Connection, and migrations run under a Postgres advisory lock (SeaORM takes none of its own, so two replicas would race). |
| `observe` | Tracing setup and the request span. Records no headers, ever. |
| `model` | Domain types. No `sea_orm`, no clock, no I/O. |
| `schema` | Generates the MCP `inputSchema` from the typed param list, and binds caller arguments against that list — never against the generated schema. |
| `http` | The upstream client. Where I2, I3 and I4 are physically enforced. |
| `secret` | `Secret`: no `Debug`/`Display`/`Serialize`, one `pub(crate)` exit into a sensitive `HeaderValue`. |
| `project` | Declarative JSONPath projection. |
| `resolve` | Rows → validated `EndpointPlan`. The invariant chokepoint. |
| `runtime` | Budgets, dispatch, fan-out, partial failure, the tagged `{kind, message, status}` error object (`error_object`) every failed call is described by, the audit record. |
| `script` | Rune: sandboxed engine (instruction budget, memory limit, wall-clock watchdog), the host API (`api`/`api_many`/`api_try`, `state_*`), the bridge from the VM's blocking thread to the run's task, the date/JSON/YAML/regex/text standard library. See [`docs/scripting.md`](scripting.md) for the full script-callable reference. |
| `store` | Per-aggregate façades over the database, including `StateStore` for the script state store. |
| `entity`, `migration` | SeaORM entities and in-crate migrations. |
| `pack` | Portable YAML export/import — carries no auth providers at all (an api_call names none of its own, and a pack has no `auth_providers` map either). |
| `server` | MCP data plane, OAuth 2.1 AS, the read-write admin JSON API (CRUD over every definition plus `POST /api/{api_calls,scripts}/{slug}/test`, `GET /api/endpoints/{slug}/plan`, `GET /api/endpoints/{slug}/pack`, `POST /api/packs/import`), embedded SPA. |
| `cli` | Local-process entry points, including everything an agent must never be able to do. |

## Auth model

Three `CallerKind` variants ([`Caller`](../src/server/identity.rs)), resolved four ways, and **no
admin/non-admin distinction among any of them** — `users.is_admin`, `assert_admin` and
`SCOPE_ADMIN` do not exist:

| Kind | Resolved from | Can reach |
|---|---|---|
| `Session` | the `sy_session` cookie (`server::login`, `server::login_oidc`), via `Caller`'s `FromRequestParts` impl | every route under `/api/*`, scoped to definitions it **owns** — full read/write, no narrower role |
| `Oauth` | an OAuth 2.1 access token (`server::auth::authenticate_mcp`'s OAuth branch), *not* through the extractor above | `/mcp/*` only — built by hand inside the MCP handler, never surfaced to `/api/*` |
| `ServiceToken` | a bearer token minted by `switchyard token mint` or `POST /api/tokens` | `/mcp/*` only, restricted to its granted endpoints (or every endpoint, if unrestricted) — never `/api/*` |
| `Cli` | running the `switchyard` binary directly | everything; a process that can run it already has full DB and credential access |

An OAuth-authenticated caller has its own `CallerKind::Oauth` tag rather than borrowing
`Session`. It briefly did share it, and that turned out to matter: every run recorded through
`/mcp` is stamped with a `RunCallerKind` derived from the caller, and with OAuth indistinguishable
from a cookie session at that point, the audit trail could not say which credential was actually
used. "Who invoked this" is one of the few questions a run log exists to answer.

The two are in any case never interchangeable: `Caller`'s `FromRequestParts` impl (what every
`/api/*` handler uses) resolves *exclusively* from the session cookie and never inspects
`Authorization`, so neither an OAuth bearer token nor a service token can construct an
`/api/*`-usable `Caller`. That is a structural property of the extractor rather than a check any
handler performs — and so not something a route added later can forget.

**Human login** is a server-rendered password form (`GET`/`POST /login`), an external OIDC provider
(`GET /login/oidc/start` / `.../callback`), or both — configured entirely through
`SY_OIDC_ISSUER`/`SY_OIDC_CLIENT_ID`/`SY_OIDC_CLIENT_SECRET` (all three or none; no client secret
ever lives in the database). A returning OIDC user is matched on `(issuer, subject)`, never email —
email is mutable provider-side data, so matching a *linked* account on it would let a changed email
hijack it. An account with no identity bound yet (a plain password account, or one pre-provisioned
with `switchyard user add --oidc-only`) is claimed on the first OIDC sign-in whose asserted email is
`email_verified: true` and matches exactly — safe specifically because that row has no identity to
take over yet. Login and OAuth consent are server-rendered, not SPA views (see
[Deliberate non-obvious choices](#deliberate-non-obvious-choices)).

**MCP clients authenticate two ways**, both resolved by `server::auth::authenticate_mcp`: an
OAuth 2.1 access token (this crate's own authorization server, `server::oauth` — RFC 9728/8414
discovery, RFC 7591 dynamic client registration, PKCE-S256-only authorization code grant, a
server-rendered consent screen, refresh with rotation and family-reuse detection) stands in for its
granting user's full session; a service token stands in only for itself, restricted to whatever
endpoints it was granted. Both are hashed at rest with sha256, never argon2 — a token is 244+ bits
of server-generated randomness, so a fast hash costs an attacker exactly as much as it costs the
server, and a KDF on every MCP call would tax every request for a property tokens already have for
free. Passwords go through argon2id instead, precisely because a human-chosen password lacks that
entropy floor.

## Data model

Five definition entities, each independently owned, plus identity, tokens and audit.

| Entity | Holds |
|---|---|
| `service` | Base URL, origin allowlist, rate limit, default headers, timeouts, concurrency. The thing that changes when a pack is shared. A path on the base URL (`https://host/api/v1`) is a prefix every api_call's `path_template` is appended to; a query string or fragment is rejected at write time. |
| `auth_provider` | Kind (bearer / api key / OAuth), the credential source — either the env **key name** or the value itself, held on the row for the per-owner case — declared scopes, and the origin it is bound to. `service_id` is `UNIQUE`: a service has at most one, and every api_call on it uses it — an api_call carries no auth reference of its own. |
| `api_call` | One operation: method, path template, typed params, projection, read/write class, idempotency, tags. |
| `script` | A Rune composition, its declared api_calls, its budgets. |
| `endpoint` | What an agent sees: a tag expression over api_calls and scripts, aliases, budgets, a read/write ceiling. |

Grouping is by **tags, many-to-many** — not a tree. A tag comes from the service, the domain and
the read/write class; an endpoint selects with an expression over them.

**`owner_id` is a real column** on `service`, `auth_provider`, `api_call`, `script`, `endpoint`,
`run` and `service_token` — not something inferred through a join. Each aggregate is independently
owned, so every store method filters on it directly. Slugs (`auth_provider.slug`, `api_call.slug`,
`script.slug`, `service.slug`, `endpoint.slug`) are `UNIQUE` **per owner** (`ux_*_owner_slug`), not
globally: two different people defining an endpoint called `demo` must both succeed. `tags` and its
two membership joins deliberately get **no** `owner_id` — a tag is a shared vocabulary, and
membership hangs off an already-owned row, so selecting by tag is scoped the moment the item it's
attached to is.

Identity and tokens: `users` (password hash and/or `oidc_issuer`/`oidc_subject`, no role column),
`sessions` (hashed browser session cookies), `service_tokens` + `service_token_endpoints` (a
token's per-endpoint grants — see [Deliberate non-obvious choices](#deliberate-non-obvious-choices)),
and the OAuth AS's own `oauth_clients`/`oauth_codes`/`oauth_tokens`/`oauth_consents`/
`oauth_consent_requests`.

**Exactly one column can hold a usable credential: `auth_providers.credential_value`** (migration
`m0009_stored_credentials`), the alternative to `credential_env_key` for the per-owner case — each
owner needs their own token for the same upstream, which a process-wide env var cannot express.
`credential_env_key` may only name an `SY_CRED_*` variable (`config::CREDENTIAL_PREFIX`): the
API rejects anything else on write and `Secret::load` refuses it at send time, so no user can
have the server send `DATABASE_URL` or the OIDC client secret upstream.
It is plaintext, so a database dump carries every stored upstream credential; that is an accepted
trade. Everything else credential-shaped is a hash (`users`, `sessions`, `service_tokens`,
`oauth_clients`, `oauth_codes`, `oauth_tokens`) or never touches the database (the OIDC client
secret).

I4 forbids a credential reaching a model-visible surface, not persistence, and a stored value is
write-only from every surface: the store reads it back only as a `secret::Secret` (no `Display`,
`Serialize` or `Deref`; its only exits are a sensitive outgoing header and its own column), the
`/api/auth_providers` reads return just `has_stored_credential`, no control-plane MCP tool can
read, create or modify an auth provider or any credential (`endpoint.list`/`endpoint.get` expose
only the slugs of the providers an endpoint is scoped to, and an `endpoint.plan` error can name a
provider slug and its `bound_origin` — never a credential), a pack carries no auth providers at
all, and a run's definition snapshot holds none either. `script_api_calls` is I1's declarative half.

List-valued columns (`origin_allowlist`, `scopes`, `redirect_uris`) are **`JSONB`, not `TEXT[]`**.
SeaORM's Postgres array support sits behind a feature flag, and the schema is already JSONB-heavy
(`query_fixed`, `body_template`, `projection`, `pagination`, `errors`, `definition_snapshot`), so
one representation for every structured column is the simpler thing to hold in your head. These
lists are always read whole and never queried by element, so the GIN-indexability of a real array
buys nothing here. Switching later needs a migration — the two are wire-incompatible.

`runs` stores a full `definition_snapshot` of what actually executed plus a `definition_digest`.
Because definitions are mutable (see below), that snapshot is the *only* answer to "what did this
tool look like when it ran", so it carries the api_call/script, its params, its projection, the
service minus credentials, and the folded budgets. Each entry in a run's `errors` array carries a stable `kind` (`http_status`, `budget_exceeded`,
and the rest) beside its human-readable message — the same tag a script sees on a failed
`api_many` item, built by one shared function so the two cannot describe the same failure
differently. Without it the log could only be filtered by matching prose.

`run_calls.seq` is the **input** index of a
fan-out, never the completion index — the ordering guarantee that survived I7's retirement.

**`state_entries`** (migration `m0011_state`) is the script state store (design §5, *Stav*): one row
per `(owner_id, namespace, key)` with a `mode` (`value` — JSONB, readable; `hash` — an argon2id PHC
string, write and compare only), a `version` taken from the global `state_entry_version` sequence on every
write, so it never repeats for an address even after a delete or purge (compare-and-swap via
`state_cas`), and an optional `expires_at`. Until Fáze 2 introduces spaces, state is partitioned by
the owner of the endpoint plan a script runs on. Every write (`delete` included) holds a per-owner
`pg_advisory_xact_lock`, which makes the `SY_STATE_MAX_KEYS` limit exact and "create only if
absent" (`expected_version = 0`) race-free. Expired rows are invisible to reads and purged by the
retention sweep (`server::retention`). Limits: `SY_STATE_MAX_VALUE_BYTES` (64 KiB),
`SY_STATE_MAX_KEYS` (10 000 per owner), `SY_STATE_MAX_COMPARES` (10 argon2id operations per run: `state_compare` and hash-mode writes); every `state_*` call
also counts against the run's `max_calls`. State is data, not a definition — not versioned, not in
a pack, and not yet visible in the UI (that waits for Fáze 2's roles).

## Replaceable layers and contracts

Each layer below sits behind one interface so its implementation can be swapped without touching
the rest (design §11). The right-hand column is what the code has today; later roadmap phases fill
in the rest behind the same interface, never by widening it.

| Layer | Interface | Today | Replaceable by |
|---|---|---|---|
| execution | `Executor` | `runtime::Executor`, in-process on the server | runner daemon → k8s Job |
| agent | `AgentRuntime` | — (not built yet) | Claude Code first, other CLIs later |
| scripts | host API (`api`, `endpoint`, `agent*`, `state_*`, `event`) | Rune behind `script::bindings` (`api` / `api_many` / `api_try`, `state_*`); the golden probe pins the surface | any other engine |
| authorization | authorization kind | `auth_providers` per service (`http::auth`) | new flows and IdPs |
| inputs | hook, cron, MCP, HTTP API, message channels | MCP (`server::mcp`) and the session-only admin API (`server::api`) | more channels and plugins |

**Contracts that change only deliberately** — each change is a conscious, documented decision,
never a side effect of an implementation swap:

- the core data model (objects, versions, pins, `authz`);
- the claim format in the IdP;
- the HTTP API under `/api/v1`;
- MCP tool names and the script host API.

## Invariants

The invariants I1–I6 and the exact function enforcing each are in the crate-level doc comment in
`src/lib.rs` (I7 is retired, see below). Read it before touching `http/`, `resolve/`, `runtime/`
or `script/`.

**I3's containment boundary is the service's base path, not just its origin.** `http::bind`
prepends `base_url`'s path to the rendered `path_template` (exactly one `/` at the join; a bare or
`/` base path changes nothing), builds the URL as a string, re-parses it, and requires the parsed
path to equal the intended one and to start with the base path. `Url::parse` normalises a
dot-segment — including the percent-encoded `%2e%2e` a template literal may legally contain — so
any attempt to climb out of `/api/v1` shows up as a mismatch and fails the call. A `base_url` with a
query or fragment is refused by `pack::validate` at write time and by `bind` at call time, rather
than silently dropped. Data migration `m0010_base_url_path` brought rows written before this
behaviour in line: it stripped the query and fragment from stored base URLs, and stripped the base
path from any `path_template` that already spelled it out, so it is not prepended twice. Three
things it could not preserve:

- A template equal to the base path (`/api/v1`) became `/`, which now requests `/api/v1/` with a
  trailing slash. The migration logs each such api_call at `warn`.
- Only a byte-for-byte prefix was matched. A template spelling it differently (a placeholder like
  `/api/{ver}/x`, other percent-encoding or case) was left alone and now gets the prefix twice.
- Packs live outside the database. Importing one exported before this change, whose templates
  spell out the base path, doubles the prefix; re-export packs after upgrading.

**I7 is retired** (roadmap Fáze 1). Rune objects have no stable iteration order, and a script may
read the clock and the state store, so a script's output is no longer promised to be reproducible.
What stays unconditional is mechanical: input-order fan-out assembly, whole-batch call reservation,
index-order byte commit — what `run_calls.seq` records — and the `BTreeMap`/`BTreeSet` convention
that keeps schemas, packs and digests byte-stable. Time still enters through two separate doors:
`execution_start()`, frozen for the run and recorded on it, and `now()`, the live wall clock; a
script built only on the former (and no state) replays from its run record.

`plan.md`'s **I8 — versioned, immutable definitions — is deliberately not implemented.** Definitions
are mutable and last-write-wins. This trades the ability to pin a tool version for a much smaller
write path, and pushes the entire audit burden onto the run log.

## Deliberate non-obvious choices

- **`POST /mcp/{endpoint}`**, with bare `/mcp` resolving to the configured default. `endpoint` is a
  first-class entity; a single fixed path would give it no transport.
- **Login and OAuth consent are server-rendered**, not SPA views, so the auth flow does not depend
  on `web/dist` holding a real bundle — which it does not on a fresh clone or in CI.
- **Plans are cached, registries are not.** A client calls `tools/list` on every session start;
  rebuilding a plan each time means re-querying, re-compiling every template and re-generating
  every schema. The cache is keyed on a `meta.definitions_generation` counter.
- **Redirects are followed manually** with `redirect::Policy::none()`, so every hop re-enters the
  same origin check and auth application as hop zero. Because auth is origin-bound, a cross-origin
  redirect cannot carry the first origin's credential.
- **The SSRF hook is a custom `reqwest::dns::Resolve`**, not `ClientBuilder::resolve()` — those
  overrides are applied *on top of* a custom resolver and would bypass the guard. A pre-flight
  literal-IP check is required alongside it, because hyper skips the resolver entirely for IP
  literals. `.no_proxy()` is mandatory: with a proxy configured, the proxy does the resolution.
- **Tokens are stored as sha256 hashes**, not argon2 — a token is 244 bits of randomness, so a fast
  hash is safe and a KDF on every MCP call is not. Passwords are argon2id.
- **Self-service tokens** (`POST/GET /api/tokens`, `DELETE /api/tokens/{id}`) let a signed-in user
  mint their own MCP bearer token — the same lifecycle `switchyard token mint/list/revoke` has always
  had on the CLI, now reachable from the SPA. A token's `endpoints` grant list (`service_token_
  endpoints`) works like a GitHub PAT: empty means every endpoint, non-empty means exactly those.
  The restriction is enforced where an endpoint slug is resolved per MCP request
  (`server::mcp::resolve_plan`), and a slug outside the grant gets the exact `-32001` response a
  nonexistent endpoint would — never a distinct "forbidden", which would leak which endpoints
  exist. `/api/tokens` is session-only like every other route in `server::api`; a service token
  can never mint, list or revoke a token, since a token that could issue tokens would make
  revocation meaningless.
